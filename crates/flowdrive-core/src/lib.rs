//! FlowDrive core — everything that does not depend on the operating system.
//!
//! * [`backend`]: SFTP, WebDAV, FTP/FTPS, S3 behind [`backend::RemoteFs`]
//! * [`vfs`]: caching, background uploads, reconnect ([`vfs::DriveFs`])
//! * [`dav`]: loopback WebDAV server exposing a `DriveFs`
//! * [`config`]: drive definitions / settings (no secrets on disk)
//! * [`shell`]: SSH console for SFTP drives
//! * [`flowhub`]: one-time install notice and update check (flowhub.im)

pub mod backend;
pub mod config;
pub mod dav;
pub mod error;
pub mod flowhub;
pub mod path;
pub mod s3preset;
pub mod shell;
pub mod vfs;

use config::{DriveConfig, Secrets};
use error::{Error, ErrorKind};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub ok: bool,
    pub kind: Option<ErrorKind>,
    pub message: String,
    /// SFTP host key awaiting approval.
    pub fingerprint: Option<String>,
    /// Entries in the remote folder (proves listing works).
    pub entries: Option<usize>,
    pub elapsed_ms: u64,
}

impl TestResult {
    pub fn from_error(e: &Error, elapsed: Duration) -> Self {
        Self {
            ok: false,
            kind: Some(e.kind),
            message: e.message.clone(),
            fingerprint: e.fingerprint.clone(),
            entries: None,
            elapsed_ms: elapsed.as_millis() as u64,
        }
    }
}

/// Connect, open the remote folder and list it — what "Test connection" does.
pub async fn test_connection(cfg: &DriveConfig, secrets: &Secrets) -> TestResult {
    let t = std::time::Instant::now();
    let run = async {
        let b = backend::create(cfg, secrets)?;
        b.connect().await?;
        let n = b.list("/").await?.len();
        Ok::<usize, Error>(n)
    };
    match tokio::time::timeout(Duration::from_secs(30), run).await {
        Ok(Ok(n)) => TestResult { ok: true, kind: None, message: "ok".into(), fingerprint: None, entries: Some(n), elapsed_ms: t.elapsed().as_millis() as u64 },
        Ok(Err(e)) => TestResult::from_error(&e, t.elapsed()),
        Err(_) => TestResult::from_error(&Error::new(ErrorKind::Timeout, "timed out"), t.elapsed()),
    }
}

/// A connected drive: VFS + loopback server. The platform layer mounts `server.url()`.
pub struct ActiveDrive {
    pub fs: Arc<vfs::DriveFs>,
    pub server: dav::DavServer,
}

pub async fn start_drive(
    cfg: &DriveConfig,
    secrets: &Secrets,
    cache_mb: u32,
    volume_name: &str,
    sink: Arc<dyn vfs::EventSink>,
) -> error::Result<ActiveDrive> {
    let b = backend::create(cfg, secrets)?;
    tokio::time::timeout(Duration::from_secs(30), b.connect())
        .await
        .map_err(|_| Error::new(ErrorKind::Timeout, "connect timeout"))??;
    let fs = vfs::DriveFs::new(cfg.id.clone(), b, vfs::VfsOptions { read_only: cfg.read_only, cache_mb }, sink)?;
    let server = dav::serve(fs.clone(), volume_name).await?;
    Ok(ActiveDrive { fs, server })
}
