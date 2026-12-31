//! How many wrong passwords an account allows while its invitation is open.

use super::{Noting, Pass};
use crate::formats::waiting::{Settling, Wait};
use crate::locking::{Locking, Short};
use crate::media::Account;

impl<S: Locking, N: Noting> Pass<'_, S, N> {
    /// Wrong passwords locking nothing on the `account` of `wait`, and whether that was written. A
    /// number somebody set there since is recorded first, so it is the one that comes back.
    pub(super) async fn widened(
        &mut self,
        wait: &mut Wait,
        account: &Account,
    ) -> Result<bool, Short> {
        let number = self.dialect.allowed(&account.policy, None, true);
        if number.is_some() {
            if number != wait.allowed {
                wait.allowed = number;
                self.noted(self.waiting.clone().with(wait.clone())).await?;
            }
            if let Some(policy) = self.dialect.widened(&account.policy) {
                if !self.write(&wait.account, &account.policy, policy).await? {
                    return Ok(false);
                }
            }
        }
        wait.opened = true;
        self.noted(self.waiting.clone().with(wait.clone())).await?;
        Ok(true)
    }

    /// When somebody was last in the account of `wait` recorded, where it is not known what became
    /// of the password its person chose and nothing says when anybody was in before they can have
    /// used it. A sign-in after that moment is theirs.
    pub(super) async fn watched(&mut self, wait: &Wait) -> Result<(), Short> {
        let known = self.waiting.settling_under(&wait.token);
        if known.is_some_and(|one| one.last_in != Some(u64::MAX)) {
            return Ok(());
        }
        let at = known.map_or(self.now, |one| one.at);
        let Some(account) = self.read(&wait.account).await? else {
            return Ok(());
        };
        let watched = Settling {
            token: wait.token.clone(),
            account: wait.account.clone(),
            last_in: account.last_in,
            at,
        };
        self.noted(self.waiting.clone().chosen(watched)).await
    }
}
