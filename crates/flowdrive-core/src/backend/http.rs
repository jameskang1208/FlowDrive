//! Shared HTTP client for WebDAV and S3 (proxy + TLS options).

use crate::config::{DriveConfig, ProxyMode};
use crate::error::{Error, Result};
use std::time::Duration;

pub fn client(cfg: &DriveConfig) -> Result<reqwest::Client> {
    crate::backend::tls::install_provider();
    let mut b = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .pool_idle_timeout(Duration::from_secs(60))
        .tcp_keepalive(Duration::from_secs(30))
        .user_agent(concat!("FlowDrive/", env!("CARGO_PKG_VERSION")))
        // Drives keep the bundled root list only (as before). The system trust store is used for
        // the FlowHub calls alone, see `flowhub::Hub::client`.
        .tls_built_in_native_certs(false);
    b = match &cfg.proxy {
        ProxyMode::None => b.no_proxy(),
        ProxyMode::System => b, // env vars + OS proxy settings (reqwest)
        ProxyMode::Http(u) => b.proxy(reqwest::Proxy::all(u).map_err(|e| Error::config(format!("proxy: {e}")))?),
    };
    if cfg.insecure_tls {
        b = b.danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true);
    }
    b.build().map_err(|e| Error::other(e))
}
