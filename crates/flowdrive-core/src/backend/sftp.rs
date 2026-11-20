//! SFTP over russh: password or private key (RSA / ECDSA / Ed25519),
//! trust-on-first-use host key check by SHA256 fingerprint.

use super::{Entry, Progress, RemoteFs};
use crate::config::{DriveConfig, Secrets, SftpAuth};
use crate::error::{Error, ErrorKind, Result};
use crate::path;
use async_trait::async_trait;
use bytes::Bytes;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{OpenFlags, StatusCode};
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Mutex;

struct Session {
    _handle: russh::client::Handle<Client>,
    sftp: Arc<SftpSession>,
}

pub struct SftpFs {
    cfg: DriveConfig,
    secrets: Secrets,
    session: Mutex<Option<Session>>,
}

pub(crate) struct Client {
    expected: Option<String>,
    seen: Arc<StdMutex<Option<String>>>,
}

pub fn fingerprint(key: &PublicKeyOrCertificate) -> String {
    let pk = match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
        PublicKeyOrCertificate::Certificate(c) => c.public_key().clone().into(),
    };
    pk.fingerprint(HashAlg::Sha256).to_string()
}

impl russh::client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let fp = fingerprint(key);
        *self.seen.lock().unwrap() = Some(fp.clone());
        Ok(self.expected.as_deref() == Some(fp.as_str()))
    }
}

pub(crate) type SshHandle = russh::client::Handle<Client>;

/// Connect, check the host key against the approved fingerprint (TOFU) and
/// log in. Shared by the SFTP drive and the SSH console.
pub(crate) async fn ssh_login(cfg: &DriveConfig, secrets: &Secrets) -> Result<SshHandle> {
    let config = russh::client::Config {
        inactivity_timeout: Some(Duration::from_secs(600)),
        keepalive_interval: Some(Duration::from_secs(20)),
        keepalive_max: 3,
        ..Default::default()
    };
    let seen = Arc::new(StdMutex::new(None));
    let client = Client { expected: cfg.host_key_sha256.clone(), seen: seen.clone() };
    let addr = (cfg.host.trim().to_string(), cfg.effective_port());
    let conn = tokio::time::timeout(Duration::from_secs(15), russh::client::connect(Arc::new(config), addr, client)).await;
    let mut handle = match conn {
        Err(_) => return Err(Error::new(ErrorKind::Timeout, "connect timeout")),
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            if let Some(fp) = seen.lock().unwrap().clone() {
                if cfg.host_key_sha256.as_deref() != Some(fp.as_str()) {
                    let kind = if cfg.host_key_sha256.is_some() { ErrorKind::HostKeyMismatch } else { ErrorKind::HostKeyUnknown };
                    let mut err = Error::new(kind, "server host key needs approval");
                    err.fingerprint = Some(fp);
                    return Err(err);
                }
            }
            let mut err = map_ssh(e);
            if matches!(err.kind, ErrorKind::Other | ErrorKind::Network) && err.message.contains("failed to lookup") {
                err.kind = ErrorKind::HostUnreachable;
            }
            return Err(err);
        }
    };
    let user = cfg.username.clone();
    let ok = match cfg.sftp_auth {
        SftpAuth::Password => handle.authenticate_password(user, secrets.password.clone()).await.map_err(map_ssh)?.success(),
        SftpAuth::Key => {
            let text = std::fs::read_to_string(cfg.key_path.trim()).map_err(|e| Error::config(format!("key file: {e}")))?;
            let pass = (!secrets.passphrase.is_empty()).then_some(secrets.passphrase.as_str());
            let key = russh::keys::decode_secret_key(&text, pass).map_err(|e| Error::new(ErrorKind::Auth, format!("key file: {e}")))?;
            let hash = handle.best_supported_rsa_hash().await.map_err(map_ssh)?.flatten();
            handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(map_ssh)?
                .success()
        }
    };
    if !ok {
        return Err(Error::new(ErrorKind::Auth, "authentication failed"));
    }
    Ok(handle)
}

pub(crate) fn map_ssh(e: russh::Error) -> Error {
    match e {
        russh::Error::IO(io) => Error::classify_io(&io),
        russh::Error::ConnectionTimeout | russh::Error::KeepaliveTimeout | russh::Error::InactivityTimeout => {
            Error::new(ErrorKind::Timeout, e.to_string())
        }
        russh::Error::Disconnect | russh::Error::SendError | russh::Error::HUP => Error::network(e),
        other => Error::other(other),
    }
}

