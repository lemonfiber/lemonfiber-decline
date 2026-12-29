//! Reading the server's log whole, and telling how far back it reaches.

use std::collections::BTreeMap;

use axum::http::Uri;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::super::{iso, seconds, Server as _, PAGE};
use super::{jellyfin, nowhere, Dialect, Reached};
use crate::locking::{Locking as _, Not};

/// When the invitation was issued.
const ISSUED: u64 = 1_790_812_800;

/// An entry of the kind `kind` about the account `known`, `after` seconds from [`ISSUED`].
fn entry(id: usize, kind: &str, after: i64) -> Value {
    let at = iso(ISSUED.saturating_add_signed(after));
    json!({"Id": id, "Type": kind, "UserId": "known", "Date": at})
}

/// A server answering with its log as the real one does: from the moment asked for on, newest
/// first, and a hundred entries where no number is named.
fn keeping(entries: Vec<Value>) -> Reached {
    let answer = move |asked: Uri| {
        let asked = reqwest::Url::parse(&format!("https://log{asked}"));
        let asked: BTreeMap<String, String> = asked
            .map(|asked| asked.query_pairs().into_owned().collect())
            .unwrap_or_default();
        let from = asked.get("minDate").and_then(|date| seconds(date));
        let number = |name: &str| asked.get(name).and_then(|one| one.parse().ok());
        let since = |one: &&Value| {
            let at = one.get("Date").and_then(Value::as_str).and_then(seconds);
            from.is_none() || at >= from
        };
        let found: Vec<Value> = entries.iter().filter(since).cloned().collect();
        let start = number("startIndex").unwrap_or(0);
        let limit = number("limit").unwrap_or(100);
        let items: Vec<&Value> = found.iter().skip(start).take(limit).collect();
        let page = Json(json!({"TotalRecordCount": found.len(), "Items": items}));
        async move { page }
    };
    answering(Router::new().route("/System/ActivityLog/Entries", get(answer)))
}

/// Where `app` answers.
pub(super) fn answering(app: Router) -> Reached {
    lemonfiber_pinned::fake::tls(app).map_or_else(nowhere, |served| Reached {
        base: served.base.to_string(),
        pin: served.pin,
    })
}

/// `count` entries a lively house writes after everything else.
fn lively(count: usize) -> Vec<Value> {
    (0..count)
        .map(|id| entry(1_000 + id, "SessionStarted", 9_000))
        .collect()
}

#[tokio::test]
async fn a_claim_older_than_any_number_of_other_entries_is_found() {
    for others in [0, 99, 100, PAGE, 2 * PAGE + 1] {
        let mut entries = lively(others);
        entries.push(entry(2, "UserPasswordChanged", 60));
        entries.push(entry(1, "UserCreated", -60));
        let server = jellyfin(keeping(entries));

        let said = server.claimed_since("known", ISSUED).await;

        assert_eq!(said, Ok(true), "{others}");
    }
}

#[tokio::test]
async fn a_lock_older_than_any_number_of_other_entries_is_found() {
    let mut entries = lively(PAGE + 1);
    entries.push(entry(2, "UserLockedOut", 60));

    let read = jellyfin(keeping(entries)).locked_since(ISSUED).await;

    assert!(read.is_ok_and(|locks| matches!(locks.as_slice(), [Ok(one)] if one.number == 2)));
}

#[tokio::test]
async fn nobody_claimed_only_where_the_log_reaches_back_to_before_the_invitation() {
    for (oldest, said) in [
        (Some(-1), Ok(false)),
        (Some(0), Err(Not::Given)),
        (Some(1), Err(Not::Given)),
        (None, Err(Not::Given)),
    ] {
        let mut entries = Vec::new();
        if let Some(after) = oldest {
            entries = lively(150);
            entries.push(entry(1, "UserCreated", after));
        }
        let server = jellyfin(keeping(entries));

        let read = server.claimed_since("known", ISSUED).await;

        assert_eq!(read, said, "{oldest:?}");
    }
}

#[tokio::test]
async fn a_log_that_cannot_be_read_whole_says_nothing() {
    for answer in [
        json!({}),
        json!([]),
        json!({"Items": "none", "TotalRecordCount": 1}),
        json!({"Items": []}),
        json!({"Items": [], "TotalRecordCount": 7}),
        json!({"Items": [entry(1, "UserCreated", -60)], "TotalRecordCount": 1_000_000}),
    ] {
        let said = answer.clone();
        let app = Router::new().route(
            "/System/ActivityLog/Entries",
            get(move || async move { Json(said) }),
        );
        let server = jellyfin(answering(app));

        let claimed = server.claimed_since("known", ISSUED).await;
        let locked = server.locked_since(ISSUED).await;

        assert_eq!(claimed, Err(Not::Given), "{answer}");
        assert_eq!(locked, Err(Not::Given), "{answer}");
    }
}

/// Emby names a password that moved and not whose, so an account counts as unclaimed only
/// where nobody's moved since the invitation and its log reaches back to before that.
#[tokio::test]
async fn emby_says_nobody_claimed_only_where_no_password_moved_at_all() {
    let moved = |after| {
        let mut entry = entry(2, "user.passwordchanged", after);
        if let Some(fields) = entry.as_object_mut() {
            fields.remove("UserId");
        }
        entry
    };
    let mut undated = moved(60);
    if let Some(fields) = undated.as_object_mut() {
        fields.insert("Date".to_owned(), json!("one day"));
    }
    for (entries, said) in [
        (vec![entry(1, "user.created", -60)], Ok(false)),
        (vec![moved(-30), entry(1, "user.created", -60)], Ok(false)),
        (
            vec![moved(60), entry(1, "user.created", -60)],
            Err(Not::Given),
        ),
        (vec![entry(1, "user.created", 60)], Err(Not::Given)),
    ] {
        let mut server = jellyfin(keeping(entries));
        server.dialect = Dialect::Emby;

        assert_eq!(server.claimed_since("known", ISSUED).await, said);
        assert!(!server.logs_by_account());
    }
    assert!(super::super::somebodys_moved(&[undated], ISSUED));
}
