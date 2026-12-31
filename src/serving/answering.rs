//! What the page of an invitation answers, to a visit, a chosen password and a refusal.
//!
//! Its address holds the invitation's secret, so no answer may be kept or name it to another
//! site, and nothing here writes it down. Whoever does not hold a secret of the core's table is
//! told one and the same thing, before the media server is asked anything.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Form, FromRequest as _, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::choosing::{claimed, settled_since};
use super::listening::Bounds;
use super::recording::Records;
use super::{now, Service};
use crate::claiming::Chosen;
use crate::declining::{standing, On, Standing};
use crate::formats::claim::ChosenAt;
use crate::formats::TokenHash;
use crate::page::{page, Asked, Said, Wrong};

/// The password somebody chose, typed twice.
#[derive(Default, Deserialize)]
pub(super) struct Typed {
    #[serde(default)]
    password: String,
    #[serde(default)]
    again: String,
}

/// The name of whom the open invitation `token` opens is for and the fewest characters their
/// password may have, or what to say instead.
///
/// Where something is sent, `from` is whose it counts against: the invitation's own where the
/// secret is one of the table, so nobody else uses that up, and otherwise the sender's.
///
/// Where the record of refusals or lapses cannot be read it reads as open: an account that was
/// declined or taken back is switched off, so no password is chosen for it, and the next
/// refusal starts a fresh record.
async fn asked(
    service: &Service,
    token: &str,
    from: Option<SocketAddr>,
) -> Result<(String, u32), Said<'static>> {
    let records = Records(&service.settings.config);
    let hash = TokenHash::of(token);
    let table = records.table().await;
    if let Some(from) = from {
        let known = table
            .as_ref()
            .is_ok_and(|table| table.find(&hash).is_some());
        let whose = if known {
            hash.as_str().to_owned()
        } else {
            from.ip().to_string()
        };
        if !service.admits(whose).await {
            return Err(Said::Limited);
        }
    }
    let told = match (table, records.claims().await) {
        (Ok(table), Ok(claims)) => Ok((table, claims)),
        (Err(unreadable), _) | (_, Err(unreadable)) => Err(unreadable),
    };
    let (table, claims) = told.map_err(|unreadable| {
        eprintln!("decline: an invitation was not answered, because {unreadable}");
        Said::Untold
    })?;
    let on = On {
        table: &table,
        refusals: &records.refusals().await.unwrap_or_default(),
        lapses: &records.lapses().await.unwrap_or_default(),
        claims: &claims,
        waiting: &records.waiting().await.unwrap_or_default(),
    };
    match standing(&hash, now(), &on) {
        Standing::Open(name) => Ok((name, table.least)),
        standing => Err(Said::Standing(standing)),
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
    match asked(&service, &token, None).await {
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
        Err(said) => said.into_response(),
    }
}

/// Choose the password typed for the account of the invitation `token` opens.
pub(super) async fn password(
    State(service): State<Arc<Service>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let (name, least) = match asked(&service, &token, Some(from)).await {
        Ok(open) => open,
        Err(said @ Said::Standing(Standing::Accepted)) => {
            match settled_since(&service, &token).await {
                Some(open) => open,
                None => return said.into_response(),
            }
        }
        Err(said) => return said.into_response(),
    };
    let asking = Bounds::household().asking;
    let read = tokio::time::timeout(asking, Form::<Typed>::from_request(request, &()));
    let Ok(read) = read.await else {
        return StatusCode::REQUEST_TIMEOUT.into_response();
    };
    let typed = read.map(|Form(typed)| typed).unwrap_or_default();
    let wrong = if typed.password == typed.again {
        match claimed(service, ChosenAt::Page, (token.clone(), typed.password)).await {
            Chosen::Claimed => return answer(StatusCode::OK, &Said::Chosen(name)),
            Chosen::ClaimedNotAlone => {
                return answer(StatusCode::OK, &Said::ChosenNotAlone(name));
            }
            Chosen::ClaimedOff => return answer(StatusCode::OK, &Said::ChosenOff(name)),
            Chosen::Unsure { .. } => return answer(StatusCode::OK, &Said::Unsure(name)),
            Chosen::Earlier => return answer(StatusCode::OK, &Said::Earlier(name)),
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
    if let Err(said) = asked(&service, &token, Some(from)).await {
        return said.into_response();
    }
    match super::declining::declined(service, token).await {
        Ok(standing) => answer(StatusCode::OK, &Said::Standing(standing)),
        Err(unreadable) => {
            eprintln!("decline: no invitation was declined, because {unreadable}");
            answer(StatusCode::OK, &Said::Untold)
        }
    }
}

/// The page for what is `said`.
fn answer(status: StatusCode, said: &Said<'_>) -> Response {
    let kind = [(header::CONTENT_TYPE, "text/html; charset=utf-8")];
    (status, kind, page(said)).into_response()
}

impl IntoResponse for Said<'_> {
    fn into_response(self) -> Response {
        let status = if matches!(self, Self::Limited) {
            StatusCode::TOO_MANY_REQUESTS
        } else {
            StatusCode::OK
        };
        answer(status, &self)
    }
}

/// The answer at an address nothing is served at: what whoever holds no open invitation is told,
/// without reading the address.
pub(super) async fn nothing() -> Response {
    let closed = Said::Standing(Standing::NoLongerOpen);
    answer(StatusCode::NOT_FOUND, &closed)
}

/// `response` with the headers that keep an address holding a secret from being stored, named
/// to another site, framed or used to load anything, whatever was answered there.
pub(super) async fn guarded(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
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
