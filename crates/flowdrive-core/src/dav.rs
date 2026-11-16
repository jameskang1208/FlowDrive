//! Exposes a `DriveFs` as a WebDAV server bound to 127.0.0.1 only, behind a
//! random path token. macOS mounts this with its built-in WebDAV client
//! (no kernel extension); it is OS-independent and could serve Windows too.

use crate::error::{Error, ErrorKind};
use crate::vfs::{DriveFs, StagedFile};
use bytes::{Buf, Bytes};
use dav_server::davpath::DavPath;
use dav_server::fakels::FakeLs;
use dav_server::fs::{
    DavDirEntry, DavFile, DavFileSystem, DavMetaData, FsError, FsFuture, FsResult, FsStream, OpenOptions, ReadDirMeta,
};
use dav_server::DavHandler;
use futures_util::FutureExt;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use unicode_normalization::UnicodeNormalization;

fn fs_err(e: Error) -> FsError {
    match e.kind {
        ErrorKind::NotFound => FsError::NotFound,
        ErrorKind::Exists => FsError::Exists,
        ErrorKind::PermissionDenied | ErrorKind::ReadOnly | ErrorKind::Auth | ErrorKind::NotEmpty => FsError::Forbidden,
        ErrorKind::Unsupported => FsError::NotImplemented,
        _ => {
            log::warn!("dav: {e}");
            FsError::GeneralFailure
        }
    }
}

/// Decoded, NFC-normalized drive path (macOS sends decomposed Hangul).
fn dpath(p: &DavPath) -> String {
    let s = String::from_utf8_lossy(p.as_bytes()).nfc().collect::<String>();
    crate::path::normalize(&s)
}

#[derive(Debug, Clone)]
struct Meta {
    len: u64,
    modified: SystemTime,
    dir: bool,
}

impl DavMetaData for Meta {
    fn len(&self) -> u64 {
        self.len
    }
    fn modified(&self) -> FsResult<SystemTime> {
        Ok(self.modified)
    }
    fn is_dir(&self) -> bool {
        self.dir
    }
    fn is_symlink(&self) -> bool {
        false
    }
}

impl From<&crate::backend::Entry> for Meta {
    fn from(e: &crate::backend::Entry) -> Self {
        Meta { len: e.size, modified: e.modified, dir: e.is_dir }
    }
}

struct DirEntry {
    name: String,
    meta: Meta,
}

impl DavDirEntry for DirEntry {
    fn name(&self) -> Vec<u8> {
        self.name.as_bytes().to_vec()
    }
    fn metadata(&self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        let m = self.meta.clone();
        async move { Ok(Box::new(m) as Box<dyn DavMetaData>) }.boxed()
    }
}

#[derive(Debug)]
enum Mode {
    Read { size: u64, modified: SystemTime },
    Write { file: Option<tokio::fs::File>, staged: std::path::PathBuf, len: u64, dirty: bool },
}

struct Handle {
    fs: Arc<DriveFs>,
    path: String,
    pos: u64,
    mode: Mode,
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Handle({})", self.path)
    }
}

impl Handle {
    async fn ensure_open(&mut self) -> FsResult<&mut tokio::fs::File> {
        let Mode::Write { file, staged, .. } = &mut self.mode else { return Err(FsError::Forbidden) };
        if file.is_none() {
            // Re-opened after a commit: continue on a private copy.
            let fresh = self.fs.open_write(&self.path, false).await.map_err(fs_err)?;
            let _ = tokio::fs::copy(&*staged, &fresh.path).await;
            *staged = fresh.path;
            *file = Some(tokio::fs::OpenOptions::new().write(true).read(true).open(&*staged).await.map_err(|_| FsError::GeneralFailure)?);
        }
        Ok(file.as_mut().unwrap())
    }

    async fn write_all(&mut self, data: &[u8]) -> FsResult<()> {
        use tokio::io::AsyncSeekExt;
        let pos = self.pos;
        let f = self.ensure_open().await?;
        f.seek(SeekFrom::Start(pos)).await.map_err(|_| FsError::GeneralFailure)?;
        f.write_all(data).await.map_err(|_| FsError::InsufficientStorage)?;
        self.pos += data.len() as u64;
        if let Mode::Write { len, dirty, .. } = &mut self.mode {
            *len = (*len).max(self.pos);
            *dirty = true;
        }
        Ok(())
    }
}

impl DavFile for Handle {
    fn metadata(&mut self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        async move {
            let m = match &self.mode {
                Mode::Read { size, modified } => Meta { len: *size, modified: *modified, dir: false },
                Mode::Write { len, .. } => Meta { len: *len, modified: SystemTime::now(), dir: false },
            };
            Ok(Box::new(m) as Box<dyn DavMetaData>)
        }
        .boxed()
    }

