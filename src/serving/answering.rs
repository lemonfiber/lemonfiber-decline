//! What the page of an invitation answers, to a visit, a chosen password and a refusal.
//!
//! Its address holds the invitation's secret, so no answer may be kept or name it to another
//! site, and nothing here writes it down. Whoever does not hold a secret of the core's table is
//! told one and the same thing, before the media server is asked anything.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::rejection::FormRejection;
use axum::extract::{ConnectInfo, Form, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::choosing::claimed;
use super::recording::Records;
use super::{fresh, media_server, now, Service};
use crate::claiming::Chosen;
use crate::declining::{decline, standing, On, Standing};
use crate::formats::claim::ChosenAt;
use crate::formats::decline::{File, Refusals, Table};
use crate::formats::Unreadable;
use crate::locking::Beneath;
use crate::page::{page, Asked, Said, Wrong};

/// The password somebody chose, typed twice.
#[derive(Default, Deserialize)]
pub(super) struct Typed {
    #[serde(default)]
    password: String,
    #[serde(default)]
    again: String,
}

/// Where the invitation `token` opens stands, with the table it is in, or why that cannot be
/// told. Where the record of refusals cannot be read it reads as open: a declined account is
/// switched off, so no password is chosen for it, and the next refusal starts a fresh record.
async fn stands(service: &Service, token: &str) -> Result<(Standing, Table), Unreadable> {
    let records = Records(&service.settings.config);
    let table = records.table().await?;
    let on = On {
        table: &table,
        refusals: &records.refusals().await.unwrap_or_default(),
        claims: &records.claims().await?,
    };
    let standing = standing(token, now(), &on);
    Ok((standing, table))
}

/// The page to choose a password on, for the invitation `token` opens, or what to say instead
/// of it.
async fn asked(service: &Service, token: &str) -> Result<(String, u32), Said<'static>> {
    match stands(service, token).await {
        Ok((Standing::Open(name), table)) => Ok((name, table.least)),
        Ok((standing, _)) => Err(Said::Standing(standing)),
        Err(unreadable) => {
            eprintln!("decline: an invitation was not answered, because {unreadable}");
            Err(Said::Untold)
        }
    }
}

/// Whether what is typed on the page crosses the network encrypted, as the proxy in front of
/// this service says.
fn encrypted(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .is_some_and(|proto| proto.as_bytes().eq_ignore_ascii_case(b"https"))
}

/// The page for the invitation `token` opens. A visit changes nothing and asks the media
/// server nothing.
pub(super) async fn shown(
    State(service): State<Arc<Service>>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Response {
    match asked(&service, &token).await {
        Ok((name, least)) => answer(
            StatusCode::OK,
            &Said::Asked(Asked {
                token: &token,
                name: &name,
                least,
                encrypted: encrypted(&headers),
                wrong: None,
            }),
        ),
        Err(said) => answer(StatusCode::OK, &said),
    }
}

/// Choose the password typed for the account of the invitation `token` opens.
pub(super) async fn password(
    State(service): State<Arc<Service>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    headers: HeaderMap,
    typed: Result<Form<Typed>, FormRejection>,
) -> Response {
    if !service.limiter.lock().await.admits(from.ip(), now()) {
        return answer(StatusCode::TOO_MANY_REQUESTS, &Said::Limited);
    }
    let (name, least) = match asked(&service, &token).await {
        Ok(open) => open,
        Err(said) => return answer(StatusCode::OK, &said),
    };
    let typed = typed.map(|Form(typed)| typed).unwrap_or_default();
    let wrong = if typed.password == typed.again {
        match claimed(&service, ChosenAt::Page, (&token, &typed.password)).await {
            Chosen::Claimed => return answer(StatusCode::OK, &Said::Chosen(name)),
            Chosen::Used => return answer(StatusCode::OK, &Said::Standing(Standing::Accepted)),
            Chosen::NotOpen => {
                return answer(StatusCode::OK, &Said::Standing(Standing::NoLongerOpen))
            }
            Chosen::Unchanged => Wrong::Unanswered,
            Chosen::TooShort(_) => Wrong::Short,
        }
    } else {
        Wrong::Differ
    };
    answer(
        StatusCode::OK,
        &Said::Asked(Asked {
            token: &token,
            name: &name,
            least,
            encrypted: encrypted(&headers),
            wrong: Some(wrong),
        }),
    )
}

/// Decline the invitation `token` opens, and say what came of it.
pub(super) async fn declined(
    State(service): State<Arc<Service>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
) -> Response {
    if !service.limiter.lock().await.admits(from.ip(), now()) {
        return answer(StatusCode::TOO_MANY_REQUESTS, &Said::Limited);
    }
    let _recording = service.recording.lock().await;
    match turned_down(&service, &token, now()).await {
        Ok(standing) => answer(StatusCode::OK, &Said::Standing(standing)),
        Err(unreadable) => {
            eprintln!("decline: no invitation was declined, because {unreadable}");
            answer(StatusCode::OK, &Said::Untold)
        }
    }
}

/// The invitation `token` opens declined at `at` and recorded, where the caller holds the lock
/// on what is recorded.
///
/// Where the record of refusals held cannot be read, it is set aside and a fresh one started,
/// so what it held is kept and the core reads this refusal.
async fn turned_down(service: &Service, token: &str, at: u64) -> Result<Standing, Unreadable> {
    let config = &service.settings.config;
    let records = Records(config);
    let (table, claims, waiting) = (
        records.table().await?,
        records.claims().await?,
        records.waiting().await?,
    );
    let (refusals, unread) = match records.refusals().await {
        Ok(refusals) => (refusals, None),
        Err(unreadable) => (Refusals::default(), Some(unreadable)),
    };
    let on = On {
        table: &table,
        refusals: &refusals,
        claims: &claims,
    };
    let open = standing(token, at, &on);
    if !matches!(open, Standing::Open(_)) {
        return Ok(open);
    }
    let Some(server) = media_server(&service.settings).await else {
        return Ok(Standing::Refused);
    };
    let locks = records.locks().await.unwrap_or_default();
    let server = Beneath {
        server: &server,
        locks: &locks,
        waiting: &waiting,
    };
    let (standing, after) = decline(token, at, &on, &server).await;
    if standing == Standing::Declined && !recorded(&records, unread, &after, at).await {
        eprintln!("decline: the account was disabled and the refusal could not be recorded");
    }
    Ok(standing)
}

/// Record `refusals`, and whether they were recorded. Where the record held is `unread`, it is
/// set aside first; where it cannot be set aside, it is kept as it is and nothing is written
/// over it.
async fn recorded(
    records: &Records<'_>,
    unread: Option<Unreadable>,
    refusals: &Refusals,
    at: u64,
) -> bool {
    if let Some(unreadable) = unread {
        if !fresh(records.0, File::Refusals, &unreadable, at).await {
            return false;
        }
    }
    records.write(File::Refusals, &refusals.written()).await
}

/// A page, with the headers that keep it from being framed, stored, named to another site or
/// used to load anything.
fn answer(status: StatusCode, said: &Said<'_>) -> Response {
    let mut response = (status, page(said)).into_response();
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
             frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    response
}
