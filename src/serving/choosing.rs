//! Choosing a password with an invitation's secret, for the page and the contract alike.

use std::sync::Arc;
use std::time::Duration;

use lemonfiber_ports::sealing::{open, Bound};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::looking::{sought, waited};
use super::recording::Records;
use super::{media_server, now, Service};
use crate::claiming::{chosen, opens, too_short, Chosen, Others, Recording};
use crate::formats::claim::{ChosenAt, Claims};
use crate::formats::decline::{Invitation, Table};
use crate::formats::waiting::{Own, Settling, Wait};
use crate::formats::{TokenHash, Unreadable};
use crate::locking::{Locking as _, Short};
use crate::media::{normalised, MediaServer, Server as _};
use crate::waiting::Noting as _;

mod trying;

#[cfg(test)]
pub(super) use trying::again;

/// The invitation the secret of `token` opens at `at`, or what somebody who holds that secret
/// is told instead. The media server is not asked. A record of refusals or lapses that cannot
/// be read stands in nobody's way: an account either closed is switched off.
pub(super) async fn standing<'a>(
    records: &Records<'_>,
    (token, at): (&TokenHash, u64),
    table: &'a Table,
) -> Result<Result<&'a Invitation, Chosen>, Unreadable> {
    let Some(invitation) = table.find(token) else {
        return Ok(Err(Chosen::NotOpen));
    };
    let begun = begun(&records.claims().await?, token);
    if begun == Some(false) {
        return Ok(Err(Chosen::Used));
    }
    let over = !invitation.open_at(at)
        || records
            .waiting()
            .await
            .unwrap_or_default()
            .is_declining(token)
        || records
            .refusals()
            .await
            .unwrap_or_default()
            .of(token)
            .is_some()
        || records
            .lapses()
            .await
            .unwrap_or_default()
            .of(token)
            .is_some();
    Ok(if over {
        Err(begun.map_or(Chosen::NotOpen, |_| Chosen::Used))
    } else {
        Ok(invitation)
    })
}

/// Whether the claim made with the invitation `token` opens was begun and not finished, so that
/// it is not known what became of it; nothing where none was made.
fn begun(claims: &Claims, token: &TokenHash) -> Option<bool> {
    claims.of(token).map(|claim| !claim.finished)
}

/// How long whoever chose a password waits for what came of it. Longer, and the page they wait
/// for would be cut off without a word.
const WAITED_FOR: Duration = Duration::from_secs(150);

/// The password `wanted` chosen `by` whoever holds `secret`, one at a time, in a task of its
/// own: once begun it is finished, whether or not whoever asked still waits for the answer. Where
/// that takes longer than they wait, they are told that it is not certain, which it is not yet.
///
/// The lock on what is recorded is held all the while. Each record is written whole, and a look in
/// between would find a claim that is begun, end its one-time code and put its number back.
///
/// Everything the secret has to prove is held against the records before the media server is
/// asked anything. A record that cannot be read changes nothing and is said in the log.
pub(crate) async fn claimed(
    service: Arc<Service>,
    by: ChosenAt,
    (secret, wanted): (String, String),
) -> Chosen {
    let claiming = tokio::spawn(async move {
        let came = once(&service, by, (&secret, &wanted)).await;
        if matches!(came, Chosen::Unsure { .. }) {
            let turn = service.turn(&TokenHash::of(&secret)).await;
            let words = (secret, wanted);
            tokio::spawn(trying::again(service, (by, turn), words, trying::APART));
        }
        came
    });
    within(WAITED_FOR, claiming).await
}

/// How long after the others were looked after they are again, at the next step of a claim. A step
/// can take seconds of its own, so it is less than between two looks.
const OTHERS_AFTER: Duration = Duration::from_secs(3);

/// What is on record while the password of one account is being chosen. The lock on it is held
/// all that time, so whoever holds it looks after the accounts of the others.
pub(super) struct Meanwhile<'a> {
    /// What is on record.
    pub(super) records: &'a Records<'a>,
    /// The media server.
    pub(super) server: &'a MediaServer,
    /// The account whose password is being chosen, which is left alone.
    pub(super) account: &'a str,
    /// When the others were last looked after, nothing where they never were.
    pub(super) last: Mutex<Option<Instant>>,
}

