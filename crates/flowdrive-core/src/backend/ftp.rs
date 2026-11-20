//! FTP / FTPS (explicit `AUTH TLS` or implicit TLS) with a small connection
//! pool so browsing is not blocked by an upload. Optional CP949 file names.

use super::{Entry, Progress, RemoteFs};
use crate::config::{DriveConfig, FtpEncoding, FtpTls, Secrets};
use crate::error::{Error, ErrorKind, Result};
use crate::path;
use async_trait::async_trait;
use bytes::Bytes;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use suppaftp::list::File as ListFile;
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use suppaftp::FtpError;
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio::sync::{Mutex, Semaphore};

const POOL: usize = 3;

struct Conn {
    s: AsyncRustlsFtpStream,
    /// Server announced MLSD in FEAT.
    mlsd: bool,
    /// Control channel state unknown (e.g. after an aborted download): don't reuse.
    broken: bool,
}

pub struct FtpFs {
    cfg: DriveConfig,
    secrets: Secrets,
    idle: Mutex<Vec<Conn>>,
    permits: Arc<Semaphore>,
    generation: AtomicU64,
}

#[derive(Debug)]
struct Cp949;

impl suppaftp::Encoding for Cp949 {
    fn decode(&self, bytes: &[u8]) -> String {
        encoding_rs::EUC_KR.decode(bytes).0.into_owned()
    }
    fn encode(&self, text: &str) -> std::io::Result<Vec<u8>> {
        let (b, _, bad) = encoding_rs::EUC_KR.encode(text);
        if bad {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not representable in CP949"));
        }
        Ok(b.into_owned())
    }
}

/// RETR replies meaning "file exists but can't be opened right now":
/// 450 busy, 451 local error, 551 (rclone/goftp: open failed, e.g. just renamed).
fn retr_busy(code: u32) -> bool {
    matches!(code, 450 | 451 | 551)
}

fn map_ftp(e: FtpError, p: &str) -> Error {
    match e {
        FtpError::ConnectionError(io) => Error::classify_io(&io),
        FtpError::SecureError(m) => Error::new(ErrorKind::Tls, m),
        FtpError::UnexpectedResponse(r) => {
            let code = r.status.code();
            let body = String::from_utf8_lossy(&r.body).trim().to_string();
            let kind = match code {
                530 => ErrorKind::Auth,
                550 => {
                    let low = body.to_lowercase();
                    if low.contains("exist") && !low.contains("not") {
                        ErrorKind::Exists
                    } else if low.contains("permission") || low.contains("denied") {
                        ErrorKind::PermissionDenied
                    } else if low.contains("not empty") {
                        ErrorKind::NotEmpty
                    } else {
                        ErrorKind::NotFound
                    }
                }
                553 => ErrorKind::PermissionDenied,
                421 | 425 | 426 => ErrorKind::Network,
                _ => ErrorKind::Other,
            };
            Error::new(kind, format!("{p}: {code} {body}"))
        }
        other => Error::network(format!("{p}: {other}")),
    }
}

fn to_entry(f: &ListFile) -> Entry {
    Entry {
        name: f.name().to_string(),
        is_dir: f.is_directory(),
        size: if f.is_directory() { 0 } else { f.size() as u64 },
        modified: f.modified(),
    }
}

pub fn parse_list_line(line: &str) -> Option<ListFile> {
    use suppaftp::list::ListParser;
    // MLSD: "fact=value;fact=value; name"
    let facts = line.split(' ').next().unwrap_or("");
    if facts.contains('=') && facts.ends_with(';') {
        if let Ok(f) = ListParser::parse_mlsd(line) {
            return Some(f);
        }
    }
    ListParser::parse_posix(line).ok().or_else(|| ListParser::parse_dos(line).ok())
}

struct Counting<R> {
    inner: R,
    n: Arc<AtomicU64>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Counting<R> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        let add = (buf.filled().len() - before) as u64;
        self.n.fetch_add(add, Ordering::Relaxed);
        r
    }
}

impl FtpFs {
    pub fn new(cfg: DriveConfig, secrets: Secrets) -> Self {
        Self { cfg, secrets, idle: Mutex::new(Vec::new()), permits: Arc::new(Semaphore::new(POOL)), generation: AtomicU64::new(0) }
    }

    fn full(&self, p: &str) -> String {
        path::under_root(&self.cfg.remote_root, p)
    }

