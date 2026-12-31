//! What stands between an invited person and their account while their invitation is open.
//!
//! Wrong passwords somebody offers lock an account whose invitation is open for nobody: until
//! the invitation is over it allows any number of them. A one-time code stops opening the
//! account at the first sign-in with it, and the session it opened goes on. Once a password was
//! chosen the account opens again at once, and wrong passwords go on locking it for nobody until
//! its person is in, for [`SETTLING`] at most: whoever still tries the old one would keep them out
//! right after they were told that theirs is set. On a server without such a number a lock is
//! lifted in that time.
//!
//! **What an account had is recorded before the account is written**, so a stop between the two
//! is finished at the next look. An account that is switched off, administers the server or is
//! signed in by somebody else is not written at all.

use serde_json::Value;

use crate::formats::claim::Claims;
use crate::formats::decline::{Invitation, Lapses, Left, Outcome, Refusals, Table};
use crate::formats::lock::Locks;
use crate::formats::server::Dialect;
use crate::formats::waiting::{Before, Ended, Own, Wait, Waiting};
use crate::formats::TokenHash;
use crate::locking::{Locking, Not, Short};
use crate::media::{normalised, Account, By, Server};

/// How long after it was made an invitation is taken for one whose code nobody was told yet, in
/// seconds. An older one is handed over anew because what this service had on record is lost.
const JUST_MADE: u64 = 10 * 60;

/// How long after a password was chosen its person is waited for at most, in seconds.
const SETTLING: u64 = 5 * 60;

/// What is on record of the invitations and the accounts they were made for.
pub(crate) struct Known<'a> {
    /// The invitations the core offers.
    pub(crate) table: &'a Table,
    /// What was declined.
    pub(crate) refusals: &'a Refusals,
    /// What was taken back or left at the end of its window, where that can be read.
    pub(crate) lapses: Option<&'a Lapses>,
    /// Who chose a password.
    pub(crate) claims: &'a Claims,
    /// The accounts held for wrong passwords.
    pub(crate) locks: &'a Locks,
}

impl Known<'_> {
    /// What the invitation `token` opens came to at the end of its window, where that is on
    /// record.
    fn lapsed(&self, token: &TokenHash) -> Option<Outcome> {
        self.lapses?.of(token).map(|lapse| lapse.outcome)
    }
}

/// Where the record of waiting accounts is kept.
pub(crate) trait Noting {
    /// Write `waiting` down, and whether that succeeded.
    async fn note(&self, waiting: &Waiting) -> bool;
}

/// How an account that waited stands with its invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    /// The invitation, made at `issued`, is still open, or its end not recorded yet.
    Not {
        /// When it was made.
        issued: u64,
        /// Whether its password is a one-time code.
        code: bool,
        /// Whether somebody began to choose a password and whether that took is not known.
        begun: bool,
    },
    /// Its person chose a password and is not in yet, so what signs them in is given back and
    /// wrong passwords still lock nothing.
    Settling,
    /// Its person chose a password, so all it had is given back.
    Claimed,
    /// It ended with nobody having chosen one, so a code that ended stays ended.
    Closed,
}

/// The waiting accounts as a pass left them, and why it ended early where it did.
type Passed = (Waiting, Result<(), Short>);

/// `waiting` with when somebody was last in each account whose one-time code `table` is the first
/// to bring, `handed` being the table held until now, or why the media server did not say.
///
/// The core tells nobody a code before this service took the table. So whatever the server names
/// for the account later, and does not name here, is somebody using that code, by any clock.
pub(crate) async fn read_first(
    now: u64,
    (table, handed): (&Table, &Table),
    mut waiting: Waiting,
    server: Option<&impl Locking>,
) -> Result<Waiting, Short> {
    let first = |one: &&Invitation| {
        one.code
            && now.saturating_sub(one.issued) < JUST_MADE
            && handed.find(&one.token).is_none()
            && waiting.before(&one.token).is_none()
    };
    let first: Vec<Invitation> = table.invitations.iter().filter(first).cloned().collect();
    for invitation in first {
        let server = server.ok_or(Short::Unhanded)?;
        let account = match server.account_of(&invitation.account).await {
            Ok(account) => account,
            Err(not) => Short::of(not).map_or(Ok(None), Err)?,
        };
        if let Some(account) = account.filter(|one| one.last_in != Some(u64::MAX)) {
            waiting = waiting.told(Before {
                token: invitation.token,
                last_in: account.last_in,
                at: now,
            });
        }
    }
    Ok(waiting)
}