fn map_sftp(e: russh_sftp::client::error::Error, p: &str) -> Error {
    use russh_sftp::client::error::Error as E;
    match e {
        E::Status(s) => match s.status_code {
            StatusCode::NoSuchFile => Error::not_found(p),
            StatusCode::PermissionDenied => Error::new(ErrorKind::PermissionDenied, format!("{p}: {}", s.error_message)),
            StatusCode::ConnectionLost | StatusCode::NoConnection => Error::network(s.error_message),
            StatusCode::Failure => Error::other(format!("{p}: {}", s.error_message)),
            _ => Error::other(format!("{p}: {:?} {}", s.status_code, s.error_message)),
        },
        E::Timeout => Error::new(ErrorKind::Timeout, "sftp timeout"),
        E::IO(m) => Error::network(m),
        other => Error::network(other),
    }
}

/// I/O on an open remote file. russh-sftp reports a dropped connection as a
/// generic error ("sender dropped"); treat anything unclassified as a network
/// failure so uploads wait and retry instead of failing for good.
fn remote_io(e: std::io::Error) -> Error {
    let err = Error::classify_io(&e);
    if err.kind == ErrorKind::Other {
        Error::network(e)
    } else {
        err
    }
}

fn entry(name: String, m: &russh_sftp::protocol::FileAttributes) -> Entry {
    Entry {
        name,
        is_dir: m.is_dir(),
        size: if m.is_dir() { 0 } else { m.size.unwrap_or(0) },
        modified: m.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(t as u64)).unwrap_or(SystemTime::UNIX_EPOCH),
    }
}

impl SftpFs {
    pub fn new(cfg: DriveConfig, secrets: Secrets) -> Self {
        Self { cfg, secrets, session: Mutex::new(None) }
    }

    fn full(&self, p: &str) -> String {
        let root = if self.cfg.remote_root.trim().is_empty() { "." } else { self.cfg.remote_root.trim() };
        if root == "." {
            // Relative to the login directory.
            let rel = path::normalize(p);
            if rel == "/" { ".".into() } else { format!(".{rel}") }
        } else {
            path::under_root(root, p)
        }
    }

    async fn open_session(&self) -> Result<Session> {
        let handle = ssh_login(&self.cfg, &self.secrets).await?;
        let ch = handle.channel_open_session().await.map_err(map_ssh)?;
        ch.request_subsystem(true, "sftp").await.map_err(map_ssh)?;
        let sftp = SftpSession::new(ch.into_stream()).await.map_err(|e| map_sftp(e, "/"))?;
        sftp.set_timeout(30);
        Ok(Session { _handle: handle, sftp: Arc::new(sftp) })
    }

    async fn sftp(&self) -> Result<Arc<SftpSession>> {
        let mut g = self.session.lock().await;
        if let Some(s) = g.as_ref() {
            if !s._handle.is_closed() {
                return Ok(s.sftp.clone());
            }
        }
        let s = self.open_session().await?;
        let sftp = s.sftp.clone();
        *g = Some(s);
        Ok(sftp)
    }
}

#[async_trait]
impl RemoteFs for SftpFs {
    async fn connect(&self) -> Result<()> {
        let s = self.sftp().await?;
        let p = self.full("/");
        let m = s.metadata(p.clone()).await.map_err(|e| map_sftp(e, &p))?;
        if !m.is_dir() {
            return Err(Error::config("remote folder is not a directory"));
        }
        Ok(())
    }

    async fn reset(&self) {
        *self.session.lock().await = None;
    }

    async fn stat(&self, p: &str) -> Result<Entry> {
        let s = self.sftp().await?;
        let fp = self.full(p);
        let m = s.metadata(fp.clone()).await.map_err(|e| map_sftp(e, &fp))?;
        Ok(entry(path::file_name(p), &m))
    }