    async fn open(&self) -> Result<Conn> {
        let host = self.cfg.host.trim().to_string();
        let addr = format!("{}:{}", host, self.cfg.effective_port());
        let connector = || AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(super::tls::client_config(self.cfg.insecure_tls)));
        let fut = async {
            let mut c: AsyncRustlsFtpStream = match self.cfg.ftp_tls {
                FtpTls::Implicit => AsyncRustlsFtpStream::connect_secure_implicit(addr.as_str(), connector(), &host).await.map_err(|e| map_ftp(e, "connect"))?,
                _ => AsyncRustlsFtpStream::connect(addr.as_str()).await.map_err(|e| map_ftp(e, "connect"))?,
            };
            if self.cfg.ftp_tls == FtpTls::Explicit {
                c = c.into_secure(connector(), &host).await.map_err(|e| map_ftp(e, "AUTH TLS"))?;
            }
            if self.cfg.ftp_encoding == FtpEncoding::Cp949 {
                c.set_encoding(Cp949).await;
            }
            let user = if self.cfg.username.trim().is_empty() { "anonymous".to_string() } else { self.cfg.username.clone() };
            let pass = if self.cfg.username.trim().is_empty() && self.secrets.password.is_empty() { "flowdrive@".to_string() } else { self.secrets.password.clone() };
            c.login(user.as_str(), pass.as_str()).await.map_err(|e| map_ftp(e, "login"))?;
            c.transfer_type(FileType::Binary).await.map_err(|e| map_ftp(e, "TYPE I"))?;
            if self.cfg.ftp_encoding == FtpEncoding::Utf8 {
                let _ = c.custom_command("OPTS UTF8 ON", &[suppaftp::Status::CommandOk, suppaftp::Status::Ready, suppaftp::Status::CommandNotImplemented, suppaftp::Status::BadSequence, suppaftp::Status::NotImplemented, suppaftp::Status::BadArguments]).await;
            }
            let mlsd = c.feat().await.map(|f| f.contains_key("MLSD")).unwrap_or(false);
            Ok::<Conn, Error>(Conn { s: c, mlsd, broken: false })
        };
        tokio::time::timeout(Duration::from_secs(20), fut)
            .await
            .map_err(|_| Error::new(ErrorKind::Timeout, "connect timeout"))?
    }

    /// Run `f` on a pooled connection; broken connections are dropped.
    async fn with<T, F>(&self, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(&'c mut Conn) -> Pin<Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>>,
    {
        let _permit = self.permits.clone().acquire_owned().await.map_err(Error::other)?;
        let gen = self.generation.load(Ordering::SeqCst);
        let pooled = self.idle.lock().await.pop();
        let mut c = match pooled {
            Some(c) => c,
            None => self.open().await?,
        };
        let r = f(&mut c).await;
        let healthy = match &r {
            Ok(_) => true,
            Err(e) => !e.retryable() && e.kind != ErrorKind::Other,
        };
        if healthy && !c.broken && gen == self.generation.load(Ordering::SeqCst) {
            self.idle.lock().await.push(c);
        }
        r
    }

    async fn list_dir(&self, dir: String) -> Result<Vec<Entry>> {
        self.with(move |c| {
            Box::pin(async move {
                c.s.cwd(&dir).await.map_err(|e| map_ftp(e, &dir))?;
                let lines = if c.mlsd {
                    c.s.mlsd(None).await.map_err(|e| map_ftp(e, &dir))?
                } else {
                    c.s.list(None).await.map_err(|e| map_ftp(e, &dir))?
                };
                Ok(lines
                    .iter()
                    .filter_map(|l| parse_list_line(l))
                    .map(|f| to_entry(&f))
                    .filter(|e| e.name != "." && e.name != "..")
                    .collect())
            })
        })
        .await
    }
}

#[async_trait]
impl RemoteFs for FtpFs {
    async fn connect(&self) -> Result<()> {
        let root = self.full("/");
        self.with(move |c| Box::pin(async move { c.s.cwd(&root).await.map_err(|e| map_ftp(e, &root)) })).await
    }

    async fn reset(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.idle.lock().await.clear();
    }

    async fn stat(&self, p: &str) -> Result<Entry> {
        let np = path::normalize(p);
        if np == "/" {
            self.connect().await?;
            return Ok(Entry::dir(""));
        }
        let name = path::file_name(&np);
        let parent = self.full(&path::parent(&np));
        self.list_dir(parent)
            .await?
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| Error::not_found(p))
    }

    async fn list(&self, p: &str) -> Result<Vec<Entry>> {
        self.list_dir(self.full(p)).await
    }

    async fn read_range(&self, p: &str, offset: u64, len: u64) -> Result<Bytes> {
        let fp = self.full(p);
        self.with(move |c| {
            Box::pin(async move {
                // Right after a rename / upload some servers can't open the file
                // yet (rclone on Windows answers 551): retry briefly.
                let mut delay = Duration::from_millis(100);
                let mut tries = 0;
                let mut stream = loop {
                    if offset > 0 {
                        c.s.resume_transfer(offset as usize).await.map_err(|e| map_ftp(e, &fp))?;
                    }
                    match c.s.retr_as_stream(&fp).await {
                        Ok(s) => break s,
                        Err(FtpError::UnexpectedResponse(r)) if tries < 3 && retr_busy(r.status.code()) => {
                            tries += 1;
                            tokio::time::sleep(delay).await;
                            delay *= 2;
                        }
                        Err(e) => return Err(map_ftp(e, &fp)),
                    }
                };
                let mut buf = vec![0u8; len as usize];
                let mut got = 0;
                while got < buf.len() {
                    let n = stream.read(&mut buf[got..]).await.map_err(Error::from)?;
                    if n == 0 {
                        break;
                    }
                    got += n;
                }
                buf.truncate(got);
                if got < len as usize {
                    // Reached EOF: finish normally.
                    stream.finish().await.map_err(|e| map_ftp(e, &fp))?;
                } else {
                    // Stopped early: abort the transfer (some servers answer 426 then 226).
                    if c.s.abort(stream).await.is_err() {
                        // Data is complete; just don't reuse this control connection.
                        c.broken = true;
                    }
                }
                Ok(Bytes::from(buf))
            })
        })
        .await
    }

    async fn upload(&self, p: &str, local: &Path, size: u64, progress: Progress<'_>) -> Result<()> {
        let fp = self.full(p);
        let file = tokio::fs::File::open(local).await?;
        let n = Arc::new(AtomicU64::new(0));
        let n2 = n.clone();
        let fut = self.with(move |c| {
            Box::pin(async move {
                let mut r = Counting { inner: file, n: n2 };
                c.s.put_file(&fp, &mut r).await.map_err(|e| map_ftp(e, &fp))?;
                Ok(())
            })
        });
        tokio::pin!(fut);
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                r = &mut fut => { progress(size); return r; }
                _ = tick.tick() => progress(n.load(Ordering::Relaxed).min(size)),
            }
        }
    }

    async fn mkdir(&self, p: &str) -> Result<()> {
        let fp = self.full(p);
        self.with(move |c| Box::pin(async move { c.s.mkdir(&fp).await.map_err(|e| map_ftp(e, &fp)) })).await
    }

    async fn remove_file(&self, p: &str) -> Result<()> {
        let fp = self.full(p);
        self.with(move |c| Box::pin(async move { c.s.rm(&fp).await.map_err(|e| map_ftp(e, &fp)) })).await
    }

    async fn remove_dir(&self, p: &str) -> Result<()> {
        let fp = self.full(p);
        if !self.list(p).await?.is_empty() {
            return Err(Error::new(ErrorKind::NotEmpty, "directory not empty"));
        }
        self.with(move |c| Box::pin(async move { c.s.rmdir(&fp).await.map_err(|e| map_ftp(e, &fp)) })).await
    }

    async fn rename(&self, from: &str, to: &str) -> Result<()> {
        let (a, b) = (self.full(from), self.full(to));
        // Replace an existing target file like a local filesystem would.
        if let Ok(e) = self.stat(to).await {
            if !e.is_dir {
                let _ = self.remove_file(to).await;
            }
        }
        self.with(move |c| Box::pin(async move { c.s.rename(&a, &b).await.map_err(|e| map_ftp(e, &a)) })).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retr_busy_codes() {
        assert!(retr_busy(450) && retr_busy(451) && retr_busy(551));
        // Not found / permission stay immediate errors.
        assert!(!retr_busy(550) && !retr_busy(553) && !retr_busy(530));
    }
    #[test]
    fn list_formats() {
        let f = parse_list_line("-rw-r--r--    1 1000     1000          123 Nov 16 14:00 report 2026.txt").unwrap();
        assert_eq!(f.name(), "report 2026.txt");
        assert_eq!(f.size(), 123);
        let d = parse_list_line("11-16-26  02:00PM       <DIR>          photos").unwrap();
        assert!(d.is_directory());
        let m = parse_list_line("type=file;size=9;modify=20261116050000; 한글.txt").unwrap();
        assert_eq!(m.name(), "한글.txt");

    }
    #[test]
    fn cp949_roundtrip() {
        use suppaftp::Encoding;
        let b = Cp949.encode("한글.txt").unwrap();
        assert_eq!(b, vec![0xC7, 0xD1, 0xB1, 0xDB, b'.', b't', b'x', b't']);
        assert_eq!(Cp949.decode(&b), "한글.txt");
    }
}
