//! Ending what was opened with the password an account had before.
//!
//! Emby ends every session of an account whose password changes, but a sign-in it was letting
//! through at that moment can open one just after. Setting the same password once more ends that
//! one too, and nobody else's on the same device. All of it is over before the person is told
//! that their password is set, so none of the sessions met can be theirs.

use std::time::Duration;

use super::{set, Person};
use crate::formats::decline::Invitation;

/// How many looks in a row have to find nothing.
const CLEAN: usize = 2;

/// How many looks there are at most.
const LOOKS: usize = 10;

/// How long after one look the next one is.
const APART: Duration = Duration::from_millis(500);

/// Whether no session from before `chosen` was set is left on the account of `invitation`, which
/// signs in as `name`.
pub(super) async fn ended(
    name: &str,
    invitation: &Invitation,
    chosen: &str,
    server: &impl Person,
) -> bool {
    if !server.leaves_sessions() {
        return true;
    }
    let mut clean = 0;
    for _ in 0..LOOKS {
        match server.sessions(&invitation.account).await {
            Ok(0) => clean += 1,
            Ok(_) => {
                clean = 0;
                let _ = server.let_in(&invitation.account).await;
                let _ = set(name, invitation, (chosen, chosen), server).await;
            }
            Err(_) => return false,
        }
        if clean == CLEAN {
            return true;
        }
        tokio::time::sleep(APART).await;
    }
    false
}
