//! Trying again with a password nobody could be certain of.
//!
//! The media server was silent, or somebody's wrong passwords kept the account locked, just as it
//! was to prove itself. The password is still at hand, in memory alone, so the same claim is made
//! again until it is certain or five minutes are over. A service that stops in between forgets it.

use std::sync::Arc;
use std::time::Duration;

use super::super::Service;
use super::once;
use crate::claiming::Chosen;
use crate::formats::claim::ChosenAt;
use crate::formats::TokenHash;

/// How long before each try.
pub(super) const APART: Duration = Duration::from_secs(15);

/// How many there are at most: five minutes of them.
const TRIES: usize = 20;

impl Service {
    /// The number of the newest password nobody could be certain of that was typed with the
    /// invitation `token` opens, this one counted.
    pub(super) async fn turn(&self, token: &TokenHash) -> u64 {
        let mut turns = self.turns.lock().await;
        let turn = turns.entry(token.as_str().to_owned()).or_default();
        *turn += 1;
        *turn
    }

    /// Whether nobody typed another with it since `turn`.
    async fn is_newest(&self, token: &TokenHash, turn: u64) -> bool {
        self.turns.lock().await.get(token.as_str()) == Some(&turn)
    }
}

/// The password `wanted` chosen `by` whoever holds `secret`, tried again every `apart` until it is
/// certain what became of it, or until another one was typed since `turn`: the newest is the one
/// its person was told about.
pub(in crate::serving) async fn again(
    service: Arc<Service>,
    (by, turn): (ChosenAt, u64),
    (secret, wanted): (String, String),
    apart: Duration,
) {
    let token = TokenHash::of(&secret);
    for _ in 0..TRIES {
        tokio::time::sleep(apart).await;
        if !service.is_newest(&token, turn).await {
            return;
        }
        let came = once(&service, by, (&secret, &wanted)).await;
        if !matches!(came, Chosen::Unsure { .. }) {
            return;
        }
    }
}
