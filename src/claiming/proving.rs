//! Proving that a password that was set is the one that opens the account.
//!
//! Jellyfin writes the whole account down when a device that was quiet for a while asks for
//! something. One that asks at the moment the password changes puts the old one back, and the
//! server had answered that the new one was set. So what it answers is never taken for it: the new
//! one has to open the account, and the old one not, twice in a row.

use std::time::Duration;

use tokio::time::Instant;

use super::{Chosen, Others, Person, Set};
use crate::formats::decline::Invitation;
use crate::locking::Not;

/// How many times in a row it has to prove right.
const PROOFS: usize = 2;

/// How many times it is looked at in all.
const LOOKS: usize = 8;

/// How long before each look.
const APART: Duration = Duration::from_millis(500);

/// How long it is looked at before the look that is the last.
pub(super) const AT_MOST: Duration = Duration::from_secs(45);

/// What came of setting `chosen` in place of `interim` on the account of `invitation`, which signs
/// in as `name`. Where the old one opens it still, the new one is set again.
///
/// To offer the old one is a wrong password at the server, which counts it. Where that has the
/// server lock the account, it is let in again after the last look. `said` is what the server
/// answered to setting the new one. The `others` are looked after before each look.
pub(super) async fn proved(
    name: &str,
    invitation: &Invitation,
    words: (&str, &str),
    (server, others, said): (&impl Person, &impl Others, Result<(), Not>),
) -> Set {
    let came = looked(name, &invitation.account, words, (server, others, said)).await;
    let _ = server.let_in(&invitation.account).await;
    came
}

/// What the looks tell. That nothing changed is not said where a change got no answer: it may
/// still come.
async fn looked(
    name: &str,
    account: &str,
    (interim, chosen): (&str, &str),
    (server, others, said): (&impl Person, &impl Others, Result<(), Not>),
) -> Set {
    let until = Instant::now() + AT_MOST;
    let (mut said_yes, mut unanswered) = (said.is_ok(), said == Err(Not::Answered));
    let mut proofs = 0;
    for left in (0..LOOKS).rev() {
        tokio::time::sleep(APART).await;
        others.looked_after().await;
        let is_last = left == 0 || Instant::now() >= until;
        match server.sign_in(name, interim).await {
            Ok(Some(signed)) => {
                proofs = 0;
                said_yes = false;
                if !is_last {
                    let said = server.choose(&signed, interim, chosen).await;
                    said_yes = said.is_ok();
                    unanswered = said == Err(Not::Answered) || (unanswered && !said_yes);
                }
                let _ = server.sign_out(signed).await;
                if is_last && !unanswered && opens(name, chosen, server).await == Some(false) {
                    return Set::Not(Chosen::Unchanged);
                }
            }
            Ok(None) if opens(name, chosen, server).await == Some(true) => proofs += 1,
            Ok(None) | Err(_) => {
                proofs = 0;
                let _ = server.let_in(account).await;
            }
        }
        if proofs == PROOFS {
            return Set::Took;
        }
        if is_last {
            break;
        }
    }
    Set::NotKnown { said_yes }
}

/// Whether `password` opens the account that signs in as `name`, where the server says.
pub(super) async fn opens(name: &str, password: &str, server: &impl Person) -> Option<bool> {
    let signed = server.sign_in(name, password).await.ok()?;
    let opened = signed.is_some();
    if let Some(signed) = signed {
        let _ = server.sign_out(signed).await;
    }
    Some(opened)
}
