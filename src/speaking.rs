//! The contract the service speaks to the core, on a port of its own.
//!
//! It answers `invite.decline` under the plugin's key, on a port published on loopback
//! alone, apart from the page the household reaches.

use std::net::SocketAddr;
use std::sync::Arc;

use lemonfiber_adapter_kit::Kit;
use lemonfiber_contract::capabilities::invite::decline;
use lemonfiber_decline::statement;

use crate::holding::Holding;
use crate::serving::Service;

/// `invite.decline`, served by `service` under `key`.
pub(crate) fn kit(key: String, service: Arc<Service>) -> Kit {
    Kit::new(key, statement()).serving(decline::served(Arc::new(Holding(service))))
}

/// Answer the core on `at` under the plugin's key in its configuration, for as long as the service
/// runs: it ends only where `at` cannot be served, with why.
///
/// Where the core has written no key, nothing answers there: a contract asked with no key
/// to check it against would answer anybody.
pub(crate) async fn serve(at: SocketAddr, service: Arc<Service>) -> std::io::Result<()> {
    let Some(key) = lemonfiber_adapter_kit::key_in(&service.settings.config)
        .ok()
        .filter(|key| !key.is_empty())
    else {
        eprintln!("decline: the core has written no key, so invite.decline is not answered");
        return std::future::pending().await;
    };
    let listener = tokio::net::TcpListener::bind(at).await?;
    lemonfiber_adapter_kit::serving(kit(key, service), listener, std::future::pending()).await
}

#[cfg(test)]
mod tests;
