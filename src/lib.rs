//! What the decline service says of itself to the core, which its program answers and its
//! tests hold to `plugin.toml`.

use lemonfiber_contract::adapter::{About, Statement};
use lemonfiber_contract::capabilities::invite::decline;
use lemonfiber_contract::Spoken;

/// What it calls itself as the upstream it answers for.
pub const UPSTREAM: &str = "lemonfiber decline";

/// The minor of `invite.decline` it answers up to.
pub const MINOR: u32 = 2;

/// Each contract it speaks.
const SPEAKS: &[Spoken] = &[decline::speaking(MINOR)];

/// What it states of itself: the one contract it speaks, every operation of it offered, for
/// itself.
#[must_use]
pub fn statement() -> Statement {
    Statement {
        speaks: SPEAKS,
        upstream: UPSTREAM,
        releases: Vec::new(),
    }
}

/// What it says it is, as its statement comes to.
#[must_use]
pub fn about() -> About {
    statement().about()
}
