//! What the decline service says of itself to the core, which its program answers and its
//! tests hold to `plugin.toml`.

use lemonfiber_contract::adapter::About;
use lemonfiber_contract::capabilities::invite::decline;

/// What it calls itself as the upstream it answers for.
pub const UPSTREAM: &str = "lemonfiber decline";

/// What it says it is: the one contract it speaks, for itself.
#[must_use]
pub fn about() -> About {
    About {
        speaks: vec![lemonfiber_contract::spoken(
            decline::CAPABILITY,
            decline::MAJOR,
        )],
        upstream: UPSTREAM.to_owned(),
        releases: Vec::new(),
    }
}
