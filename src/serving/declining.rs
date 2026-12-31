//! Declining an invitation, and finishing a decline that was cut off.

use std::sync::Arc;

use super::recording::Records;
use super::{fresh, media_server, now, Service};
use crate::closing::{switched_off, Closed};
use crate::declining::{declinable, On, Standing};
use crate::formats::decline::{File, Refusal};
use crate::formats::waiting::Declining;
use crate::formats::{TokenHash, Unreadable};
use crate::locking::{Beneath, Locking as _, Short};
use crate::media::{normalised, MediaServer};
use crate::waiting::Noting as _;

/// The invitation the secret `token` opens declined, in a task of its own: once begun it is
/// finished, whether or not whoever asked still waits for the answer.
pub(super) async fn declined(service: Arc<Service>, token: String) -> Result<Standing, Unreadable> {
    let declining = tokio::spawn(async move {
        let _recording = service.recording.lock().await;
        turned_down(&service, &TokenHash::of(&token), now()).await
    });
    declining.await.unwrap_or(Ok(Standing::Silent))
}

/// The invitation `token` opens declined at `at` and recorded, where the caller holds the lock
/// on what is recorded.
///
/// It is noted before the account is switched off. Where the account is not seen to be off
/// afterwards, or the refusal cannot be recorded, the note stands and the next look goes on.
async fn turned_down(
    service: &Service,
    token: &TokenHash,
    at: u64,
) -> Result<Standing, Unreadable> {
    let records = Records(&service.settings.config);
    let (table, claims, waiting) = (
        records.table().await?,
        records.claims().await?,
        records.waiting().await?,
    );
    let on = On {
        table: &table,
        refusals: &records.refusals().await.unwrap_or_default(),
        lapses: &records.lapses().await.unwrap_or_default(),
        claims: &claims,
        waiting: &waiting,
    };
    let Some(server) = media_server(&service.settings).await else {
        return Ok(Standing::Refused);
    };
    let locks = records.locks().await.unwrap_or_default();
    let server = Beneath {
        server: &server,
        locks: &locks,
        waiting: &waiting,
    };
    let (invitation, account) = match declinable(token, at, &on, &server).await {
        Ok(declinable) => declinable,
        Err(standing) => return Ok(standing),
    };
    let declining = Declining {
        token: token.clone(),
        account: invitation.account.clone(),
        at,
    };
    let noted = waiting.clone().declining(declining.clone());
    if !records.note(&noted).await {
        return Ok(Standing::Silent);
    }
    let undone = match switched_off(&declining.account, account, &server).await {
        Closed::Stands => None,
        Closed::Open => Some(Standing::StillOpen),
        Closed::NotKnown => Some(Standing::NotCertain),
    };
    if let Some(undone) = undone {
        eprintln!(
            "decline: an invitation was declined and its account was not seen to be off, so that \
             is tried again"
        );
        return Ok(undone);
    }
    if refused(&records, &declining, at).await {
        let _ = records.note(&noted.declined(token)).await;
    } else {
        eprintln!(
            "decline: an account was switched off for whoever declined it and that could not be \
             recorded yet"
        );
    }
    Ok(Standing::Declined)
}

/// Every decline that was cut off finished on `server` at `at`: its account switched off where
/// it is still on, and the refusal recorded.
///
/// One whose invitation the core offers no more is dropped, since the account was made ready
/// for another. An account the server refuses to let be read or written is tried again at the
/// next look, and holds up nobody else.
pub(super) async fn finished(
    records: &Records<'_>,
    server: &MediaServer,
    at: u64,
) -> Result<(), Short> {
    let (Ok(mut waiting), Ok(table)) = (records.waiting().await, records.table().await) else {
        return Ok(());
    };
    for declining in waiting.declining.clone() {
        if table.find(&declining.token).is_some() {
            if !off(&declining.account, server).await? {
                continue;
            }
            if !refused(records, &declining, at).await {
                return Err(Short::Unkept);
            }
        }
        waiting = waiting.declined(&declining.token);
        if !records.note(&waiting).await {
            return Err(Short::Unkept);
        }
    }
    Ok(())
}

/// Whether the account `id` is seen to be off on `server`, switched off where it was on. One the
/// server holds no more is. An administrator's is left as it is, and is not off for that.
async fn off(id: &str, server: &MediaServer) -> Result<bool, Short> {
    let account = match server.account_of(id).await {
        Ok(account) => account,
        Err(not) => return Short::of(not).map_or(Ok(false), Err),
    };
    let Some(account) = account.filter(|one| !one.disabled) else {
        return Ok(true);
    };
    if account.administrator {
        return Ok(false);
    }
    if account.id.as_deref().map(normalised) != Some(normalised(id)) {
        return Ok(false);
    }
    Ok(switched_off(id, account, server).await == Closed::Stands)
}

/// The refusal `declining` came to recorded, and whether it was. Where the record held cannot
/// be read, it is set aside first and a fresh one started, so what it held is kept and the core
/// reads this refusal; where it cannot be set aside, nothing is written over it.
async fn refused(records: &Records<'_>, declining: &Declining, at: u64) -> bool {
    let refusals = match records.refusals().await {
        Ok(refusals) => refusals,
        Err(unreadable) if fresh(records.0, File::Refusals, &unreadable, at).await => {
            crate::formats::decline::Refusals::default()
        }
        Err(_) => return false,
    };
    let refusals = refusals.with(Refusal {
        token: declining.token.clone(),
        account: declining.account.clone(),
        at: declining.at,
    });
    records.write(File::Refusals, &refusals.written()).await
}