    fn write_buf(&mut self, mut buf: Box<dyn Buf + Send>) -> FsFuture<'_, ()> {
        async move {
            while buf.has_remaining() {
                let chunk = buf.chunk().to_vec();
                buf.advance(chunk.len());
                self.write_all(&chunk).await?;
            }
            Ok(())
        }
        .boxed()
    }

    fn write_bytes(&mut self, buf: Bytes) -> FsFuture<'_, ()> {
        async move { self.write_all(&buf).await }.boxed()
    }

    fn read_bytes(&mut self, count: usize) -> FsFuture<'_, Bytes> {
        async move {
            match &self.mode {
                Mode::Read { .. } => {
                    let b = self.fs.read(&self.path, self.pos, count as u64).await.map_err(fs_err)?;
                    self.pos += b.len() as u64;
                    Ok(b)
                }
                Mode::Write { staged, .. } => {
                    use tokio::io::{AsyncReadExt, AsyncSeekExt};
                    let mut f = tokio::fs::File::open(staged).await.map_err(|_| FsError::GeneralFailure)?;
                    f.seek(SeekFrom::Start(self.pos)).await.map_err(|_| FsError::GeneralFailure)?;
                    let mut v = Vec::new();
                    f.take(count as u64).read_to_end(&mut v).await.map_err(|_| FsError::GeneralFailure)?;
                    self.pos += v.len() as u64;
                    Ok(Bytes::from(v))
                }
            }
        }
        .boxed()
    }

    fn seek(&mut self, pos: SeekFrom) -> FsFuture<'_, u64> {
        async move {
            let size = match &self.mode {
                Mode::Read { size, .. } => *size,
                Mode::Write { len, .. } => *len,
            };
            let new = match pos {
                SeekFrom::Start(n) => n as i64,
                SeekFrom::End(n) => size as i64 + n,
                SeekFrom::Current(n) => self.pos as i64 + n,
            };
            if new < 0 {
                return Err(FsError::GeneralFailure);
            }
            self.pos = new as u64;
            Ok(self.pos)
        }
        .boxed()
    }

    fn flush(&mut self) -> FsFuture<'_, ()> {
        async move {
            if let Mode::Write { file, staged, dirty, .. } = &mut self.mode {
                if let Some(f) = file.as_mut() {
                    f.flush().await.map_err(|_| FsError::GeneralFailure)?;
                }
                if *dirty || file.is_some() {
                    // Hand the staging file to the upload queue; the PUT returns now.
                    *file = None;
                    *dirty = false;
                    self.fs.commit(&self.path, StagedFile { path: staged.clone() }).await.map_err(fs_err)?;
                }
            }
            Ok(())
        }
        .boxed()
    }
}

#[derive(Clone)]
pub struct DavFs {
    fs: Arc<DriveFs>,
}

impl DavFs {
    pub fn new(fs: Arc<DriveFs>) -> Self {
        Self { fs }
    }
}

impl DavFileSystem for DavFs {
    fn open<'a>(&'a self, path: &'a DavPath, options: OpenOptions) -> FsFuture<'a, Box<dyn DavFile>> {
        async move {
            let p = dpath(path);
            if options.write {
                let existing = self.fs.stat(&p).await.ok();
                if let Some(e) = &existing {
                    if e.is_dir {
                        return Err(FsError::Forbidden);
                    }
                    if options.create_new {
                        return Err(FsError::Exists);
                    }
                } else if !options.create && !options.create_new {
                    return Err(FsError::NotFound);
                }
                // The parent folder must exist.
                let parent = crate::path::parent(&p);
                if !self.fs.stat(&parent).await.map(|e| e.is_dir).unwrap_or(false) {
                    return Err(FsError::NotFound);
                }
                let truncate = options.truncate || existing.is_none();
                let staged = self.fs.open_write(&p, truncate).await.map_err(fs_err)?;
                let len = tokio::fs::metadata(&staged.path).await.map(|m| m.len()).unwrap_or(0);
                let file = tokio::fs::OpenOptions::new().write(true).read(true).open(&staged.path).await.map_err(|_| FsError::GeneralFailure)?;
                let pos = if options.append { len } else { 0 };
                return Ok(Box::new(Handle {
                    fs: self.fs.clone(),
                    path: p,
                    pos,
                    mode: Mode::Write { file: Some(file), staged: staged.path, len, dirty: truncate },
                }) as Box<dyn DavFile>);
            }
            let e = self.fs.stat(&p).await.map_err(fs_err)?;
            if e.is_dir {
                return Err(FsError::Forbidden);
            }
            Ok(Box::new(Handle { fs: self.fs.clone(), path: p, pos: 0, mode: Mode::Read { size: e.size, modified: e.modified } })
                as Box<dyn DavFile>)
        }
        .boxed()
    }