impl Recording for Meanwhile<'_> {
    async fn record(&self, claims: &Claims) -> bool {
        self.records.record(claims).await
    }

    async fn switching_off(&self, account: &str, name: Option<&str>) -> bool {
        self.records.switching_off(account, name).await
    }

    async fn switched_on(&self, account: &str) {
        self.records.switched_on(account).await;
    }
}

impl Others for Meanwhile<'_> {
    /// Every one-time code of theirs that was used ended.
    async fn looked_after(&self) {
        let mut last = self.last.lock().await;
        if last.is_none_or(|last| last.elapsed() >= OTHERS_AFTER) {
            *last = Some(Instant::now());
            let _ = waited(self.records, self.server, (now(), Some(self.account))).await;
        }
    }
}

/// One try at it, where nobody else changes what is recorded.
async fn once(service: &Service, by: ChosenAt, (secret, wanted): (&str, &str)) -> Chosen {
    let _recording = service.recording.lock().await;
    let came = taken(service, (now(), by), (secret, wanted)).await;
    let came = came.unwrap_or_else(|unreadable| {
        eprintln!("decline: no password was chosen, because {unreadable}");
        Chosen::Unchanged
    });
    let claims = Records(&service.settings.config).claims().await;
    let token = TokenHash::of(secret);
    if came == Chosen::Unchanged && claims.is_ok_and(|one| begun(&one, &token) == Some(true)) {
        Chosen::Unsure { said_yes: false }
    } else {
        came
    }
}

/// What `claiming` came to, or that it is not certain where it takes longer than `longest`.
async fn within(longest: Duration, claiming: JoinHandle<Chosen>) -> Chosen {
    match tokio::time::timeout(longest, claiming).await {
        Ok(Ok(came)) => came,
        Ok(Err(_)) | Err(_) => Chosen::Unsure { said_yes: false },
    }
}

/// [`claimed`], where the caller holds the lock on what is recorded.
///
/// Wrong passwords that never stop can keep an account locked at every look. Where the media
/// server keeps no log that tells whose password moved, its yes then counts for one thing: the
/// account is let be as its person's, since to end its one-time code would shut them out.
async fn taken(
    service: &Service,
    (at, by): (u64, ChosenAt),
    (secret, wanted): (&str, &str),
) -> Result<Chosen, Unreadable> {
    let records = Records(&service.settings.config);
    let table = records.table().await?;
    let token = TokenHash::of(secret);
    let invitation = match standing(&records, (&token, at), &table).await? {
        Ok(invitation) => invitation,
        Err(Chosen::Used) if service.was_uncertain(&token).await => {
            let account = table.find(&token).map_or("", |one| one.account.as_str());
            return Ok(counts(service, account, wanted).await);
        }
        Err(instead) => return Ok(instead),
    };
    if too_short(wanted, table.least) {
        return Ok(Chosen::TooShort(table.least));
    }
    let bound = Bound {
        account: &invitation.account,
        issued: invitation.issued,
    };
    let interim = invitation.sealed.as_deref();
    let Some(interim) = interim.and_then(|sealed| open(secret, bound, sealed)) else {
        eprintln!(
            "decline: an open invitation holds no password its own secret opens, so nobody can \
             choose one with it; send that person another"
        );
        return Ok(Chosen::NotOpen);
    };
    let Some(server) = media_server(&service.settings).await else {
        eprintln!(
            "decline: no password was chosen, because no key or no certificate pin is held for \
             the media server"
        );
        return Ok(Chosen::Unchanged);
    };
    let silent = matches!(
        sought(service, &server, at).await,
        Err(Short::Silent | Short::Keyless)
    );
    if silent || !opened(&records, &server, invitation).await? {
        return Ok(Chosen::Unchanged);
    }
    let meanwhile = Meanwhile {
        records: &records,
        server: &server,
        account: &invitation.account,
        last: Mutex::new(Some(Instant::now())),
    };
    let (came, claims, entered) = chosen(
        (at, by),
        invitation,
        (&interim, wanted, table.least),
        records.claims().await?,
        &server,
        &meanwhile,
    )
    .await;
    let at = now();
    let read = server.account_of(&invitation.account).await;
    let last_in = match &read {
        Ok(Some(account)) => account.last_in,
        Ok(None) | Err(_) => Some(u64::MAX),
    };
    if let Some(claim) = claims.of(&token).filter(|claim| claim.finished) {
        service.proves(claim.clone()).await;
    }
    let likely = came == Chosen::Unsure { said_yes: true } && !server.logs_by_account();
    let made = matches!(
        came,
        Chosen::Claimed | Chosen::ClaimedNotAlone | Chosen::ClaimedOff
    );
    let theirs = likely || made || came == Chosen::Earlier;
    let waited_for = made || matches!(came, Chosen::Unsure { .. });
    let chose = waited_for.then(|| Settling {
        token: token.clone(),
        account: invitation.account.clone(),
        last_in,
        at,
    });
    if chose.is_some() || (entered && matches!(read, Ok(Some(_)))) {
        let _ = records.entered(&token, last_in, (chose, theirs)).await;
    }
    let _ = sought(service, &server, at).await;
    Ok(came)
}

