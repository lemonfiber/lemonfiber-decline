//! Every conformance recording, held to the one judge the core reads recordings with, and the
//! contract the service says it speaks and what it offers of it, held to its manifest.

use std::path::Path;

use lemonfiber_plugin::conformance::{unpassed, unsaid};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn every_case_the_manifest_declares_passes_the_judge_the_core_reads_recordings_with() {
    assert_eq!(unpassed(root()), Vec::<String>::new());
}

#[test]
fn the_service_speaks_and_offers_exactly_what_the_manifest_names() {
    assert_eq!(
        unsaid(root(), "decline", &lemonfiber_decline::about()),
        Vec::<String>::new()
    );
}
