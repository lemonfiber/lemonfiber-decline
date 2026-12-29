//! What stands between an invited person and their account while their invitation is open.
//!
//! Wrong passwords somebody offers lock an account whose invitation is open for nobody: until
//! the invitation is over it allows any number of them. A one-time code stops opening the
//! account at the first sign-in with it, and the session it opened goes on. Both are put back
//! once a password was chosen.
//!
//! **What an account had is recorded before the account is written**, so a stop between the two
//! is finished at the next look. An account that is switched off, administers the server or is
//! signed in by somebody else is not written at all.

use serde_json::Value;

use crate::formats::claim::Claims;
use crate::formats::decline::{Invitation, Lapses, Left, Outcome, Refusals, Table};
use crate::formats::lock::Locks;
use crate::formats::server::Dialect;
use crate::formats::waiting::{Ended, Wait, Waiting};
use crate::locking::{Locking, Not, Short};
use crate::media::{normalised, Account, By, Server};

/// What is on record of the invitations and the accounts they were made for.
pub(crate) struct Known<'a> {
    /// The invitations the core offers.
    pub(crate) table: &'a Table,
    /// What was declined.
    pub(crate) refusals: &'a Refusals,
    /// What was taken back or left at the end of its window.
    pub(crate) lapses: &'a Lapses,
    /// Who chose a password.
    pub(crate) claims: &'a Claims,
    /// The accounts held for wrong passwords.
    pub(crate) locks: &'a Locks,
}

/// Where the record of waiting accounts is kept.
pub(crate) trait Noting {
    /// Write `waiting` down, and whether that succeeded.
    async fn note(&self, waiting: &Waiting) -> bool;
}

/// How an account that waited stands with its invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    /// The invitation, made at `issued`, is still open, or its end not recorded yet; `code`
    /// where its password is a one-time code.
    Not { issued: u64, code: bool },
    /// Its person chose a password, so what signs them in is given back.
    Claimed,
    /// It ended with nobody having chosen one, so a code that was used stays ended.
    Closed,
}

/// The waiting accounts as a pass left them, and why it ended early where it did.
type Passed = (Waiting, Result<(), Short>);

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
        for wait in self.waiting.kept.clone() {
            if self.over(&wait) == Over::Claimed {
                self.put_back(&wait, true).await?;
            }
        }
        for invitation in &self.known.table.invitations {
            if self.opens(invitation) {
                self.begun(invitation).await?;
            }
        }
        for wait in self.waiting.kept.clone() {
            match self.over(&wait) {
                Over::Not { issued, code } => self.kept_open(wait, issued, code).await?,
                Over::Claimed => {}
                Over::Closed => self.put_back(&wait, false).await?,
            }
        }
        Ok(())
    }

    /// How the invitation `wait` waits under stands.
    fn over(&self, wait: &Wait) -> Over {
        if self.known.claims.of(&wait.token).is_some() {
            return Over::Claimed;
        }
        if self.known.refusals.of(&wait.token).is_some() {
            return Over::Closed;
        }
        match self.known.lapses.of(&wait.token).map(|lapse| lapse.outcome) {
            Some(Outcome::Left(Left::Claimed)) if wait.ended.is_none() => Over::Claimed,
            Some(_) => Over::Closed,
            None => {
                let row = self.known.table.find(&wait.token);
                row.map_or(Over::Closed, |row| Over::Not {
                    issued: row.issued,
                    code: row.code,
                })
            }
        }
    }

    /// Whether `invitation` is one whose account does not wait yet and has to.
    fn opens(&self, invitation: &Invitation) -> bool {
        let known = self.known;
        invitation.open_at(self.now)
            && (invitation.code || self.dialect.limits_accounts())
            && self.waiting.of(&invitation.token).is_none()
            && known.claims.of(&invitation.token).is_none()
            && known.refusals.of(&invitation.token).is_none()
            && known.lapses.of(&invitation.token).is_none()
            && known.locks.aside(&invitation.account).is_none()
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
    async fn begun(&mut self, invitation: &Invitation) -> Result<(), Short> {
        let account = self.read(&invitation.account).await?;
        let Some(account) = account.filter(|one| !one.disabled && one.signed_in_by == By::Own)
        else {
            return Ok(());
        };
        let before = self.waiting.about(&invitation.account);
        let before = before.and_then(|wait| wait.allowed);
        let wait = Wait {
            token: invitation.token.clone(),
            account: invitation.account.clone(),
            allowed: self.dialect.allowed(&account.policy, before),
            opened: false,
            ended: None,
        };
        self.noted(self.waiting.clone().with(wait)).await
    }

    /// The account of `wait` kept open to its person: wrong passwords lock nothing, and a
    /// one-time code opens it no more once somebody signed in with it.
    async fn kept_open(&mut self, mut wait: Wait, issued: u64, code: bool) -> Result<(), Short> {
        if wait.opened && (!code || wait.ended.is_some()) {
            return self.shut(&wait).await;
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
        if !code {
            return Ok(());
        }
        let Some(at) = account.signed_in.filter(|at| *at > issued) else {
            return Ok(());
        };
        if account.signed_in_by != By::Own || self.own_password(&wait, issued).await? {
            return Ok(());
        }
        wait.ended = Some(Ended {
            at: at.min(self.now),
            provider: self.dialect.signs_in(&account.policy),
        });
        self.noted(self.waiting.clone().with(wait.clone())).await?;
        self.shut(&wait).await
    }

    /// Whether the person set a password of their own at the media server itself, so what opens
    /// the account is no code any more.
    async fn own_password(&self, wait: &Wait, issued: u64) -> Result<bool, Short> {
        match self.server.claimed_since(&wait.account, issued).await {
            Ok(moved) => Ok(moved),
            Err(not) => Short::of(not).map_or(Ok(false), Err),
        }
    }

    /// No password opening the account of `wait` where its one-time code ended, whatever was
    /// written to it since.
    async fn shut(&self, wait: &Wait) -> Result<(), Short> {
        if wait.ended.is_none() {
            return Ok(());
        }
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
    /// server took that, or holds no such account.
    ///
    /// Where a code ended and nobody chose a password, the account stays as it is: no password
    /// opens it, and wrong ones that were counted would end the session that goes on.
    async fn put_back(&mut self, wait: &Wait, claimed: bool) -> Result<(), Short> {
        let read = match self.server.account_of(&wait.account).await {
            Ok(read) => read,
            Err(Not::Given) => return Ok(()),
            Err(not) => return Err(Short::of(not).unwrap_or(Short::Silent)),
        };
        if let Some(account) = read {
            let shut = wait.ended.is_some() && !claimed;
            let limited = self
                .dialect
                .limited(&account.policy, wait)
                .filter(|_| !shut);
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
