//! The decline service: the one process that answers an invitation's personal link.
//!
//! It runs in the stack beside the household front door, restarted by the stack's
//! policy, and is the only thing that serves that page. There an invited person chooses their
//! own password, or declines: on a refusal it disables the account made for them and records
//! that for the core. Every ten seconds it looks whether a one-time code was used, which it then
//! ends, takes back every invitation whose window has closed, and lets an account in again a
//! quarter of an hour after the media server locked it for wrong passwords. It speaks
//! `invite.decline` to the core on a port of its own.

mod claiming;
mod closing;
mod declining;
mod formats;
mod holding;
mod lapsing;
mod limit;
mod locking;
mod media;
mod page;
mod policy;
mod serving;
mod settings;
mod speaking;
mod waiting;

use std::net::SocketAddr;
use std::process::ExitCode;

use tokio::signal::unix::{signal, SignalKind};

/// Where the service answers the household inside its container. The stack publishes it
/// at the household binding tier; the port inside never changes.
const LISTEN: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 8080);

/// Where the service speaks `invite.decline` inside its container, which the stack
/// publishes on loopback alone.
const CONTRACT: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 8081);

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => {
            let settings = match settings::Settings::from(&|name| std::env::var(name).ok()) {
                Ok(settings) => settings,
                Err(why) => {
                    eprintln!("decline: {why}");
                    return ExitCode::from(2);
                }
            };
            let service = serving::Service::new(settings, limit::Limit::standard());
            let stopped = async {
                match signal(SignalKind::terminate()) {
                    Ok(mut told) => tokio::select! {
                        _ = told.recv() => {}
                        _ = tokio::signal::ctrl_c() => {}
                    },
                    Err(_) => {
                        let _ = tokio::signal::ctrl_c().await;
                    }
                }
            };
            let code = tokio::select! {
                code = serving::serve(LISTEN, service.clone(), stopped) => code,
                () = serving::locking(service.clone()) => ExitCode::FAILURE,
                stopped = speaking::serve(CONTRACT, service.clone()) => {
                    eprintln!("decline: invite.decline is not answered on {CONTRACT}: {stopped:?}");
                    ExitCode::FAILURE
                }
            };
            service.settled().await;
            code
        }
        Some("health") => serving::healthy(LISTEN.port()).await,
        Some(other) => {
            eprintln!(
                "decline: no command called {other}; run it bare to serve, or `health` to ask whether it is serving"
            );
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests;
