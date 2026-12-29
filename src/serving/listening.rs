//! How many callers the page answers at once, and how long each may take.
//!
//! The page is open to the whole house and its container is small, so a caller that sends
//! nothing, or slowly, or a great deal, is cut off before it keeps anybody else waiting. What
//! was begun for one goes on: it runs in a task of its own.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

/// What a caller is held to.
#[derive(Debug, Clone, Copy)]
pub(super) struct Bounds {
    /// How many are answered at once; the next one waits.
    pub(super) callers: usize,
    /// How long one may take to say what it asks.
    pub(super) asking: Duration,
    /// How long one is answered in all.
    pub(super) answered: Duration,
    /// How long callers still being answered are waited for once the service stops.
    pub(super) leaving: Duration,
}

impl Bounds {
    /// What the household is held to: a claim asks the media server a dozen things, each of
    /// which it has ten seconds for.
    pub(super) const fn household() -> Self {
        Self {
            callers: 64,
            asking: Duration::from_secs(10),
            answered: Duration::from_mins(3),
            leaving: Duration::from_secs(5),
        }
    }
}

/// How much of what one caller sends is held at once, in bytes.
const HELD_AT_MOST: usize = 16 * 1024;

/// Answer callers on `listener` with `app`, each held to `bounds`, until `stopped` resolves.
pub(super) async fn answering(
    listener: TcpListener,
    app: Router,
    bounds: Bounds,
    stopped: impl Future<Output = ()>,
) {
    let slots = Arc::new(Semaphore::new(bounds.callers));
    let graceful = GracefulShutdown::new();
    let mut stopped = std::pin::pin!(stopped);
    loop {
        let next = async {
            let slot = slots.clone().acquire_owned().await;
            (slot, listener.accept().await)
        };
        let next = tokio::select! {
            () = &mut stopped => break,
            next = next => next,
        };
        let (Ok(slot), Ok((stream, from))) = next else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let from: ConnectInfo<SocketAddr> = ConnectInfo(from);
        let answers = TowerToHyperService::new(app.clone().layer(Extension(from)));
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(bounds.asking)
            .max_buf_size(HELD_AT_MOST)
            .serve_connection(TokioIo::new(stream), answers);
        let connection = graceful.watch(connection);
        tokio::spawn(async move {
            let _ = tokio::time::timeout(bounds.answered, connection).await;
            drop(slot);
        });
    }
    let _ = tokio::time::timeout(bounds.leaving, graceful.shutdown()).await;
}
