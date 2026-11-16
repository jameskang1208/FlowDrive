//! Remote storage protocols behind one trait. Paths given to a backend are
//! normalized drive paths (`/a/b`); the backend applies `remote_root`.

pub mod ftp;
pub mod http;
pub mod s3;
pub mod sftp;
pub mod tls;
pub mod webdav;

use crate::config::{DriveConfig, DriveKind, Secrets};
use crate::error::Result;
use async_trait::async_trait;
use bytes::Bytes;
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    #[serde(with = "systime")]
    pub modified: SystemTime,
}

impl Entry {
    pub fn dir(name: impl Into<String>) -> Self {
        Self { name: name.into(), is_dir: true, size: 0, modified: SystemTime::UNIX_EPOCH }
    }
}

mod systime {
    use serde::Serializer;
    use std::time::SystemTime;
    pub fn serialize<S: Serializer>(t: &SystemTime, s: S) -> Result<S::Ok, S::Error> {
        let secs = t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        s.serialize_u64(secs)
    }
}

/// Called with the number of bytes sent so far.
pub type Progress<'a> = &'a (dyn Fn(u64) + Send + Sync);

#[async_trait]
pub trait RemoteFs: Send + Sync {
    /// Open (or verify) the session. Used by "test connection".
    async fn connect(&self) -> Result<()>;
    /// Drop the current session so the next call reconnects.
    async fn reset(&self);
    async fn stat(&self, path: &str) -> Result<Entry>;
    async fn list(&self, path: &str) -> Result<Vec<Entry>>;
    /// Read up to `len` bytes at `offset` (shorter at EOF).
    async fn read_range(&self, path: &str, offset: u64, len: u64) -> Result<Bytes>;
    /// Replace `path` with the contents of `local`.
    async fn upload(&self, path: &str, local: &Path, size: u64, progress: Progress<'_>) -> Result<()>;
    async fn mkdir(&self, path: &str) -> Result<()>;
    async fn remove_file(&self, path: &str) -> Result<()>;
    async fn remove_dir(&self, path: &str) -> Result<()>;
    /// Rename / move within the same drive, done on the server.
    async fn rename(&self, from: &str, to: &str) -> Result<()>;
    /// Free / total bytes if the protocol knows them.
    async fn quota(&self) -> Option<(u64, Option<u64>)> {
        None
    }
}

pub fn create(cfg: &DriveConfig, secrets: &Secrets) -> Result<Arc<dyn RemoteFs>> {
    cfg.validate()
        .map_err(|(f, m)| crate::error::Error::config(format!("{f}: {m}")))?;
    Ok(match cfg.kind {
        DriveKind::Sftp => Arc::new(sftp::SftpFs::new(cfg.clone(), secrets.clone())),
        DriveKind::Webdav => Arc::new(webdav::WebDavFs::new(cfg.clone(), secrets.clone())?),
        DriveKind::Ftp => Arc::new(ftp::FtpFs::new(cfg.clone(), secrets.clone())),
        DriveKind::S3 => Arc::new(s3::S3Fs::new(cfg.clone(), secrets.clone())?),
    })
}