    async fn list(&self, p: &str) -> Result<Vec<Entry>> {
        let s = self.sftp().await?;
        let fp = self.full(p);
        let rd = s.read_dir(fp.clone()).await.map_err(|e| map_sftp(e, &fp))?;
        let mut out = Vec::new();
        for d in rd {
            let name = d.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let mut m = d.metadata();
            if m.is_symlink() {
                // Follow links so they behave like the target.
                if let Ok(t) = s.metadata(format!("{}/{}", fp.trim_end_matches('/'), name)).await {
                    m = t;
                }
            }
            out.push(entry(name, &m));
        }
        Ok(out)
    }

    async fn read_range(&self, p: &str, offset: u64, len: u64) -> Result<Bytes> {
        let s = self.sftp().await?;
        let fp = self.full(p);
        let mut f = s.open_with_flags(fp.clone(), OpenFlags::READ).await.map_err(|e| map_sftp(e, &fp))?;
        f.seek(std::io::SeekFrom::Start(offset)).await.map_err(remote_io)?;
        let mut buf = vec![0u8; len as usize];
        let mut got = 0;
        while got < buf.len() {
            let n = f.read(&mut buf[got..]).await.map_err(remote_io)?;
            if n == 0 {
                break;
            }
            got += n;
        }
        buf.truncate(got);
        let _ = f.shutdown().await;
        Ok(Bytes::from(buf))
    }

    async fn upload(&self, p: &str, local: &Path, size: u64, progress: Progress<'_>) -> Result<()> {
        let s = self.sftp().await?;
        let fp = self.full(p);
        let mut f = s
            .open_with_flags(fp.clone(), OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE)
            .await
            .map_err(|e| map_sftp(e, &fp))?;
        let mut src = tokio::fs::File::open(local).await?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut sent = 0u64;
        loop {
            let n = src.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n]).await.map_err(remote_io)?;
            sent += n as u64;
            progress(sent.min(size));
        }
        f.flush().await.map_err(remote_io)?;
        f.shutdown().await.map_err(remote_io)?;
        Ok(())
    }

    async fn mkdir(&self, p: &str) -> Result<()> {
        let s = self.sftp().await?;
        let fp = self.full(p);
        s.create_dir(fp.clone()).await.map_err(|e| map_sftp(e, &fp))
    }

    async fn remove_file(&self, p: &str) -> Result<()> {
        let s = self.sftp().await?;
        let fp = self.full(p);
        s.remove_file(fp.clone()).await.map_err(|e| map_sftp(e, &fp))
    }

    async fn remove_dir(&self, p: &str) -> Result<()> {
        let s = self.sftp().await?;
        let fp = self.full(p);
        s.remove_dir(fp.clone()).await.map_err(|e| {
            let err = map_sftp(e, &fp);
            if err.kind == ErrorKind::Other { Error::new(ErrorKind::NotEmpty, err.message) } else { err }
        })
    }

    async fn rename(&self, from: &str, to: &str) -> Result<()> {
        let s = self.sftp().await?;
        let (a, b) = (self.full(from), self.full(to));
        match s.rename(a.clone(), b.clone()).await {
            Ok(()) => Ok(()),
            Err(e) => {
                // SFTP v3 rename fails if the target exists: replace it.
                if s.metadata(b.clone()).await.map(|m| !m.is_dir()).unwrap_or(false) {
                    s.remove_file(b.clone()).await.map_err(|e| map_sftp(e, &b))?;
                    s.rename(a.clone(), b).await.map_err(|e| map_sftp(e, &a))
                } else {
                    Err(map_sftp(e, &a))
                }
            }
        }
    }

    async fn quota(&self) -> Option<(u64, Option<u64>)> {
        let s = self.sftp().await.ok()?;
        let v = s.fs_info(self.full("/")).await.ok()??;
        let total = v.blocks * v.fragment_size;
        let free = v.blocks_avail * v.fragment_size;
        Some((total.saturating_sub(free), Some(free)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (Windows 8.4 test): a server that dies mid-upload made
    /// russh-sftp return io "sender dropped" (kind Other); the upload was
    /// marked failed instead of waiting for the server to come back.
    #[test]
    fn dropped_connection_during_file_io_is_retryable() {
        let e = remote_io(std::io::Error::other("sender dropped"));
        assert_eq!(e.kind, ErrorKind::Network);
        assert!(e.retryable());
        // Real classifications are kept.
        assert_eq!(remote_io(std::io::Error::from(std::io::ErrorKind::PermissionDenied)).kind, ErrorKind::PermissionDenied);
    }
}
