//! How many callers the page answers at once, and how long each may take.
//!
//! The page is open to the whole house and its container is small, so a caller that sends
//! nothing, or slowly, or a great deal, is cut off before it keeps anybody else waiting. What
//! was begun for one goes on: it runs in a task of its own.

use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::serve::Listener;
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
    /// How many of those come from one address; one more is turned away at once.
    pub(super) from_one: usize,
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
            from_one: 32,
            asking: Duration::from_secs(10),
            answered: Duration::from_mins(3),
            leaving: Duration::from_secs(5),
        }
    }
}

/// How much of what one caller sends is held at once, in bytes.
const HELD_AT_MOST: usize = 16 * 1024;

/// How many callers of each address are being answered.
type Served = Mutex<HashMap<IpAddr, usize>>;

/// One caller among those of its address, for as long as it is answered.
struct Place(Arc<Served>, IpAddr);

impl Place {
    /// A place among those `served` for a caller from `from`, where fewer than `most` of it are.
    fn of(served: &Arc<Served>, from: IpAddr, most: usize) -> Option<Self> {
        let mut held = served.lock().unwrap_or_else(PoisonError::into_inner);
        let count = held.entry(from).or_default();
        if *count >= most {
            return None;
        }
        *count += 1;
        Some(Self(served.clone(), from))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let left = held.remove(&self.1).unwrap_or_default().saturating_sub(1);
        if left > 0 {
            held.insert(self.1, left);
        }
    }
}

/// Answer callers on `listener` with `app`, each held to `bounds`, until `stopped` resolves.
pub(super) async fn answering(
    mut listener: TcpListener,
    app: Router,
    bounds: Bounds,
    stopped: impl Future<Output = ()>,
) {
    let slots = Arc::new(Semaphore::new(bounds.callers));
    let graceful = GracefulShutdown::new();
    let served = Arc::new(Served::default());
    let mut stopped = std::pin::pin!(stopped);
    loop {
        let next = async {
            let slot = slots.clone().acquire_owned().await;
            (slot, Listener::accept(&mut listener).await)
        };
        let (slot, (stream, from)) = tokio::select! {
            () = &mut stopped => break,
            next = next => next,
        };
        let Some(place) = Place::of(&served, from.ip(), bounds.from_one) else {
            continue;
        };
        let from: ConnectInfo<SocketAddr> = ConnectInfo(from);
        let answers = TowerToHyperService::new(app.clone().layer(Extension(from)));
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(bounds.asking)
            .keep_alive(false)
            .max_buf_size(HELD_AT_MOST)
            .serve_connection(TokioIo::new(stream), answers);
        let connection = graceful.watch(connection);
        tokio::spawn(async move {
            let _ = tokio::time::timeout(bounds.answered, connection).await;
            drop((place, slot));
        });
    }
    let _ = tokio::time::timeout(bounds.leaving, graceful.shutdown()).await;
}
