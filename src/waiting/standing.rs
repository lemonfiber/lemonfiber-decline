//! Seeing what was written to an account stand.
//!
//! Jellyfin writes a whole account down when a device that was quiet for a while asks for
//! something. One that read the account a moment before this service wrote it puts back what was
//! there, and the server had answered yes.

use super::{Noting, Pass};
use crate::locking::{Locking, Short};

impl<S: Locking, N: Noting> Pass<'_, S, N> {
    /// Everything written to an account at an earlier look read back: written again where the
    /// server put back what was there before, and seen where it stands or where somebody wrote
    /// something else. An account held for wrong passwords since is the hold's to see to, and one
    /// that is gone or administers the server is not written.
    pub(super) async fn stood(&mut self) -> Result<(), Short> {
        for one in self.waiting.unseen.clone() {
            if self.known.spares(&one.account) {
                continue;
            }
            if self.known.locks.aside(&one.account).is_none() {
                let read = match self.server.account_of(&one.account).await {
                    Ok(read) => read.filter(|account| !account.administrator),
                    Err(not) => match Short::of(not) {
                        Some(short) => return Err(short),
                        None => continue,
                    },
                };
                if let Some(policy) = read.and_then(|account| one.again(&account.policy)) {
                    self.put(&one.account, policy).await?;
                    continue;
                }
            }
            self.noted(self.waiting.clone().seen(&one.account)).await?;
        }
        Ok(())
    }
}
