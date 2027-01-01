//! Callers that keep others waiting are cut off, and those that do not are answered.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::get;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::super::listening::{Bounds, answering};

const ASKED: &[u8] = b"GET / HTTP/1.1\r\nHost: house\r\nConnection: close\r\n\r\n";

fn app() -> Router {
    Router::new()
        .route(
            "/",
            get(|ConnectInfo(from): ConnectInfo<SocketAddr>| async move { from.ip().to_string() }),
        )
        .route(
            "/slow",
            get(|| async { tokio::time::sleep(Duration::from_mins(1)).await }),
        )
}

/// The app served within `bounds`, where, and what stops it.
async fn served(bounds: Bounds) -> Option<(SocketAddr, oneshot::Sender<()>, JoinHandle<()>)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.ok()?;
    let at = listener.local_addr().ok()?;
    let (stop, told) = oneshot::channel::<()>();
    let running = tokio::spawn(answering(listener, app(), bounds, async {
        let _ = told.await;
    }));
    Some((at, stop, running))
}

fn tight() -> Bounds {
    Bounds {
        callers: 1,
        from_one: 1,
        asking: Duration::from_millis(200),
        answered: Duration::from_millis(600),
        leaving: Duration::from_millis(100),
    }
}

/// What comes back for `sent` until the connection ends.
async fn heard(at: SocketAddr, sent: &[u8]) -> String {
    let mut answer = Vec::new();
    if let Ok(mut stream) = TcpStream::connect(at).await {
        let _ = stream.write_all(sent).await;
        let _ = stream.read_to_end(&mut answer).await;
    }
    String::from_utf8_lossy(&answer).into_owned()
}

#[tokio::test]
async fn a_caller_is_answered_under_the_address_it_came_from() {
    let Some((at, _stop, _)) = served(Bounds::household()).await else {
        return;
    };

    let answer = heard(at, ASKED).await;

    assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("127.0.0.1"));
}

/// With one place to be answered at, somebody who never says what they ask gives it back.
#[tokio::test]
async fn a_caller_that_says_nothing_or_waits_too_long_gives_its_place_to_the_next() {
    let Some((at, _stop, _)) = served(tight()).await else {
        return;
    };
    let silent = TcpStream::connect(at).await;
    assert!(silent.is_ok());
    assert!(heard(at, ASKED).await.starts_with("HTTP/1.1 200"));

    let slow = b"GET /slow HTTP/1.1\r\nHost: house\r\n\r\n";
    let (cut, next) = tokio::join!(heard(at, slow), heard(at, ASKED));

    assert_eq!(cut, "");
    assert!(next.starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn a_stop_waits_for_nobody_longer_than_it_may() {
    let bounds = Bounds {
        answered: Duration::from_mins(1),
        ..tight()
    };
    let Some((at, stop, running)) = served(bounds).await else {
        return;
    };
    let asking =
        tokio::spawn(async move { heard(at, b"GET /slow HTTP/1.1\r\nHost: a\r\n\r\n").await });
    tokio::time::sleep(Duration::from_millis(100)).await;

    let _ = stop.send(());
    let ended = tokio::time::timeout(Duration::from_secs(5), running).await;

    assert!(ended.is_ok_and(|ended| ended.is_ok()));
    asking.abort();
}

/// One device that keeps many places leaves the others theirs, and gets its own back.
#[tokio::test]
async fn one_address_keeps_no_more_places_than_it_may() {
    let bounds = Bounds {
        callers: 3,
        from_one: 2,
        ..tight()
    };
    let Some((at, _stop, _)) = served(bounds).await else {
        return;
    };
    let first = TcpStream::connect(at).await;
    let second = TcpStream::connect(at).await;
    assert!(first.is_ok() && second.is_ok());
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(heard(at, ASKED).await, "");
    drop((first, second));
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert!(heard(at, ASKED).await.starts_with("HTTP/1.1 200"));
}
