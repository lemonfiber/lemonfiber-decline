//! Choosing a password with an invitation's secret, for the page and the contract alike.

use std::sync::Arc;

use lemonfiber_ports::sealing::{open, Bound};

use super::looking::sought;
use super::recording::Records;
use super::{media_server, now, Service};
use crate::claiming::{chosen, too_short, Chosen};
use crate::formats::claim::{ChosenAt, Claims};
use crate::formats::decline::{Invitation, Table};
use crate::formats::waiting::{Own, Settling, Wait};
use crate::formats::{TokenHash, Unreadable};
use crate::locking::{Locking as _, Short};
use crate::media::{normalised, MediaServer, Server as _};
use crate::waiting::Noting as _;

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

/// The password `wanted` chosen `by` whoever holds `secret`, one at a time, in a task of its
/// own: once begun it is finished, whether or not whoever asked still waits for the answer.
///
/// Everything the secret has to prove is held against the records before the media server is
/// asked anything. A record that cannot be read changes nothing and is said in the log.
pub(crate) async fn claimed(
    service: Arc<Service>,
    by: ChosenAt,
    (secret, wanted): (String, String),
) -> Chosen {
    let claiming = tokio::spawn(async move {
        let _recording = service.recording.lock().await;
        let came = taken(&service, (now(), by), (&secret, &wanted)).await;
        let came = came.unwrap_or_else(|unreadable| {
            eprintln!("decline: no password was chosen, because {unreadable}");
            Chosen::Unchanged
        });
        let claims = Records(&service.settings.config).claims().await;
        let token = TokenHash::of(&secret);
        if came == Chosen::Unchanged && claims.is_ok_and(|one| begun(&one, &token) == Some(true)) {
            Chosen::Unsure { said_yes: false }
        } else {
            came
        }
    });
    claiming.await.unwrap_or(Chosen::Unsure { said_yes: false })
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
    let (came, _) = chosen(
        (at, by),
        invitation,
        (&interim, wanted, table.least),
        records.claims().await?,
        &server,
        &records,
    )
    .await;
    let at = now();
    let read = server.account_of(&invitation.account).await;
    let last_in = match &read {
        Ok(Some(account)) => account.last_in,
        Ok(None) | Err(_) => Some(u64::MAX),
    };
    let likely = came == Chosen::Unsure { said_yes: true } && !server.logs_by_account();
    let chose = likely || matches!(came, Chosen::Claimed | Chosen::ClaimedNotAlone);
    let chose = chose.then(|| Settling {
        token: token.clone(),
        account: invitation.account.clone(),
        last_in,
        at,
    });
    if chose.is_some() || matches!(read, Ok(Some(_))) {
        let _ = records.entered(&token, last_in, (chose, likely)).await;
    }
    let _ = sought(service, &server, at).await;
    Ok(came)
}

/// The way for the invitation's own password cleared: a hold for wrong passwords or the end of
/// a one-time code lifted, and any number of wrong passwords allowed, and whether the media server
/// took that. The code's end stands on record until the password was chosen, so where none was,
/// the next look ends it again.
///
/// Whether the old password is refused is told by offering it, which is a wrong one, so none may
/// lock the account by then. The number it allowed is noted before it is written.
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
            allowed: waiting.allowed(&invitation.account).or(Some(number)),
            since: now(),
            opened: true,
            last_in: account.last_in,
            own: Own::NotAsked,
            ended,
        };
        if !records.note(&waiting.with(wait)).await {
            return Ok(false);
        }
        policy = server
            .dialect
            .widened(policy.as_ref().unwrap_or(&account.policy));
    }
    match policy {
        Some(policy) => Ok(server.rewrite(&invitation.account, policy).await.is_ok()),
        None => Ok(true),
    }
}