    fn read_dir<'a>(&'a self, path: &'a DavPath, _meta: ReadDirMeta) -> FsFuture<'a, FsStream<Box<dyn DavDirEntry>>> {
        async move {
            let p = dpath(path);
            let list = self.fs.list(&p).await.map_err(fs_err)?;
            let items: Vec<FsResult<Box<dyn DavDirEntry>>> = list
                .iter()
                .map(|e| Ok(Box::new(DirEntry { name: e.name.clone(), meta: Meta::from(e) }) as Box<dyn DavDirEntry>))
                .collect();
            Ok(Box::pin(futures_util::stream::iter(items)) as FsStream<Box<dyn DavDirEntry>>)
        }
        .boxed()
    }

    fn metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        async move {
            let e = self.fs.stat(&dpath(path)).await.map_err(fs_err)?;
            Ok(Box::new(Meta::from(&e)) as Box<dyn DavMetaData>)
        }
        .boxed()
    }

    fn symlink_metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        self.metadata(path)
    }

    fn create_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        async move {
            let p = dpath(path);
            if self.fs.stat(&p).await.is_ok() {
                return Err(FsError::Exists);
            }
            if !self.fs.stat(&crate::path::parent(&p)).await.map(|e| e.is_dir).unwrap_or(false) {
                return Err(FsError::NotFound);
            }
            self.fs.mkdir(&p).await.map_err(fs_err)
        }
        .boxed()
    }

    fn remove_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        async move { self.fs.remove_dir(&dpath(path)).await.map_err(fs_err) }.boxed()
    }

    fn remove_file<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        async move { self.fs.remove_file(&dpath(path)).await.map_err(fs_err) }.boxed()
    }

    fn rename<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        async move { self.fs.rename(&dpath(from), &dpath(to)).await.map_err(fs_err) }.boxed()
    }

    fn copy<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        async move { self.fs.copy_file(&dpath(from), &dpath(to)).await.map_err(fs_err) }.boxed()
    }

    fn set_modified<'a>(&'a self, _path: &'a DavPath, _tm: SystemTime) -> FsFuture<'a, ()> {
        async move { Ok(()) }.boxed()
    }

    fn get_quota(&self) -> FsFuture<'_, (u64, Option<u64>)> {
        async move { self.fs.quota().await.ok_or(FsError::NotImplemented) }.boxed()
    }
}

/// A running loopback WebDAV server for one drive.
pub struct DavServer {
    pub addr: SocketAddr,
    /// URL path prefix, e.g. `/3f9c…/My NAS`.
    pub prefix: String,
    shutdown: Option<oneshot::Sender<()>>,
}

impl DavServer {
    /// Full URL to hand to the OS WebDAV client.
    pub fn url(&self) -> String {
        let enc: Vec<String> = self
            .prefix
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string())
            .collect();
        format!("http://{}/{}/", self.addr, enc.join("/"))
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for DavServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start serving `fs` at `http://127.0.0.1:<random port>/<token>/<volume>/`.
/// The last path segment becomes the volume name on macOS.
pub async fn serve(fs: Arc<DriveFs>, volume_name: &str) -> std::io::Result<DavServer> {
    let token: String = {
        use rand::Rng;
        let mut r = rand::rng();
        (0..24).map(|_| format!("{:x}", r.random_range(0..16u8))).collect()
    };
    let safe: String = volume_name.chars().map(|c| if c == '/' || c.is_control() { '_' } else { c }).collect();
    let prefix = format!("/{}/{}", token, safe);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?;

    let mut methods = dav_server::DavMethodSet::WEBDAV_RW;
    if fs.read_only() {
        methods = dav_server::DavMethodSet::WEBDAV_RO;
    }
    let handler: DavHandler = DavHandler::builder()
        .filesystem(Box::new(DavFs::new(fs)))
        .locksystem(FakeLs::new())
        .strip_prefix(prefix.clone())
        .methods(methods)
        .build_handler();

    let (tx, mut rx) = oneshot::channel::<()>();
    let pfx = prefix.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut rx => break,
                acc = listener.accept() => {
                    let Ok((stream, _)) = acc else { continue };
                    let h = handler.clone();
                    let pfx = pfx.clone();
                    tokio::spawn(async move {
                        let svc = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                            let h = h.clone();
                            let pfx = pfx.clone();
                            async move {
                                // Only requests carrying the secret token are served.
                                let path = percent_encoding::percent_decode_str(req.uri().path()).decode_utf8_lossy().nfc().collect::<String>();
                                let pfx_nfc: String = pfx.nfc().collect();
                                if !path.starts_with(&pfx_nfc) {
                                    let mut r = hyper::Response::new(dav_server::body::Body::from("forbidden"));
                                    *r.status_mut() = hyper::StatusCode::FORBIDDEN;
                                    return Ok::<_, Infallible>(r);
                                }
                                Ok::<_, Infallible>(h.handle(req).await)
                            }
                        });
                        let _ = http1::Builder::new().keep_alive(true).serve_connection(TokioIo::new(stream), svc).await;
                    });
                }
            }
        }
    });
    Ok(DavServer { addr, prefix, shutdown: Some(tx) })
}
