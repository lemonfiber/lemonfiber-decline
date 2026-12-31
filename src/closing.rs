//! Seeing that an account this service switched off or removed is.
//!
//! Jellyfin writes the whole account down when a device that was quiet for a while asks for
//! something. One that asks at the moment the account is switched off puts it back on, and the
//! server had answered that it was off. So what it answers is never taken for it: the account is
//! read back, twice in a row.

use std::time::Duration;

use crate::media::{Account, Server};

/// How many times an account is switched off or removed before the next look tries again.
pub(crate) const TRIES: usize = 2;

/// How many times in a row it is read back.
const LOOKS: usize = 2;

/// How long between two of those.
const APART: Duration = Duration::from_millis(500);

/// What reading an account back showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Closed {
    /// Nobody can sign in to it any more.
    Stands,
    /// It can still be signed in to.
    Open,
    /// The media server did not say.
    NotKnown,
}

/// Whether the account `id` is off or gone, or where it was `removed`, gone.
pub(crate) async fn read_back(id: &str, removed: bool, server: &impl Server) -> Closed {
    for look in 0..LOOKS {
        if look > 0 {
            tokio::time::sleep(APART).await;
        }
        match server.account(id).await {
            Err(_) => return Closed::NotKnown,
            Ok(Some(account)) if removed || !account.disabled => return Closed::Open,
            Ok(_) => {}
        }
    }
    Closed::Stands
}

/// Switch `account`, known as `id`, off where it is on, and whether it stands. An account that
/// was made an administrator meanwhile is not written again.
pub(crate) async fn switched_off(id: &str, account: Account, server: &impl Server) -> Closed {
    if account.disabled {
        return Closed::Stands;
    }
    let mut policy = account.policy;
    let mut came = Closed::NotKnown;
    for _ in 0..TRIES {
        let _ = server.disable(id, policy.clone()).await;
        came = read_back(id, false, server).await;
        if came == Closed::Stands {
            break;
        }
        match server.account(id).await {
            Ok(Some(account)) if account.administrator => break,
            Ok(Some(account)) => policy = account.policy,
            Ok(None) | Err(_) => {}
        }
    }
    came
}

#[cfg(test)]
mod tests;
