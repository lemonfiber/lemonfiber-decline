//! Ending what was opened with the password an account had before.
//!
//! Emby ends every session of an account whose password changes, but a sign-in it was letting
//! through at that moment can open one just after. Setting the same password once more ends that
//! one too, and nobody else's on the same device. Emby lists one person for each device, so a
//! session of theirs behind somebody else's on a shared device is not listed, which is why the
//! password is set once more after nothing is. No device is ever removed: that signs out everybody
//! on it. All of it is over before the person is told that their password is set, so none of the
//! sessions met can be theirs.

use std::time::Duration;

use tokio::time::Instant;

use super::{Others, Person};
use crate::formats::decline::Invitation;
use crate::locking::Not;

/// How many times the password is set at most, the first one counted.
const PASSWORDS: usize = 10;

/// How long after one look the next one is.
const APART: Duration = Duration::from_millis(500);

/// How long after the first look no other one is begun.
const AT_MOST: Duration = Duration::from_secs(45);

/// Whether no session from before `chosen` was set is left on the account of `invitation`, which
/// signs in as `name`: nothing was listed, the password was set once more, and nothing is listed
/// still. Not where the server would not say, or went on listing one. The `others` are looked
/// after before each password.
pub(super) async fn ended(
    name: &str,
    invitation: &Invitation,
    chosen: &str,
    (server, others): (&impl Person, &impl Others),
) -> bool {
    if !server.leaves_sessions() {
        return true;
    }
    let account = &invitation.account;
    let until = Instant::now() + AT_MOST;
    let mut after_nothing = false;
    for _ in 1..PASSWORDS {
        if Instant::now() >= until {
            return false;
        }
        others.looked_after().await;
        let Ok(nothing) = none_listed(account, server).await else {
            return false;
        };
        if nothing && after_nothing {
            return true;
        }
        let _ = server.let_in(account).await;
        let set = again(name, chosen, server).await;
        if !set {
            tokio::time::sleep(APART).await;
        }
        after_nothing = nothing && set;
    }
    after_nothing && none_listed(account, server).await == Ok(true)
}

/// Whether two looks a moment apart both list no session of `account`.
async fn none_listed(account: &str, server: &impl Person) -> Result<bool, Not> {
    if server.sessions(account).await? > 0 {
        return Ok(false);
    }
    tokio::time::sleep(APART).await;
    Ok(server.sessions(account).await? == 0)
}

/// The password `chosen` set once more on the account that signs in as `name` with it, and
/// whether the server took it.
async fn again(name: &str, chosen: &str, server: &impl Person) -> bool {
    let Ok(Some(signed)) = server.sign_in(name, chosen).await else {
        return false;
    };
    let took = server.choose(&signed, chosen, chosen).await;
    let _ = server.sign_out(signed).await;
    took.is_ok()
}
