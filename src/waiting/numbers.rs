//! How many wrong passwords an account allows while its invitation is open, and lifting a lock where
//! the server keeps no number of them.

use super::{Noting, Pass, SETTLING};
use crate::formats::waiting::{Settling, Wait};
use crate::locking::{Locking, Short};
use crate::media::Account;

/// How much longer than that a lock is lifted, in seconds: two looks, so that one the server set
/// within that time is met.
const LATEST: u64 = 20;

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
        }
        let widened = number.and_then(|_| self.dialect.widened(&account.policy));
        if let Some(policy) = widened {
            if !self.write(&wait.account, &account.policy, policy).await? {
                return Ok(false);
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

    /// Each account whose person chose a password and is not in yet let in again, where the server
    /// locked it for wrong passwords and has no number of them to raise.
    pub(super) async fn let_in(&self) -> Result<(), Short> {
        if self.dialect.limits_accounts() {
            return Ok(());
        }
        let early = |at: u64| self.now.saturating_sub(at) < self.settling();
        for one in self.waiting.settling.iter().filter(|one| early(one.at)) {
            let account = self.read(&one.account).await?;
            let locked = |one: &Account| !one.disabled && self.dialect.is_locked(&one.policy);
            let policy = account
                .filter(locked)
                .and_then(|one| self.dialect.opened(&one.policy, None));
            if let Some(policy) = policy {
                self.put(&one.account, policy).await?;
            }
        }
        Ok(())
    }

    /// How long after a password was chosen its person is waited for at most, in seconds.
    pub(super) const fn settling(&self) -> u64 {
        if self.dialect.limits_accounts() {
            SETTLING
        } else {
            SETTLING + LATEST
        }
    }
}