/// Who the invitation the secret `token` opens is for, and the fewest characters a password may
/// have, where one typed with it was not certain at first and turned out to be set since: whoever
/// types another still has to be told that the earlier one counts.
pub(super) async fn settled_since(service: &Service, token: &str) -> Option<(String, u32)> {
    let token = TokenHash::of(token);
    if !service.was_uncertain(&token).await {
        return None;
    }
    let table = Records(&service.settings.config).table().await.ok()?;
    let invitation = table.find(&token)?;
    Some((invitation.name.clone(), table.least))
}

/// What is said of `wanted`, typed after a password nobody could be certain of turned out to be set
/// on `account`: that the earlier one counts, unless this is that one.
async fn counts(service: &Service, account: &str, wanted: &str) -> Chosen {
    let Some(server) = media_server(&service.settings).await else {
        return Chosen::Used;
    };
    if opens(account, wanted, &server).await == Some(false) {
        Chosen::Earlier
    } else {
        Chosen::Used
    }
}

/// The way for the invitation's own password cleared: a hold for wrong passwords or the end of
/// a one-time code lifted, and any number of wrong passwords allowed, and whether the media server
/// took that. The code's end stands on record until the password was chosen, so where none was,
/// the next look ends it again.
///
/// Whether the old password is refused is told by offering it, which is a wrong one, so none may
/// lock the account by then. The number it allowed is noted before it is written, and what was
/// written stays on record until a look saw it stand.
async fn opened(
    records: &Records<'_>,
    server: &MediaServer,
    invitation: &Invitation,
) -> Result<bool, Unreadable> {
    let account = match server.account_of(&invitation.account).await {
        Ok(Some(account)) => account,
        Ok(None) => return Ok(true),
        Err(_) => return Ok(false),
    };
    let same = account.id.as_deref().map(normalised) == Some(normalised(&invitation.account));
    if !same || account.administrator || account.disabled {
        return Ok(true);
    }
    let (locks, waiting) = (records.locks().await?, records.waiting().await?);
    let held = locks.aside(&invitation.account);
    let ended = waiting.ended(&invitation.account).cloned();
    let provider = held
        .map(|aside| aside.provider.as_str())
        .or_else(|| ended.as_ref().and_then(|ended| ended.provider.as_deref()));
    let mut policy = server.dialect.opened(&account.policy, provider);
    let number = held
        .map(|aside| aside.allowed)
        .or_else(|| server.dialect.allowed(&account.policy, None, true));
    if let Some(number) = number {
        let wait = Wait {
            token: invitation.token.clone(),
            account: invitation.account.clone(),
            allowed: Some(number),
            since: now(),
            opened: false,
            last_in: account.last_in,
            own: Own::NotSeen,
            ended,
        };
        let after = waiting.with(wait).seen(&invitation.account);
        if !records.note(&after).await {
            return Ok(false);
        }
        policy = server
            .dialect
            .widened(policy.as_ref().unwrap_or(&account.policy));
    }
    let Some(policy) = policy else {
        return Ok(true);
    };
    let id = &invitation.account;
    if server.rewrite(id, policy.clone()).await.is_err() {
        return Ok(false);
    }
    let after = records
        .waiting()
        .await?
        .wrote(id, (&account.policy, &policy));
    let _ = records.note(&after).await;
    Ok(true)
}

#[cfg(test)]
mod tests;
