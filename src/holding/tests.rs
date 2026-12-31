use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::formats::decline::{
    File, Key, Lapse, Lapses, Left, Outcome, Refusal, Refusals, Table, TokenHash,
};
use lemonfiber_ports::service::{
    ActedOn, Claimed, Claiming, Declinable, Declined, Declining, Failure, Invitations, KeyHeld,
    Lapsed, LeftBecause, LockStanding, LockUntold, LocksOf, TakenBack,
};

use crate::claiming::Chosen;
use crate::formats::server::Whose;
use crate::serving::whose_locks;

use super::Holding;
use crate::limit::Limit;
use crate::serving::Service;
use crate::settings::Settings;
use lemonfiber_pinned::Https;
use serde_json::json;

fn holding_in(config: &Path) -> Holding {
    Holding(Service::new(
        Settings {
            config: config.to_owned(),
            jellyfin: Https::parse("https://127.0.0.1:9")
                .unwrap_or_else(|| unreachable!("an HTTPS address")),
        },
        Limit::standard(),
    ))
}

struct Config(PathBuf);

impl Config {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("holding-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let _ = std::fs::create_dir_all(&path);
        Self(path)
    }

    fn holding(&self) -> Holding {
        holding_in(&self.0)
    }

    fn read(&self, file: File) -> String {
        std::fs::read_to_string(self.0.join(file.name())).unwrap_or_default()
    }

