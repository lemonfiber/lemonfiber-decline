//! Ending what was opened with the password an account had before.
//!
//! Emby ends every session of an account that is switched off, and none of them comes back once it
//! is on again. The password from before opens nothing by then, so a sign-in with it that was still
//! under way as the new one was set is over too: the new one has proved itself twice by then, which
//! takes a second and more. Everybody else on the same device stays signed in.
//!
//! **An account is switched on only by whoever switched it off, in the same breath.** That it is
//! about to be switched off is on record before it is, it is read just before each write, and it is
//! read back afterwards. Where it is not seen to be on again it stays off, and whose it is is told
//! over `locks`: whether somebody else has switched it off since could not be told any more.

use std::time::Duration;

use tokio::time::Instant;

use super::{Person, Recording};
use crate::formats::decline::Invitation;
use crate::locking::Not;
use crate::media::Server;

/// How many times the account is looked at after it was switched off, at most.
const LOOKS: usize = 10;

/// How long after a look that found no answer the next one is.
const APART: Duration = Duration::from_millis(500);

/// How long after it was switched off no other look is begun.
const AT_MOST: Duration = Duration::from_secs(45);

/// What became of the sessions from before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
    /// Every one is over, and the account is on.
    Every,
    /// Whether they are is not certain. The account is as it was.
    NotCertain,
    /// The account was switched off and not seen to be on again.
    LeftOff,
}

/// Every session of the account of `invitation` ended, whose password was just chosen.
pub(super) async fn ended(
    invitation: &Invitation,
    (server, recording): (&(impl Server + Person), &impl Recording),
) -> Ended {
    if !server.leaves_sessions() {
        return Ended::Every;
    }
    let account = &invitation.account;
    let Ok(Some(read)) = server.account(account).await else {
        return Ended::NotCertain;
    };
    if read.disabled || read.administrator {
        return Ended::NotCertain;
    }
    if !recording.switching_off(account, read.name.as_deref()).await {
        return Ended::NotCertain;
    }
    let until = Instant::now() + AT_MOST;
    let said = server.switched(account, read.policy, true).await;
    match on_again(account, until, server).await {
        On::Again { was_off } => {
            if said != Err(Not::Answered) || was_off {
                recording.switched_on(account).await;
            }
            if was_off {
                Ended::Every
            } else {
                Ended::NotCertain
            }
        }
        On::Not => Ended::LeftOff,
    }
}

/// Whether an account is on again after it was switched off.
enum On {
    /// It is, and this is whether it was seen switched off before.
    Again {
        /// Whether it was.
        was_off: bool,
    },
    /// It was not seen to be.
    Not,
}

/// `account` switched on again, each time as it was read just before, until it is read as on.
async fn on_again(account: &str, until: Instant, server: &(impl Server + Person)) -> On {
    let mut was_off = false;
    for _ in 0..LOOKS {
        match server.account(account).await {
            Ok(Some(read)) if read.disabled => {
                was_off = true;
                if server.switched(account, read.policy, false).await.is_ok() {
                    continue;
                }
            }
            Ok(Some(_)) => return On::Again { was_off },
            Ok(None) => return On::Not,
            Err(_) => {}
        }
        if Instant::now() >= until {
            break;
        }
        tokio::time::sleep(APART).await;
    }
    On::Not
}