/// One pass at `now` over the accounts in `waiting` and the invitations open in `known`, on a
/// server that answers in `dialect`.
pub(crate) async fn passed(
    now: u64,
    known: &Known<'_>,
    waiting: Waiting,
    (server, dialect): (&(impl Locking + Server), Dialect),
    noting: &impl Noting,
) -> Passed {
    let mut pass = Pass {
        now,
        known,
        waiting: waiting.pruned(now),
        server,
        dialect,
        noting,
    };
    let ended = pass.made().await;
    (pass.waiting, ended)
}

/// One pass, as far as it is.
struct Pass<'a, S, N> {
    now: u64,
    known: &'a Known<'a>,
    waiting: Waiting,
    server: &'a S,
    dialect: Dialect,
    noting: &'a N,
}

impl<S: Locking + Server, N: Noting> Pass<'_, S, N> {
    async fn made(&mut self) -> Result<(), Short> {
        self.settled().await?;
        for wait in self.waiting.kept.clone() {
            match self.over(&wait) {
                Over::Claimed => self.put_back(&wait, true).await?,
                Over::Settling if wait.ended.is_some() => self.theirs(wait).await?,
                _ => {}
            }
        }
        for invitation in &self.known.table.invitations {
            if self.opens(invitation) {
                self.begun(invitation).await?;
            }
        }
        for wait in self.waiting.kept.clone() {
            match self.over(&wait) {
                Over::Not {
                    issued,
                    code,
                    begun,
                } => self.kept_open(wait, (issued, code, begun)).await?,
                Over::Settling | Over::Claimed => {}
                Over::Closed if self.needed(&wait) => {}
                Over::Closed => self.put_back(&wait, false).await?,
            }
        }
        self.let_in().await?;
        self.forgotten().await
    }

    /// Nobody waited for any longer who chose a password and signed in since, or whose time to is
    /// over. The media server names another moment for a sign-in and none for a wrong password;
    /// where it does not say when anybody was in, only the time counts.
    async fn settled(&mut self) -> Result<(), Short> {
        for one in self.waiting.settling.clone() {
            let over = self.now.saturating_sub(one.at) >= SETTLING
                || self.read(&one.account).await?.is_none_or(|account| {
                    let said = |at: Option<u64>| at != Some(u64::MAX);
                    said(one.last_in) && said(account.last_in) && account.last_in != one.last_in
                });
            if over {
                self.noted(self.waiting.clone().settled(&one.token)).await?;
            }
        }
        Ok(())
    }

    /// Each account whose person chose a password and is not in yet let in again, where the server
    /// locked it for wrong passwords and has no number of them to raise.
    async fn let_in(&self) -> Result<(), Short> {
        if self.dialect.limits_accounts() {
            return Ok(());
        }
        for one in &self.waiting.settling {
            let account = self.read(&one.account).await?;
            let locked = |one: &Account| !one.disabled && self.dialect.is_locked(&one.policy);
            let policy = account
                .filter(locked)
                .and_then(|one| self.dialect.opened(&one.policy, None));
            if let Some(policy) = policy {
                self.write(&one.account, policy).await?;
            }
        }
        Ok(())
    }

    /// Whether the account of `wait` is still let be. Not where another invitation for it begins:
    /// that one has to find the number the account had.
    fn settles(&self, wait: &Wait) -> bool {
        self.dialect.limits_accounts()
            && self.waiting.settles(&wait.token)
            && !self.is_offered_again(wait)
    }

    /// Whether another invitation for the account of `wait` begins to wait at this look.
    fn is_offered_again(&self, wait: &Wait) -> bool {
        let next = |row: &Invitation| {
            normalised(&row.account) == normalised(&wait.account) && self.opens(row)
        };
        self.known.table.invitations.iter().any(next)
    }

    /// The number of each account that is gone from the media server forgotten. Each is asked for
    /// once in thirty days, since another server may be acted on for now.
    async fn forgotten(&mut self) -> Result<(), Short> {
        for owed in self.waiting.owed.clone() {
            if !owed.is_old(self.now) {
                continue;
            }
            match self.server.account_of(&owed.account).await {
                Ok(read) => {
                    let after = self.waiting.clone();
                    self.noted(after.found(&owed.account, read.is_some(), self.now))
                        .await?;
                }
                Err(not) => Short::of(not).map_or(Ok(()), Err)?,
            }
        }
        Ok(())
    }

    /// How the invitation `wait` waits under stands.
    ///
    /// A claim that was begun and not finished may have left the one-time code in place, so it
    /// gives nothing back where there was one.
    fn over(&self, wait: &Wait) -> Over {
        let row = self.known.table.find(&wait.token);
        let code = row.is_some_and(|row| row.code) || wait.ended.is_some();
        let claim = self.known.claims.of(&wait.token);
        if claim.is_some_and(|claim| claim.finished || !code) {
            return if self.settles(wait) {
                Over::Settling
            } else {
                Over::Claimed
            };
        }
        if self.known.refusals.of(&wait.token).is_some() {
            return Over::Closed;
        }
        match (self.known.lapsed(&wait.token), row) {
            (Some(Outcome::Left(Left::Claimed)), _) if wait.ended.is_none() => Over::Claimed,
            (None, Some(row)) => Over::Not {
                issued: row.issued,
                code,
                begun: claim.is_some(),
            },
            _ => Over::Closed,
        }
    }

    /// Whether `invitation` is one whose account does not wait yet and has to. One with a code
    /// has to also after its window closed, until that was acted on: somebody may have signed in
    /// with it while nobody looked.
    ///
    /// So has one with a code whose claim was cut off, though a hold is on record that the claim
    /// lifted. Where the record of lapses cannot be read, which closed ones were acted on is not
    /// known, so none of them begins to wait.
    fn opens(&self, invitation: &Invitation) -> bool {
        let known = self.known;
        let claim = known.claims.of(&invitation.token);
        let cut = invitation.code && claim.is_some_and(|claim| !claim.finished);
        let open = invitation.open_at(self.now);
        ((invitation.code && known.lapses.is_some()) || (open && self.applies(invitation)))
            && self.waiting.of(&invitation.token).is_none()
            && (claim.is_none() || cut)
            && known.refusals.of(&invitation.token).is_none()
            && known.lapsed(&invitation.token).is_none()
            && (known.locks.aside(&invitation.account).is_none() || cut)
    }

    /// Whether there is anything to do for the account of `invitation` while it is open.
    const fn applies(&self, invitation: &Invitation) -> bool {
        invitation.code || self.dialect.limits_accounts()
    }

    /// Whether what `wait` kept of a code that ended is still needed to open its account for the
    /// next invitation.
    fn needed(&self, wait: &Wait) -> bool {
        wait.ended.is_some() && self.is_offered_again(wait)
    }

    /// The account `id` as the server answers it, where it is one that may be written.
    async fn read(&self, id: &str) -> Result<Option<Account>, Short> {
        match self.server.account_of(id).await {
            Ok(account) => Ok(account.filter(|account| {
                account.id.as_deref().map(normalised) == Some(normalised(id))
                    && !account.administrator
            })),
            Err(not) => Short::of(not).map_or(Ok(None), Err),
        }
    }

    /// `policy` written to the account `id`, and whether the server took it.
    async fn write(&self, id: &str, policy: Value) -> Result<bool, Short> {
        match self.server.rewrite(id, policy).await {
            Ok(()) => Ok(true),
            Err(not) => Short::of(not).map_or(Ok(false), Err),
        }
    }

    /// `after` recorded in place of what was.
    async fn noted(&mut self, after: Waiting) -> Result<(), Short> {
        if !self.noting.note(&after).await {
            return Err(Short::Unkept);
        }
        self.waiting = after;
        Ok(())
    }

    /// The account of `invitation` recorded as one that waits, with what it allowed.
    ///
    /// Where the code of an earlier invitation of the same account ended, this service may have
    /// shut the account after the core made it ready for this one, so it is opened first: until
    /// then the earlier one stays on record.
    ///
    /// Where nothing was read of the account before its code was told, a sign-in dated before the
    /// invitation is taken for none with its code, and any other for one.
    async fn begun(&mut self, invitation: &Invitation) -> Result<(), Short> {
        let id = &invitation.account;
        let Some(account) = self.read(id).await?.filter(|one| !one.disabled) else {
            return Ok(());
        };
        let before = self.waiting.about(id).cloned();
        let ended = before.as_ref().and_then(|wait| wait.ended.as_ref());
        let provider = ended.and_then(|ended| ended.provider.as_deref());
        if ended.is_some() && self.dialect.is_shut(&account.policy) {
            let Some(policy) = self.dialect.opened(&account.policy, provider) else {
                return Ok(());
            };
            if !self.write(id, policy).await? {
                return Ok(());
            }
        } else if account.signed_in_by != By::Own {
            return Ok(());
        }
        let wait = Wait {
            token: invitation.token.clone(),
            account: id.clone(),
            allowed: self.dialect.allowed(
                &account.policy,
                self.waiting.allowed(id),
                invitation.keep,
            ),
            since: self.now,
            opened: false,
            last_in: match self.waiting.before(&invitation.token) {
                Some(before) => before.last_in,
                None => account.last_in.filter(|at| *at < invitation.issued),
            },
            own: Own::NotAsked,
            ended: None,
        };
        self.noted(self.waiting.clone().with(wait)).await
    }

    /// The account of `wait` kept open to its person: wrong passwords lock nothing, and the
    /// one-time code of an invitation made at `issued` opens it no more once somebody signed in
    /// with it, or `begun` to choose a password and may have. Somebody did where the media
    /// server names another moment for it than before, whatever either clock says.
    async fn kept_open(
        &mut self,
        mut wait: Wait,
        (issued, code, begun): (u64, bool, bool),
    ) -> Result<(), Short> {
        if wait.ended.is_some() {
            if begun && wait.own == Own::NotAsked {
                let own = self.own_password(&wait, issued).await?;
                if own == Some(true) {
                    return self.theirs(wait).await;
                }
                if own.is_some() || !self.server.logs_by_account() {
                    wait.own = Own::NotSaid;
                    self.noted(self.waiting.clone().with(wait.clone())).await?;
                }
            }
            return self.shut(&wait).await;
        }
        if wait.opened && (!code || wait.own == Own::Set) {
            return Ok(());
        }
        let account = self.read(&wait.account).await?;
        let Some(account) = account.filter(|account| !account.disabled) else {
            return Ok(());
        };
        if !wait.opened {
            if let Some(policy) = self.dialect.widened(&account.policy) {
                if !self.write(&wait.account, policy).await? {
                    return Ok(());
                }
            }
            wait.opened = true;
            self.noted(self.waiting.clone().with(wait.clone())).await?;
        }
        let used = account
            .last_in
            .filter(|at| code && Some(*at) != wait.last_in);
        if !code || (used.is_none() && !begun) || account.signed_in_by != By::Own {
            return Ok(());
        }
        if self.own_password(&wait, issued).await? == Some(true) {
            wait.own = Own::Set;
            return self.noted(self.waiting.clone().with(wait)).await;
        }
        wait.ended = Some(Ended {
            used: used.map(|at| at.min(self.now)),
            provider: self.dialect.signs_in(&account.policy),
        });
        self.noted(self.waiting.clone().with(wait.clone())).await?;
        self.shut(&wait).await
    }

    /// The account of `wait`, whose code ended, given back to its person, who set a password of
    /// their own: how many wrong ones it allows stays as it is.
    async fn theirs(&mut self, mut wait: Wait) -> Result<(), Short> {
        let ended = wait.ended.as_ref();
        let provider = ended.and_then(|ended| ended.provider.clone());
        let account = self.read(&wait.account).await?;
        let shut = account.filter(|one| self.dialect.is_shut(&one.policy));
        let opened = shut.and_then(|one| self.dialect.opened(&one.policy, provider.as_deref()));
        if let Some(policy) = opened {
            if !self.write(&wait.account, policy).await? {
                return Ok(());
            }
        }
        wait.own = Own::Set;
        wait.ended = None;
        self.noted(self.waiting.clone().with(wait)).await
    }

    /// Whether the person set a password of their own at the media server itself, so what opens
    /// the account is no code any more; nothing where the server would not say.
    async fn own_password(&self, wait: &Wait, issued: u64) -> Result<Option<bool>, Short> {
        match self.server.claimed_since(&wait.account, issued).await {
            Ok(moved) => Ok(Some(moved)),
            Err(not) => Short::of(not).map_or(Ok(None), Err),
        }
    }

    /// No password opening the account of `wait`, whose one-time code ended, whatever was written
    /// to it since.
    async fn shut(&self, wait: &Wait) -> Result<(), Short> {
        let account = self.read(&wait.account).await?;
        let open = |one: &Account| !one.disabled && !self.dialect.is_shut(&one.policy);
        let Some(account) = account.filter(open) else {
            return Ok(());
        };
        let shut = self.dialect.shut(account.policy);
        self.write(&wait.account, shut).await.map(|_| ())
    }

    /// The account of `wait` as it was before its invitation: how many wrong passwords it
    /// allows, and what signs it in where its person `claimed` it. It waits no more once the
    /// server took that, or this service removed the account. One the server does not know waits
    /// for thirty days, since another server may be acted on for now, and one made an
    /// administrator meanwhile is not written and waits until it is none.
    ///
    /// Where a code ended and nobody chose a password, the account stays as it is: no password
    /// opens it, and wrong ones that were counted would end the session that goes on. The number
    /// it allowed stays on record for its next invitation.
    async fn put_back(&mut self, wait: &Wait, claimed: bool) -> Result<(), Short> {
        let read = match self.server.account_of(&wait.account).await {
            Ok(read) => read,
            Err(Not::Given) => return Ok(()),
            Err(not) => return Err(Short::of(not).unwrap_or(Short::Silent)),
        };
        let writable = |account: &Account| {
            !account.administrator
                && account.id.as_deref().map(normalised) == Some(normalised(&wait.account))
        };
        let removed = self.known.lapsed(&wait.token) == Some(Outcome::Removed);
        if read.is_none() && !removed && !wait.is_old(self.now) {
            return Ok(());
        }
        if let Some(account) = read {
            if !writable(&account) {
                return Ok(());
            }
            if wait.ended.is_some() && !claimed {
                return self
                    .noted(self.waiting.clone().owing(&wait.token, self.now))
                    .await;
            }
            let limited = self.dialect.limited(&account.policy, wait);
            let provider = wait.ended.as_ref().filter(|_| claimed);
            let within = limited.as_ref().unwrap_or(&account.policy);
            let opened =
                provider.and_then(|ended| self.dialect.opened(within, ended.provider.as_deref()));
            if let Some(policy) = opened.or(limited) {
                if !self.write(&wait.account, policy).await? {
                    return Ok(());
                }
            }
        }
        self.noted(self.waiting.clone().without(&wait.token)).await
    }
}

#[cfg(test)]
mod tests;