    fn mode(&self, file: File) -> u32 {
        std::fs::metadata(self.0.join(file.name()))
            .map(|meta| meta.permissions().mode() & 0o777)
            .unwrap_or_default()
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn a_key() -> String {
    ('g'..='z').collect()
}

fn pins() -> Vec<String> {
    vec!["ab".repeat(32), "cd".repeat(32)]
}

fn pins_file(config: &Config) -> String {
    std::fs::read_to_string(config.0.join(crate::formats::decline::File::Pins.name()))
        .unwrap_or_default()
}

fn invitation(token: &str) -> Declinable {
    Declinable {
        token: TokenHash::of(token).as_str().to_owned(),
        account: "4f1c".to_owned(),
        name: "Ana".to_owned(),
        issued: 1_000,
        lapses: 2_000,
        sealed: "sealed".to_owned(),
        code: false,
        keep: false,
    }
}

#[tokio::test]
async fn a_held_key_is_answered_by_its_sha256_and_never_itself() {
    let config = Config::new("held");
    let holding = config.holding();

    assert_eq!(holding.held().await.ok(), Some(None));
    assert!(holding.hold(&a_key(), &pins(), None).await.is_ok());

    let held = holding.held().await.ok().flatten();
    assert_eq!(
        held,
        Some(KeyHeld {
            key: TokenHash::of(&a_key()).as_str().to_owned(),
            pins: pins(),
            server: None,
        })
    );
    assert!(held.is_some_and(|held| held.key != a_key()));
    assert_eq!(config.read(File::Key), format!("{}\n", a_key()));
    assert_eq!(
        pins_file(&config),
        format!("{}\n{}\n", "ab".repeat(32), "cd".repeat(32))
    );
}

#[tokio::test]
async fn the_key_and_the_table_are_readable_by_the_service_alone() {
    let config = Config::new("modes");
    let holding = config.holding();

    assert!(holding.hold(&a_key(), &pins(), None).await.is_ok());
    assert!(holding
        .apply_invitations(&Invitations {
            claimed: Some(Claimed::HasPassword),
            least: None,
            invitations: vec![invitation("token")],
        })
        .await
        .is_ok());

    assert_eq!(config.mode(File::Key), 0o600);
    assert_eq!(config.mode(File::Table), 0o600);
    let pinned = std::fs::metadata(config.0.join(crate::formats::decline::File::Pins.name()))
        .map(|meta| meta.permissions().mode() & 0o777)
        .unwrap_or_default();
    assert_eq!(pinned, 0o600);
}

#[tokio::test]
async fn a_copy_left_behind_lends_the_key_neither_its_permissions_nor_its_text() {
    let config = Config::new("left-behind");
    let left = config.0.join(format!("{}.writing", File::Key.name()));
    let _ = std::fs::write(&left, "stale stale stale");
    let _ = std::fs::set_permissions(&left, std::fs::Permissions::from_mode(0o666));

    assert!(config.holding().hold(&a_key(), &pins(), None).await.is_ok());

    assert_eq!(config.mode(File::Key), 0o600);
    assert_eq!(config.read(File::Key), format!("{}\n", a_key()));
}

#[tokio::test]
async fn a_new_key_takes_the_place_of_the_one_held() {
    let config = Config::new("replaced");
    let holding = config.holding();

    assert!(holding.hold("first", &pins(), None).await.is_ok());
    assert!(holding.hold(&a_key(), &pins(), None).await.is_ok());

    assert_eq!(
        Key::read(&config.read(File::Key))
            .ok()
            .map(|key| key.fingerprint()),
        Some(TokenHash::of(&a_key()).as_str().to_owned())
    );
}

#[tokio::test]
async fn a_key_that_is_empty_or_more_than_one_word_is_refused_and_nothing_is_written() {
    let config = Config::new("refused-key");
    let holding = config.holding();

    for key in ["", "  ", "two words"] {
        assert!(matches!(
            holding.hold(key, &pins(), None).await,
            Err(Failure::Refused { .. })
        ));
    }
    assert_eq!(config.read(File::Key), "");
}

#[tokio::test]
async fn a_pin_that_is_not_a_lower_case_sha256_is_refused_and_nothing_is_written() {
    let config = Config::new("refused-pin");
    let holding = config.holding();

    for pin in ["AB".repeat(32), "ab".repeat(31), "not a pin".to_owned()] {
        assert!(matches!(
            holding.hold(&a_key(), &[pin], None).await,
            Err(Failure::Refused { .. })
        ));
    }
    assert_eq!(config.read(File::Key), "");
    assert_eq!(pins_file(&config), "");
}

#[tokio::test]
async fn a_key_held_with_no_pin_is_held_with_none() {
    let config = Config::new("no-pin");
    let holding = config.holding();

    assert!(holding.hold(&a_key(), &[], None).await.is_ok());

    assert_eq!(
        holding.held().await.ok().flatten().map(|held| held.pins),
        Some(Vec::new())
    );
}

#[tokio::test]
async fn the_invitations_applied_are_the_table_the_service_acts_on() {
    let config = Config::new("applied");
    let holding = config.holding();

    for (asked, least) in [(None, 12), (Some(4), 12), (Some(16), 16)] {
        assert!(holding
            .apply_invitations(&Invitations {
                claimed: Some(Claimed::HasPassword),
                invitations: vec![Declinable {
                    sealed: "sealed".to_owned(),
                    code: true,
                    keep: false,
                    ..invitation("token")
                }],
                least: asked,
            })
            .await
            .is_ok());

        let table = Table::read(&config.read(File::Table)).ok();
        assert_eq!(table.as_ref().map(|table| table.least), Some(least));
        let found = table
            .as_ref()
            .and_then(|table| table.find(&TokenHash::of("token")));
        assert_eq!(found.map(|one| one.account.as_str()), Some("4f1c"));
        assert_eq!(found.map(|one| one.name.as_str()), Some("Ana"));
        assert_eq!(
            found.map(|one| (one.issued, one.lapses)),
            Some((1_000, 2_000))
        );
        assert_eq!(
            found.map(|one| (one.sealed.as_deref(), one.code)),
            Some((Some("sealed"), true))
        );
    }
}

#[tokio::test]
async fn invitations_applied_again_leave_none_of_the_earlier_ones() {
    let config = Config::new("again");
    let holding = config.holding();

    for token in ["first", "second"] {
        assert!(holding
            .apply_invitations(&Invitations {
                claimed: Some(Claimed::HasPassword),
                least: None,
                invitations: vec![invitation(token)],
            })
            .await
            .is_ok());
    }

    let table = Table::read(&config.read(File::Table)).ok();
    assert_eq!(table.as_ref().map(|table| table.invitations.len()), Some(1));
    assert!(table
        .as_ref()
        .and_then(|table| table.find(&TokenHash::of("first")))
        .is_none());
}

#[tokio::test]
async fn an_invitation_whose_token_is_no_sha256_is_refused_and_the_table_kept() {
    let config = Config::new("refused-table");
    let holding = config.holding();
    assert!(holding
        .apply_invitations(&Invitations {
            claimed: Some(Claimed::HasPassword),
            least: None,
            invitations: vec![invitation("token")],
        })
        .await
        .is_ok());
    let before = config.read(File::Table);

    let hash = TokenHash::of("token").as_str().to_owned();
    for token in [
        "the-token-itself".to_owned(),
        hash.to_ascii_uppercase(),
        hash[1..].to_owned(),
        format!("{hash}0"),
    ] {
        let mut one = invitation("token");
        one.token = token;
        assert!(matches!(
            holding
                .apply_invitations(&Invitations {
                    claimed: Some(Claimed::HasPassword),
                    least: None,
                    invitations: vec![invitation("other"), one],
                })
                .await,
            Err(Failure::Refused { .. })
        ));
    }
    assert_eq!(config.read(File::Table), before);
}

#[tokio::test]
async fn what_cannot_be_written_is_refused() {
    let config = Config::new("unwritable");
    let holding = holding_in(&config.0.join("missing"));

    assert!(matches!(
        holding.hold(&a_key(), &pins(), None).await,
        Err(Failure::Refused { .. })
    ));
    assert!(matches!(
        holding
            .apply_invitations(&Invitations {
                claimed: Some(Claimed::HasPassword),
                least: None,
                invitations: vec![invitation("token")],
            })
            .await,
        Err(Failure::Refused { .. })
    ));
}

fn lapse(token: &str, outcome: Outcome) -> Lapse {
    Lapse {
        token: TokenHash::of(token),
        account: format!("account-{token}"),
        name: format!("name-{token}"),
        issued: 10,
        at: 20,
        outcome,
    }
}

#[tokio::test]
async fn every_refusal_recorded_is_answered_by_its_token_s_sha256_alone() {
    let config = Config::new("refusals");
    let refusals = Refusals::default()
        .with(Refusal {
            token: TokenHash::of("first"),
            account: "one".to_owned(),
            at: 5,
        })
        .with(Refusal {
            token: TokenHash::of("second"),
            account: "two".to_owned(),
            at: 6,
        });
    let _ = std::fs::write(config.0.join(File::Refusals.name()), refusals.written());

    let answer = config.holding().refusals().await;

    assert_eq!(
        answer.ok(),
        Some(vec![
            Declined {
                token: TokenHash::of("first").as_str().to_owned(),
                account: "one".to_owned(),
                at: 5,
            },
            Declined {
                token: TokenHash::of("second").as_str().to_owned(),
                account: "two".to_owned(),
                at: 6,
            },
        ])
    );
}

#[tokio::test]
async fn every_lapse_recorded_is_answered_with_what_became_of_its_account() {
    let config = Config::new("lapses");
    let outcomes = [
        (Outcome::Removed, TakenBack::Removed),
        (Outcome::SwitchedOff, TakenBack::SwitchedOff),
        (
            Outcome::Left(Left::Claimed),
            TakenBack::Left {
                why: LeftBecause::Claimed,
            },
        ),
        (
            Outcome::Left(Left::Administrator),
            TakenBack::Left {
                why: LeftBecause::Administrator,
            },
        ),
        (
            Outcome::Left(Left::Disabled),
            TakenBack::Left {
                why: LeftBecause::Disabled,
            },
        ),
        (
            Outcome::Left(Left::Gone),
            TakenBack::Left {
                why: LeftBecause::Gone,
            },
        ),
        (
            Outcome::Left(Left::Reoffered),
            TakenBack::Left {
                why: LeftBecause::Reoffered,
            },
        ),
        (
            Outcome::Left(Left::Unmatched),
            TakenBack::Left {
                why: LeftBecause::Unmatched,
            },
        ),
    ];
    let lapses = outcomes
        .iter()
        .enumerate()
        .fold(Lapses::default(), |lapses, (at, (outcome, _))| {
            lapses.with(lapse(&at.to_string(), *outcome))
        });
    let _ = std::fs::write(config.0.join(File::Lapses.name()), lapses.written());

    let answer = config.holding().lapses().await.unwrap_or_default();

    assert_eq!(
        answer,
        outcomes
            .iter()
            .enumerate()
            .map(|(at, (_, outcome))| Lapsed {
                token: TokenHash::of(&at.to_string()).as_str().to_owned(),
                account: format!("account-{at}"),
                name: format!("name-{at}"),
                issued: 10,
                at: 20,
                outcome: *outcome,
            })
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn nothing_recorded_yet_is_answered_as_nothing() {
    let config = Config::new("unrecorded");
    let holding = config.holding();

    assert_eq!(holding.refusals().await.ok(), Some(Vec::new()));
    assert_eq!(holding.lapses().await.ok(), Some(Vec::new()));
}

#[tokio::test]
async fn a_record_that_cannot_be_read_is_refused_by_name() {
    let config = Config::new("unreadable-records");
    let holding = config.holding();
    let _ = std::fs::write(config.0.join(File::Refusals.name()), "not a record");
    let _ = std::fs::create_dir(config.0.join(File::Lapses.name()));

    let refusals = holding.refusals().await;
    let lapses = holding.lapses().await;

    assert!(
        matches!(&refusals, Err(Failure::Refused { detail, .. }) if detail.contains(File::Refusals.name())),
        "{refusals:?}"
    );
    assert!(
        matches!(&lapses, Err(Failure::Refused { detail, .. }) if detail.contains(File::Lapses.name())),
        "{lapses:?}"
    );
    let _ = std::fs::remove_dir(config.0.join(File::Lapses.name()));
    let _ = std::fs::write(config.0.join(File::Lapses.name()), "not a record");
    assert!(matches!(
        holding.lapses().await,
        Err(Failure::Refused { .. })
    ));
}

#[tokio::test]
async fn the_page_is_answered_at_the_path_the_service_serves_it_under() {
    let config = Config::new("page");

    assert_eq!(
        config.holding().page().await.ok().as_deref(),
        Some("/invitation/{token}")
    );
}

#[tokio::test]
async fn a_record_set_aside_twice_at_one_moment_keeps_both() {
    let config = Config::new("set-aside");
    let name = File::Refusals.name();
    let _ = std::fs::write(config.0.join(name), "first");
    let first = super::set_aside(&config.0, name, 7).await.ok();
    let _ = std::fs::write(config.0.join(name), "second");
    let second = super::set_aside(&config.0, name, 7).await.ok();

    let held = |aside: Option<PathBuf>| aside.and_then(|path| std::fs::read_to_string(path).ok());
    assert_ne!(first, second);
    assert_eq!(held(first).as_deref(), Some("first"));
    assert_eq!(held(second).as_deref(), Some("second"));
    assert!(!config.0.join(name).exists());
}

#[tokio::test]
async fn a_record_set_aside_is_known_to_have_been_and_none_before_it() {
    let config = Config::new("set-aside-known");
    let name = File::Refusals.name();
    let _ = std::fs::write(config.0.join(name), "unreadable");

    let before = super::perhaps_set_aside(&config.0, name).await;
    let _ = super::set_aside(&config.0, name, 7).await;

    assert!(!before);
    assert!(super::perhaps_set_aside(&config.0, name).await);
}

#[tokio::test]
async fn a_directory_that_cannot_be_listed_may_hold_a_record_set_aside() {
    let config = Config::new("set-aside-unlisted");

    assert!(super::perhaps_set_aside(&config.0.join("not-there"), File::Refusals.name()).await);
}

/// The server handed over with a key is the one named with it, and stays where a later key
/// names none.
#[tokio::test]
async fn the_media_server_handed_over_is_kept_and_answered() {
    let config = Config::new("server");
    let holding = config.holding();
    let emby = ActedOn {
        native: "emby".to_owned(),
        address: "https://emby:8920".to_owned(),
        locks: Some(LocksOf::Everybody),
    };

    let handed = holding.hold(&a_key(), &pins(), Some(emby.clone())).await;
    assert!(handed.is_ok());
    assert!(holding.hold("another", &pins(), None).await.is_ok());

    let held = holding.held().await.ok().flatten();
    assert_eq!(held.and_then(|held| held.server), Some(emby));
}

#[tokio::test]
async fn a_media_server_this_service_cannot_act_on_is_refused_and_no_key_is_taken() {
    let config = Config::new("server-refused");
    for (native, address) in [
        ("plex", "https://plex:32400"),
        ("jellyfin", "http://jellyfin:8096"),
    ] {
        let server = ActedOn {
            native: native.to_owned(),
            address: address.to_owned(),
            locks: None,
        };

        let handed = config.holding().hold(&a_key(), &pins(), Some(server)).await;

        assert!(matches!(handed, Err(Failure::Refused { .. })), "{native}");
        assert_eq!(config.read(File::Key), "");
    }
}

/// Whose locks may be taken over is kept with the server it is said of, and answered: everybody's
/// where it is not said, and nobody's where what is kept cannot be read.
#[tokio::test]
async fn whose_locks_may_be_taken_over_is_kept_with_the_server() {
    let config = Config::new("whose-locks");
    assert_eq!(whose_locks(&config.0).await, Whose::Everybody);
    let named = LocksOf::Named {
        accounts: vec!["4F1C".to_owned()],
    };
    for (said, whose) in [
        (None, Whose::Everybody),
        (Some(LocksOf::Everybody), Whose::Everybody),
        (Some(named), Whose::Named(vec!["4F1C".to_owned()])),
    ] {
        let server = ActedOn {
            native: "jellyfin".to_owned(),
            address: "https://jellyfin:8920".to_owned(),
            locks: said,
        };
        let holding = config.holding();

        let handed = holding.hold(&a_key(), &pins(), Some(server.clone())).await;

        assert!(handed.is_ok());
        let held = holding.held().await.ok().flatten();
        assert_eq!(held.and_then(|held| held.server), Some(server));
        assert_eq!(whose_locks(&config.0).await, whose);
    }

    let _ = std::fs::write(config.0.join(File::Server.name()), "no server");
    assert_eq!(whose_locks(&config.0).await, Whose::Named(Vec::new()));
    let _ = std::fs::write(config.0.join(File::Server.name()), [0xff, 0xfe]);
    assert_eq!(whose_locks(&config.0).await, Whose::Named(Vec::new()));
}

/// Everything a hold set aside is answered while it stands, so it can be put back where this
/// service does not come back.
#[tokio::test]
async fn every_lock_recorded_is_answered_with_how_it_stands() {
    let config = Config::new("locks");
    let aside = json!({"provider": "own", "allowed": 5});
    let told = [
        (json!("seen"), LockStanding::Held, false),
        (json!({"taking": aside}), LockStanding::Held, true),
        (json!({"held": aside}), LockStanding::Held, true),
        (json!("lifted"), LockStanding::Lifted, false),
        (json!("left-off"), LockStanding::LeftOff, false),
    ];
    let untold = [
        ("late", LockUntold::Late),
        ("ahead", LockUntold::Ahead),
        ("uncounted", LockUntold::Uncounted),
        ("unread", LockUntold::Unread),
        ("refused", LockUntold::Refused),
        ("unrecorded", LockUntold::Unrecorded),
    ]
    .map(|(name, why)| {
        (
            json!({"not-told": name}),
            LockStanding::NotTold { why },
            false,
        )
    });
    let all: Vec<_> = told.into_iter().chain(untold).collect();
    let mut kept: Vec<_> = all.iter().map(|(standing, ..)| standing.clone()).collect();
    kept.push(json!("gone"));
    let kept: Vec<_> = kept
        .into_iter()
        .map(|standing| {
            json!({"account": "4f1c", "name": "ana", "administrator": true, "at": 10,
                "until": 910, "standing": standing, "refused_since": 20})
        })
        .collect();
    let text = json!({"format": 1, "seen": {"at": 1, "entries": []}, "unlooked_since": 30,
        "kept": kept, "blurred": [{"number": 4, "met": 40}], "reconciled": true});
    let _ = std::fs::write(config.0.join(File::Locks.name()), text.to_string());

    let answer = config.holding().locks().await.unwrap_or_default();

    assert_eq!(answer.unlooked_since, Some(30));
    let unread = answer.unread.first().map(|one| (one.number, one.met));
    assert_eq!(unread, Some((Some(4), 40)));
    let stands: Vec<_> = answer
        .locks
        .iter()
        .map(|lock| (lock.standing, lock.aside.is_some()))
        .collect();
    let expected: Vec<_> = all
        .iter()
        .map(|(_, stands, aside)| (*stands, *aside))
        .collect();
    assert_eq!(stands, expected);
    assert!(answer.locks.iter().all(|lock| {
        (lock.at, lock.until, lock.refused_since) == (10, 910, Some(20)) && lock.administrator
    }));
}

/// A claim and a used code are answered without the media server, and a record that cannot be
/// read is refused rather than answered empty.
#[tokio::test]
async fn an_unreadable_record_of_claims_codes_or_locks_is_refused() {
    for file in [File::Claims, File::Waiting, File::Locks] {
        let config = Config::new(&format!("unread-{}", file.name()));
        let _ = std::fs::write(config.0.join(file.name()), "not a record");
        let holding = config.holding();

        let refused = if file == File::Locks {
            holding.locks().await.err()
        } else {
            holding.claims().await.err()
        };

        assert!(matches!(&refused, Some(Failure::Refused { detail, .. })
            if detail.contains(file.name())));
    }
}

/// Some network shares let no directory be synced. The file is there all the same.
#[tokio::test]
async fn a_record_stands_though_its_directory_cannot_be_synced() {
    let config = Config::new("unsynced");
    let may = |mode| std::fs::set_permissions(&config.0, std::fs::Permissions::from_mode(mode));
    assert!(may(0o300).is_ok());

    let written = super::replaced(&config.0, "one.json", "whole").await;

    assert!(may(0o700).is_ok());
    assert!(written.is_ok(), "{written:?}");
    let read = std::fs::read_to_string(config.0.join("one.json"));
    assert_eq!(read.ok().as_deref(), Some("whole"));
}

/// Minor 3 brought the words for what is not certain. A core that is told of minor 2 reads none of
/// them, and what it reads promises nothing that is not so.
#[test]
fn a_claim_is_answered_in_the_words_of_the_minor_that_is_declared() {
    let unsure = Chosen::Unsure { said_yes: true };
    for (came, older, newer) in [
        (Chosen::Claimed, Claiming::Claimed, Claiming::Claimed),
        (
            Chosen::ClaimedNotAlone,
            Claiming::Claimed,
            Claiming::ClaimedNotAlone,
        ),
        (Chosen::ClaimedOff, Claiming::Used, Claiming::NotCertain),
        (unsure, Claiming::Used, Claiming::NotCertain),
        (Chosen::Earlier, Claiming::Used, Claiming::Earlier),
        (Chosen::Used, Claiming::Used, Claiming::Used),
        (Chosen::NotOpen, Claiming::NotOpen, Claiming::NotOpen),
        (
            Chosen::TooShort(12),
            Claiming::TooShort { least: 12 },
            Claiming::TooShort { least: 12 },
        ),
        (Chosen::Unchanged, Claiming::Unchanged, Claiming::Unchanged),
    ] {
        assert_eq!(super::told(came, 2), older);
        assert_eq!(super::told(came, 3), newer);
    }
}
