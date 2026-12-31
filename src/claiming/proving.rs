//! Proving that a password that was set is the one that opens the account.
//!
//! Jellyfin writes the whole account down when a device that was quiet for a while asks for
//! something. One that asks at the moment the password changes puts the old one back, and the
//! server had answered that the new one was set. So what it answers is never taken for it: the new
//! one has to open the account, and the old one not, twice in a row.

use std::time::Duration;

use super::{Chosen, Person, Set};
use crate::formats::decline::Invitation;

/// How many times in a row it has to prove right.
const PROOFS: usize = 2;

/// How many times it is looked at in all.
const LOOKS: usize = 8;

/// How long before each look.
const APART: Duration = Duration::from_millis(500);

/// What came of setting `chosen` in place of `interim` on the account of `invitation`, which signs
/// in as `name`. Where the old one opens it still, the new one is set again.
pub(super) async fn proved(
    name: &str,
    invitation: &Invitation,
    (interim, chosen): (&str, &str),
    server: &impl Person,
) -> Set {
    let mut proofs = 0;
    for left in (0..LOOKS).rev() {
        tokio::time::sleep(APART).await;
        match server.sign_in(name, interim).await {
            Ok(Some(signed)) => {
                proofs = 0;
                if left > 0 {
                    let _ = server.choose(&signed, interim, chosen).await;
                }
                let _ = server.sign_out(signed).await;
                if left == 0 {
                    return Set::Not(Chosen::Unchanged);
                }
            }
            Ok(None) if opens(name, chosen, server).await => proofs += 1,
            Ok(None) => proofs = 0,
            Err(_) => {
                proofs = 0;
                let _ = server.let_in(&invitation.account).await;
            }
        }
        if proofs == PROOFS {
            return Set::Took;
        }
    }
    Set::NotKnown
}

/// Whether `password` opens the account that signs in as `name`.
async fn opens(name: &str, password: &str, server: &impl Person) -> bool {
    let Ok(Some(signed)) = server.sign_in(name, password).await else {
        return false;
    };
    let _ = server.sign_out(signed).await;
    true
}
