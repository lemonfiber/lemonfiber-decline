//! Which accounts no password opens, read from the list of every account.

use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::jellyfin;
use super::log::answering;
use crate::locking::{Locking as _, Not, NOBODY};

/// What the server says of the accounts no password opens where `GET /Users` answers this.
async fn shut(status: StatusCode, answer: Value) -> Result<Vec<Option<String>>, Not> {
    let app = Router::new().route("/Users", get(move || async move { (status, Json(answer)) }));
    let read = jellyfin(answering(app)).shut().await?;
    Ok(read.into_iter().map(|one| one.id).collect())
}

#[tokio::test]
async fn only_the_accounts_no_password_opens_are_listed() {
    let account = |id: &str, provider: &str| {
        json!({"Id": id, "Policy": {
            "IsAdministrator": false,
            "AuthenticationProviderId": provider,
        }})
    };
    let all = json!([
        account("ana", NOBODY),
        account("ben", "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider"),
        account("cas", "Ldap"),
        {"Id": "no policy"},
        account("dee", NOBODY),
    ]);

    let read = shut(StatusCode::OK, all).await;

    let named = |id: &str| Some(id.to_owned());
    assert_eq!(read, Ok(vec![named("ana"), named("dee")]));
}

#[tokio::test]
async fn a_list_of_accounts_that_cannot_be_read_is_no_empty_one() {
    for (status, answer, not) in [
        (StatusCode::OK, json!({"Items": []}), Not::Given),
        (StatusCode::NOT_FOUND, json!([]), Not::Given),
        (StatusCode::UNAUTHORIZED, json!([]), Not::Keyed),
        (StatusCode::SERVICE_UNAVAILABLE, json!([]), Not::Answered),
    ] {
        assert_eq!(shut(status, answer).await, Err(not), "{status}");
    }
}
