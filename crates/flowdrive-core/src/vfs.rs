//! `DriveFs`: what the OS-facing adapters (loopback WebDAV on macOS,
//! WinFsp on Windows) talk to. Adds on top of a `RemoteFs`:
//!
//! * block cache with read-ahead → partial reads / streaming
//! * write staging + background upload queue → saving returns immediately
//! * retry + reconnect with fail-fast while offline → the file manager never hangs
//! * metadata cache, local-only Finder junk, read-only mode

use crate::backend::{Entry, RemoteFs};
use crate::error::{Error, ErrorKind, Result};
use crate::path;
use bytes::Bytes;
use lru::LruCache;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::sync::mpsc;
// Same as std's in production; follows the paused clock in tests.
use tokio::time::Instant;

pub const BLOCK: u64 = 1024 * 1024;
const META_TTL: Duration = Duration::from_secs(5);
const OP_TIMEOUT: Duration = Duration::from_secs(20);
/// While offline: one quick attempt so the file manager never stalls.
const OFFLINE_TIMEOUT: Duration = Duration::from_secs(3);
/// While offline: at most one real attempt this often; everything else fails
/// at once (a single Explorer save is a dozen+ lookups).
const PROBE_INTERVAL: Duration = Duration::from_secs(3);
const READ_AHEAD: u64 = 2;
const MAX_TRANSFERS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DriveStatus {
    Connected,
    Reconnecting,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferState {
    Queued,
    Uploading,
    Downloading,
    /// Waiting for the connection to come back.
    Waiting,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    /// This PC → server (saves on the drive, uploads from the Files page).
    Upload,
    /// Server → this PC (downloads from the Files page).
    Download,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: u64,
    pub drive_id: String,
    pub direction: Direction,
    pub path: String,
    pub size: u64,
    pub sent: u64,
    pub state: TransferState,
    pub error: Option<String>,
    /// Unix seconds.
    pub updated: u64,
}

pub trait EventSink: Send + Sync {
    fn transfer(&self, _t: &Transfer) {}
    fn status(&self, _drive_id: &str, _s: DriveStatus) {}
}

pub struct NoEvents;
impl EventSink for NoEvents {}

#[derive(Debug, Clone, Default)]
pub struct VfsOptions {
    pub read_only: bool,
    pub cache_mb: u32,
}

struct Pending {
    staged: PathBuf,
    size: u64,
    modified: SystemTime,
    transfer: u64,
    uploading: bool,
    version: u64,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct BlockKey {
    path: String,
    size: u64,
    mtime: u64,
    index: u64,
}

pub struct DriveFs {
    pub id: String,
    backend: Arc<dyn RemoteFs>,
    opts: VfsOptions,
    stage: tempfile::TempDir,
    meta: Mutex<HashMap<String, (Instant, Option<Entry>)>>,
    dirs: Mutex<HashMap<String, (Instant, Vec<Entry>)>>,
    /// Bumped by every invalidation. A `stat`/`list` answer is cached only if
    /// no invalidation happened while it was being fetched (otherwise it may
    /// predate a rename/upload and would stay stale for `META_TTL`).
    epoch: AtomicU64,
    /// Entries dropped by invalidation, kept as "last known" answers for
    /// when the server cannot be reached (never served while online).
    stale_meta: Mutex<HashMap<String, Option<Entry>>>,
    stale_dirs: Mutex<HashMap<String, Vec<Entry>>>,
    /// Last real attempt while offline (see `PROBE_INTERVAL`).
    probe: Mutex<Option<Instant>>,
    blocks: Mutex<LruCache<BlockKey, Bytes>>,
    inflight: Mutex<HashSet<BlockKey>>,
    last_read: Mutex<HashMap<String, u64>>,
    pending: Mutex<HashMap<String, Pending>>,
    local_only: Mutex<HashMap<String, (Vec<u8>, SystemTime)>>,
    queue: mpsc::UnboundedSender<String>,
    transfers: Mutex<VecDeque<Transfer>>,
    next_id: AtomicU64,
    status: Mutex<(DriveStatus, Instant)>,
    sink: Arc<dyn EventSink>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn mtime_secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A file being written; becomes an upload when committed.
pub struct StagedFile {
    pub path: PathBuf,
}

impl DriveFs {
    pub fn new(id: impl Into<String>, backend: Arc<dyn RemoteFs>, opts: VfsOptions, sink: Arc<dyn EventSink>) -> Result<Arc<Self>> {
        let (tx, rx) = mpsc::unbounded_channel();
        let blocks = NonZeroUsize::new(opts.cache_mb.max(16) as usize).unwrap();
        let fs = Arc::new(Self {
            id: id.into(),
            backend,
            opts,
            stage: tempfile::Builder::new().prefix("flowdrive-stage-").tempdir()?,
            meta: Mutex::new(HashMap::new()),
            dirs: Mutex::new(HashMap::new()),
            epoch: AtomicU64::new(0),
            stale_meta: Mutex::new(HashMap::new()),
            stale_dirs: Mutex::new(HashMap::new()),
            probe: Mutex::new(None),
            blocks: Mutex::new(LruCache::new(blocks)),
            inflight: Mutex::new(HashSet::new()),
            last_read: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            local_only: Mutex::new(HashMap::new()),
            queue: tx,
            transfers: Mutex::new(VecDeque::new()),
            next_id: AtomicU64::new(1),
            status: Mutex::new((DriveStatus::Connected, Instant::now())),
            sink,
        });
        tokio::spawn(upload_worker(Arc::downgrade(&fs), rx));
        Ok(fs)
    }

    pub fn read_only(&self) -> bool {
        self.opts.read_only
    }
    pub fn status(&self) -> DriveStatus {
        self.status.lock().unwrap().0
    }
    pub fn transfers(&self) -> Vec<Transfer> {
        self.transfers.lock().unwrap().iter().cloned().collect()
    }
    /// Uploads not yet finished (queued, running or waiting).
    pub fn pending_uploads(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    fn set_status(&self, s: DriveStatus) {
        let changed = {
            let mut g = self.status.lock().unwrap();
            let changed = g.0 != s;
            *g = (s, Instant::now());
            changed
        };
        if changed {
            self.sink.status(&self.id, s);
        }
    }

    fn check_writable(&self) -> Result<()> {
        if self.opts.read_only {
            Err(Error::new(ErrorKind::ReadOnly, "read-only drive"))
        } else {
            Ok(())
        }
    }

    /// Run a backend call with timeout, reconnect and exponential backoff.
    /// While the drive is offline, fail fast instead of blocking the caller.
    async fn retry<T, F, Fut>(&self, f: F) -> Result<T>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let offline = self.status.lock().unwrap().0 == DriveStatus::Offline;
        if offline {
            let mut last = self.probe.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < PROBE_INTERVAL) {
                return Err(Error::network("server unreachable (offline)"));
            }
            *last = Some(Instant::now());
        }
        let (attempts, timeout) = if offline { (1, OFFLINE_TIMEOUT) } else { (4, OP_TIMEOUT) };
        let mut delay = Duration::from_millis(500);
        let mut last = Error::network("unreachable");
        for i in 0..attempts {
            let r = match tokio::time::timeout(timeout, f()).await {
                Ok(r) => r,
                Err(_) => Err(Error::new(ErrorKind::Timeout, "operation timed out")),
            };
            match r {
                Ok(v) => {
                    self.set_status(DriveStatus::Connected);
                    return Ok(v);
                }
                Err(e) if e.retryable() => {
                    log::warn!("[{}] retryable error: {e}", self.id);
                    // Refused / unreachable: nothing is listening, retrying now only
                    // stalls the file manager. Same if another call already found the
                    // server gone. (Dropped links and timeouts are retried.)
                    let give_up = e.kind == ErrorKind::HostUnreachable || (!offline && self.status() == DriveStatus::Offline);
                    last = e;
                    self.backend.reset().await;
                    if give_up {
                        break;
                    }
                    if i + 1 < attempts {
                        self.set_status(DriveStatus::Reconnecting);
                        tokio::time::sleep(delay).await;
                        delay *= 2;
                    }
                }
                Err(e) => {
                    // The server answered (not found, permission, …): the link is fine.
                    if !matches!(e.kind, ErrorKind::Auth | ErrorKind::Tls | ErrorKind::HostKeyMismatch | ErrorKind::HostKeyUnknown) {
                        self.set_status(DriveStatus::Connected);
                    }
                    return Err(e);
                }
            }
        }
        *self.probe.lock().unwrap() = Some(Instant::now());
        self.set_status(DriveStatus::Offline);
        Err(last)
    }

    /// What we last saw of `p`, however old: the answer while the server is
    /// unreachable. A name missing from its folder's last listing is
    /// "not found", so files can be created (queued) offline.
    fn last_known(&self, p: &str) -> Option<Result<Entry>> {
        let found = |e: Option<Entry>| e.ok_or_else(|| Error::not_found(p));
        if let Some((_, e)) = self.meta.lock().unwrap().get(p) {
            return Some(found(e.clone()));
        }
        if let Some(e) = self.stale_meta.lock().unwrap().get(p) {
            return Some(found(e.clone()));
        }
        let (parent, name) = (path::parent(p), path::file_name(p));
        let listing = self.dirs.lock().unwrap().get(&parent).map(|(_, l)| l.clone()).or_else(|| self.stale_dirs.lock().unwrap().get(&parent).cloned());
        listing.map(|l| found(l.into_iter().find(|e| e.name == name)))
    }

    fn last_listing(&self, p: &str) -> Option<Vec<Entry>> {
        self.dirs.lock().unwrap().get(p).map(|(_, l)| l.clone()).or_else(|| self.stale_dirs.lock().unwrap().get(p).cloned())
    }

    fn invalidate(&self, p: &str) {
        let p = path::normalize(p);
        // Bump before clearing: a fetch that checks the epoch under the cache
        // lock either sees the bump or has its insert removed below.
        self.epoch.fetch_add(1, Ordering::SeqCst);
        if let Some((_, e)) = self.meta.lock().unwrap().remove(&p) {
            self.stale_meta.lock().unwrap().insert(p.clone(), e);
        }
        let mut d = self.dirs.lock().unwrap();
        let mut sd = self.stale_dirs.lock().unwrap();
        for k in [path::parent(&p), p] {
            if let Some((_, l)) = d.remove(&k) {
                sd.insert(k, l);
            }
        }
    }

    fn invalidate_tree(&self, p: &str) {
        let p = path::normalize(p);
        let pre = format!("{}/", p.trim_end_matches('/'));
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let parent = path::parent(&p);
        {
            let mut m = self.meta.lock().unwrap();
            let mut sm = self.stale_meta.lock().unwrap();
            let gone: Vec<String> = m.keys().filter(|k| *k == &p || k.starts_with(&pre)).cloned().collect();
            for k in gone {
                if let Some((_, e)) = m.remove(&k) {
                    sm.insert(k, e);
                }
            }
        }
        {
            let mut d = self.dirs.lock().unwrap();
            let mut sd = self.stale_dirs.lock().unwrap();
            let gone: Vec<String> = d.keys().filter(|k| *k == &p || k.starts_with(&pre) || *k == &parent).cloned().collect();
            for k in gone {
                if let Some((_, l)) = d.remove(&k) {
                    sd.insert(k, l);
                }
            }
        }
        self.blocks_for(&p, true);
    }

    fn blocks_for(&self, p: &str, tree: bool) {
        let pre = format!("{}/", p.trim_end_matches('/'));
        let mut b = self.blocks.lock().unwrap();
        let keys: Vec<BlockKey> = b.iter().map(|(k, _)| k.clone()).filter(|k| k.path == p || (tree && k.path.starts_with(&pre))).collect();
        for k in keys {
            b.pop(&k);
        }
    }

    fn overlay(&self, p: &str) -> Option<Entry> {
        if let Some((data, t)) = self.local_only.lock().unwrap().get(p) {
            return Some(Entry { name: path::file_name(p), is_dir: false, size: data.len() as u64, modified: *t });
        }
        self.pending
            .lock()
            .unwrap()
            .get(p)
            .map(|pd| Entry { name: path::file_name(p), is_dir: false, size: pd.size, modified: pd.modified })
    }

    pub async fn stat(&self, p: &str) -> Result<Entry> {
        let p = path::normalize(p);
        if let Some(e) = self.overlay(&p) {
            return Ok(e);
        }
        if p == "/" {
            return Ok(Entry::dir(""));
        }
        if path::is_local_only(&p) {
            return Err(Error::not_found(&p));
        }
        if let Some((t, e)) = self.meta.lock().unwrap().get(&p) {
            if t.elapsed() < META_TTL {
                return e.clone().ok_or_else(|| Error::not_found(&p));
            }
        }
        let parent = path::parent(&p);
        let name = path::file_name(&p);
        if let Some((t, list)) = self.dirs.lock().unwrap().get(&parent) {
            if t.elapsed() < META_TTL {
                return list.iter().find(|e| e.name == name).cloned().ok_or_else(|| Error::not_found(&p));
            }
        }
        let epoch = self.epoch.load(Ordering::SeqCst);
        let r = self.retry(|| self.backend.stat(&p)).await;
        if let Err(e) = &r {
            if e.retryable() {
                if let Some(known) = self.last_known(&p) {
                    return known;
                }
            }
        }
        let cached = match &r {
            Ok(e) => Some(Some(e.clone())),
            Err(e) if e.kind == ErrorKind::NotFound => Some(None),
            _ => None,
        };
        if let Some(v) = cached {
            let mut m = self.meta.lock().unwrap();
            if self.epoch.load(Ordering::SeqCst) == epoch {
                m.insert(p.clone(), (Instant::now(), v));
            }
        }
        r
    }

    pub async fn list(&self, p: &str) -> Result<Vec<Entry>> {
        let p = path::normalize(p);
        let cached = self.dirs.lock().unwrap().get(&p).filter(|(t, _)| t.elapsed() < META_TTL).map(|(_, l)| l.clone());
        let mut list = match cached {
            Some(l) => l,
            None => {
                // If something changed while the listing was in flight (an
                // upload finished, a rename), it may predate that change: fetch
                // again, and never cache it.
                let mut attempt = 0;
                loop {
                    let epoch = self.epoch.load(Ordering::SeqCst);
                    let l = match self.retry(|| self.backend.list(&p)).await {
                        Ok(l) => l,
                        // Unreachable: show the folder as last seen (plus local changes below).
                        Err(e) if e.retryable() => match self.last_listing(&p) {
                            Some(l) => break l,
                            None => return Err(e),
                        },
                        Err(e) => return Err(e),
                    };
                    let now = Instant::now();
                    let mut m = self.meta.lock().unwrap();
                    let mut d = self.dirs.lock().unwrap();
                    if self.epoch.load(Ordering::SeqCst) == epoch {
                        for e in &l {
                            m.insert(path::join(&p, &e.name), (now, Some(e.clone())));
                        }
                        d.insert(p.clone(), (now, l.clone()));
                        break l;
                    }
                    attempt += 1;
                    if attempt >= 3 {
                        break l; // busy directory: answer uncached
                    }
                }
            }
        };
        // Files still uploading / Finder metadata kept locally.
        let mut extra: Vec<Entry> = Vec::new();
        for (k, pd) in self.pending.lock().unwrap().iter() {
            if path::parent(k) == p {
                extra.push(Entry { name: path::file_name(k), is_dir: false, size: pd.size, modified: pd.modified });
            }
        }
        for (k, (d, t)) in self.local_only.lock().unwrap().iter() {
            if path::parent(k) == p {
                extra.push(Entry { name: path::file_name(k), is_dir: false, size: d.len() as u64, modified: *t });
            }
        }
        for e in extra {
            if let Some(x) = list.iter_mut().find(|x| x.name == e.name) {
                *x = e;
            } else {
                list.push(e);
            }
        }
        Ok(list)
    }

    async fn block(self: &Arc<Self>, key: &BlockKey) -> Result<Bytes> {
        if let Some(b) = self.blocks.lock().unwrap().get(key) {
            return Ok(b.clone());
        }
        let (p, off) = (key.path.clone(), key.index * BLOCK);
        let b = self.retry(|| self.backend.read_range(&p, off, BLOCK)).await?;
        self.blocks.lock().unwrap().put(key.clone(), b.clone());
        Ok(b)
    }

    fn prefetch(self: &Arc<Self>, key: BlockKey) {
        if self.blocks.lock().unwrap().contains(&key) || !self.inflight.lock().unwrap().insert(key.clone()) {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let _ = me.block(&key).await;
            me.inflight.lock().unwrap().remove(&key);
        });
    }

    /// Read `len` bytes at `offset` (shorter at EOF) without downloading the file.
    pub async fn read(self: &Arc<Self>, p: &str, offset: u64, len: u64) -> Result<Bytes> {
        let p = path::normalize(p);
        if let Some((d, _)) = self.local_only.lock().unwrap().get(&p) {
            let s = (offset as usize).min(d.len());
            let e = (s + len as usize).min(d.len());
            return Ok(Bytes::copy_from_slice(&d[s..e]));
        }
        let staged = self.pending.lock().unwrap().get(&p).map(|pd| pd.staged.clone());
        if let Some(sp) = staged {
            return read_local(&sp, offset, len).await;
        }
        let e = self.stat(&p).await?;
        if e.is_dir {
            return Err(Error::new(ErrorKind::Other, "is a directory"));
        }
        if offset >= e.size || len == 0 {
            return Ok(Bytes::new());
        }
        let end = (offset + len).min(e.size);
        let mk = |index| BlockKey { path: p.clone(), size: e.size, mtime: mtime_secs(e.modified), index };
        let (first, last) = (offset / BLOCK, (end - 1) / BLOCK);
        // Sequential access → fetch ahead (video playback, copying).
        let sequential = self.last_read.lock().unwrap().insert(p.clone(), end) == Some(offset);
        if sequential || offset == 0 {
            let max_index = (e.size - 1) / BLOCK;
            for i in last + 1..=(last + READ_AHEAD).min(max_index) {
                self.prefetch(mk(i));
            }
        }
        let mut out = Vec::with_capacity((end - offset) as usize);
        for i in first..=last {
            let b = self.block(&mk(i)).await?;
            let bstart = i * BLOCK;
            let s = offset.max(bstart) - bstart;
            let e2 = (end.min(bstart + BLOCK) - bstart).min(b.len() as u64);
            if s >= e2 {
                break;
            }
            out.extend_from_slice(&b[s as usize..e2 as usize]);
        }
        Ok(Bytes::from(out))
    }

    /// Start writing `p`. With `truncate == false` the current content is
    /// copied into the staging file first.
    pub async fn open_write(self: &Arc<Self>, p: &str, truncate: bool) -> Result<StagedFile> {
        let p = path::normalize(p);
        if !path::is_local_only(&p) {
            self.check_writable()?;
        }
        let staged = self.stage.path().join(uuid::Uuid::new_v4().to_string());
        tokio::fs::File::create(&staged).await?;
        if !truncate {
            if let Ok(e) = self.stat(&p).await {
                if !e.is_dir && e.size > 0 {
                    use tokio::io::AsyncWriteExt;
                    let mut f = tokio::fs::OpenOptions::new().write(true).open(&staged).await?;
                    let mut off = 0;
                    while off < e.size {
                        let b = self.read(&p, off, BLOCK * 4).await?;
                        if b.is_empty() {
                            break;
                        }
                        f.write_all(&b).await?;
                        off += b.len() as u64;
                    }
                    f.flush().await?;
                }
            }
        }
        Ok(StagedFile { path: staged })
    }

    /// The staging file is complete: show it immediately, upload in background.
    pub async fn commit(self: &Arc<Self>, p: &str, staged: StagedFile) -> Result<()> {
        let p = path::normalize(p);
        let meta = tokio::fs::metadata(&staged.path).await?;
        if path::is_local_only(&p) {
            let data = tokio::fs::read(&staged.path).await?;
            let _ = tokio::fs::remove_file(&staged.path).await;
            self.local_only.lock().unwrap().insert(p, (data, SystemTime::now()));
            return Ok(());
        }
        self.check_writable()?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let old = {
            let mut g = self.pending.lock().unwrap();
            let version = g.get(&p).map(|x| x.version + 1).unwrap_or(0);
            let uploading = g.get(&p).map(|x| x.uploading).unwrap_or(false);
            let old = g.insert(
                p.clone(),
                Pending { staged: staged.path.clone(), size: meta.len(), modified: SystemTime::now(), transfer: id, uploading, version },
            );
            old
        };
        if let Some(o) = old {
            if !o.uploading {
                // Superseded before it started.
                let _ = std::fs::remove_file(&o.staged);
                self.update_transfer(o.transfer, |t| {
                    t.state = TransferState::Done;
                    t.error = Some("superseded".into());
                });
            }
        }
        self.push_transfer(Transfer {
            id,
            drive_id: self.id.clone(),
            direction: Direction::Upload,
            path: p.clone(),
            size: meta.len(),
            sent: 0,
            state: TransferState::Queued,
            error: None,
            updated: now_secs(),
        });
        self.invalidate(&p);
        self.blocks_for(&p, false);
        let _ = self.queue.send(p);
        Ok(())
    }

    fn push_transfer(&self, t: Transfer) {
        self.sink.transfer(&t);
        let mut g = self.transfers.lock().unwrap();
        g.push_front(t);
        while g.len() > MAX_TRANSFERS {
            g.pop_back();
        }
    }

    fn update_transfer(&self, id: u64, f: impl FnOnce(&mut Transfer)) {
        let snapshot = {
            let mut g = self.transfers.lock().unwrap();
            g.iter_mut().find(|t| t.id == id).map(|t| {
                f(t);
                t.updated = now_secs();
                t.clone()
            })
        };
        if let Some(t) = snapshot {
            self.sink.transfer(&t);
        }
    }

    /// Wait until the upload of `p` (if running) has finished.
    async fn wait_not_uploading(&self, p: &str) {
        loop {
            let busy = self.pending.lock().unwrap().get(p).map(|x| x.uploading).unwrap_or(false);
            if !busy {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Wait until every upload below `dir` has reached the server.
    pub async fn flush_tree(&self, dir: &str) {
        let pre = format!("{}/", path::normalize(dir).trim_end_matches('/'));
        loop {
            let busy = self.pending.lock().unwrap().keys().any(|k| k.starts_with(&pre) || pre == "//");
            if !busy {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn mkdir(&self, p: &str) -> Result<()> {
        self.check_writable()?;
        let p = path::normalize(p);
        let r = self.retry(|| self.backend.mkdir(&p)).await;
        self.invalidate(&p);
        r?;
        self.meta.lock().unwrap().insert(p.clone(), (Instant::now(), Some(Entry::dir(path::file_name(&p)))));
        Ok(())
    }

    pub async fn remove_file(&self, p: &str) -> Result<()> {
        let p = path::normalize(p);
        if self.local_only.lock().unwrap().remove(&p).is_some() || path::is_local_only(&p) {
            return Ok(());
        }
        self.check_writable()?;
        self.wait_not_uploading(&p).await;
        let had_pending = self.pending.lock().unwrap().remove(&p).map(|pd| {
            let _ = std::fs::remove_file(&pd.staged);
            self.update_transfer(pd.transfer, |t| {
                t.state = TransferState::Done;
                t.error = Some("deleted".into());
            });
        });
        let r = self.retry(|| self.backend.remove_file(&p)).await;
        self.invalidate(&p);
        self.blocks_for(&p, false);
        match r {
            Err(e) if e.kind == ErrorKind::NotFound && had_pending.is_some() => Ok(()),
            r => r,
        }
    }

    pub async fn remove_dir(&self, p: &str) -> Result<()> {
        self.check_writable()?;
        let p = path::normalize(p);
        let pre = format!("{}/", p);
        self.local_only.lock().unwrap().retain(|k, _| !k.starts_with(&pre));
        let r = self.retry(|| self.backend.remove_dir(&p)).await;
        self.invalidate_tree(&p);
        r
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        let (from, to) = (path::normalize(from), path::normalize(to));
        if path::is_local_only(&from) || path::is_local_only(&to) {
            let mut lo = self.local_only.lock().unwrap();
            if let Some(v) = lo.remove(&from) {
                lo.insert(to, v);
            }
            return Ok(());
        }
        self.check_writable()?;
        self.wait_not_uploading(&from).await;
        let moved = {
            let mut g = self.pending.lock().unwrap();
            g.remove(&from).map(|pd| {
                g.insert(to.clone(), pd);
            })
        };
        if moved.is_some() {
            // Not uploaded yet: it will be uploaded under the new name.
            if let Some(t) = self.pending.lock().unwrap().get(&to).map(|pd| pd.transfer) {
                let to2 = to.clone();
                self.update_transfer(t, |tr| tr.path = to2);
            }
            let _ = self.queue.send(to.clone());
            // An older copy may exist on the server under the old name.
            let _ = self.retry(|| self.backend.remove_file(&from)).await;
            self.invalidate(&from);
            self.invalidate(&to);
            return Ok(());
        }
        if self.stat(&from).await.map(|e| e.is_dir).unwrap_or(false) {
            self.flush_tree(&from).await;
        }
        let r = self.retry(|| self.backend.rename(&from, &to)).await;
        self.invalidate_tree(&from);
        self.invalidate_tree(&to);
        r
    }

    /// Server has no copy primitive in every protocol: stage + upload.
    pub async fn copy_file(self: &Arc<Self>, from: &str, to: &str) -> Result<()> {
        self.check_writable()?;
        let staged = self.stage.path().join(uuid::Uuid::new_v4().to_string());
        {
            use tokio::io::AsyncWriteExt;
            let mut f = tokio::fs::File::create(&staged).await?;
            let e = self.stat(from).await?;
            let mut off = 0;
            while off < e.size {
                let b = self.read(from, off, BLOCK * 4).await?;
                if b.is_empty() {
                    break;
                }
                f.write_all(&b).await?;
                off += b.len() as u64;
            }
            f.flush().await?;
        }
        self.commit(to, StagedFile { path: staged }).await
    }

    pub async fn quota(&self) -> Option<(u64, Option<u64>)> {
        self.backend.quota().await
    }

    /// Upload a file from this PC to `p` through the normal background queue
    /// (it shows up in transfers like a save on the drive).
    pub async fn upload_from(self: &Arc<Self>, local: &Path, p: &str) -> Result<()> {
        self.check_writable()?;
        let staged = self.stage.path().join(uuid::Uuid::new_v4().to_string());
        if let Err(e) = tokio::fs::copy(local, &staged).await {
            let _ = tokio::fs::remove_file(&staged).await;
            return Err(e.into());
        }
        self.commit(p, StagedFile { path: staged }).await
    }

    /// Copy `p` to `local` on this PC, tracked as a download. Written to
    /// `<name>.part` first so a failed download never leaves a half file
    /// under the real name.
    pub async fn download_to(self: &Arc<Self>, p: &str, local: &Path) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        let p = path::normalize(p);
        let e = self.stat(&p).await?;
        if e.is_dir {
            return Err(Error::new(ErrorKind::Other, "is a directory"));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.push_transfer(Transfer {
            id,
            drive_id: self.id.clone(),
            direction: Direction::Download,
            path: p.clone(),
            size: e.size,
            sent: 0,
            state: TransferState::Downloading,
            error: None,
            updated: now_secs(),
        });
        let file_name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
        let part = local.with_file_name(format!("{file_name}.part"));
        let r = async {
            let mut f = tokio::fs::File::create(&part).await?;
            let mut off = 0;
            while off < e.size {
                let b = self.read(&p, off, BLOCK * 4).await?;
                if b.is_empty() {
                    break;
                }
                f.write_all(&b).await?;
                off += b.len() as u64;
                self.update_transfer(id, |t| t.sent = off);
            }
            f.flush().await?;
            drop(f);
            tokio::fs::rename(&part, local).await?;
            Ok::<u64, Error>(off)
        }
        .await;
        match &r {
            Ok(n) => {
                let n = *n;
                self.update_transfer(id, |t| {
                    t.state = TransferState::Done;
                    t.sent = n;
                    t.size = n;
                    t.error = None;
                });
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&part).await;
                self.update_transfer(id, |t| {
                    t.state = TransferState::Failed;
                    t.error = Some(err.message.clone());
                });
            }
        }
        r.map(|_| ())
    }

    async fn upload_one(self: &Arc<Self>, p: String) {
        let (staged, size, version, tid) = {
            let mut g = self.pending.lock().unwrap();
            let Some(pd) = g.get_mut(&p) else { return };
            if pd.uploading {
                return;
            }
            pd.uploading = true;
            (pd.staged.clone(), pd.size, pd.version, pd.transfer)
        };
        let mut delay = Duration::from_secs(1);
        let result = loop {
            self.update_transfer(tid, |t| {
                t.state = TransferState::Uploading;
                t.sent = 0;
            });
            let me = self.clone();
            let progress = move |n: u64| me.update_transfer(tid, |t| t.sent = n);
            match self.backend.upload(&p, &staged, size, &progress).await {
                Ok(()) => break Ok(()),
                Err(e) if e.retryable() => {
                    log::warn!("[{}] upload {p} failed, will retry: {e}", self.id);
                    // Keep "offline" (fail-fast lookups); only a connected drive becomes "reconnecting".
                    if self.status() == DriveStatus::Connected {
                        self.set_status(DriveStatus::Reconnecting);
                    }
                    self.update_transfer(tid, |t| {
                        t.state = TransferState::Waiting;
                        t.error = Some(e.message.clone());
                    });
                    self.backend.reset().await;
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(30));
                    // Superseded / deleted / renamed while waiting?
                    if self.pending.lock().unwrap().get(&p).map(|x| x.version) != Some(version) {
                        break Err(None);
                    }
                }
                Err(e) => break Err(Some(e)),
            }
        };
        match result {
            Ok(()) => {
                self.set_status(DriveStatus::Connected);
                self.update_transfer(tid, |t| {
                    t.state = TransferState::Done;
                    t.sent = size;
                    t.error = None;
                });
            }
            Err(Some(e)) => {
                log::error!("[{}] upload {p} failed: {e}", self.id);
                self.update_transfer(tid, |t| {
                    t.state = TransferState::Failed;
                    t.error = Some(e.message.clone());
                });
            }
            Err(None) => {
                // A newer save of the same file replaced this one while it waited.
                self.update_transfer(tid, |t| {
                    t.state = TransferState::Done;
                    t.error = Some("superseded".into());
                });
            }
        }
        let mut g = self.pending.lock().unwrap();
        let same = g.get(&p).map(|x| x.version == version && x.staged == staged).unwrap_or(false);
        if same {
            g.remove(&p);
            let _ = std::fs::remove_file(&staged);
        } else if let Some(x) = g.get_mut(&p) {
            // A newer version arrived meanwhile: upload it next.
            x.uploading = false;
            let _ = self.queue.send(p.clone());
            if x.staged != staged {
                let _ = std::fs::remove_file(&staged);
            }
        } else {
            let _ = std::fs::remove_file(&staged);
        }
        drop(g);
        self.invalidate(&p);
        self.blocks_for(&p, false);
    }
}

async fn read_local(p: &std::path::Path, offset: u64, len: u64) -> Result<Bytes> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut f = tokio::fs::File::open(p).await?;
    f.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut buf = Vec::with_capacity(len.min(16 << 20) as usize);
    (&mut f).take(len).read_to_end(&mut buf).await?;
    Ok(Bytes::from(buf))
}

async fn upload_worker(fs: std::sync::Weak<DriveFs>, mut rx: mpsc::UnboundedReceiver<String>) {
    while let Some(p) = rx.recv().await {
        let Some(fs) = fs.upgrade() else { return };
        fs.upload_one(p).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Progress, RemoteFs};
    use async_trait::async_trait;
    use std::sync::atomic::AtomicBool;

    /// In-memory server that can be switched off like a rebooting NAS.
    #[derive(Default)]
    struct Flaky {
        down: AtomicBool,
        files: Mutex<HashMap<String, Vec<u8>>>,
        list_delay: Mutex<Option<Duration>>,
        calls: AtomicU64,
    }

    impl Flaky {
        fn check(&self) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.down.load(Ordering::SeqCst) {
                Err(Error::new(ErrorKind::HostUnreachable, "connection refused"))
            } else {
                Ok(())
            }
        }
    }

    #[async_trait]
    impl RemoteFs for Flaky {
        async fn connect(&self) -> Result<()> {
            self.check()
        }
        async fn reset(&self) {}
        async fn stat(&self, p: &str) -> Result<Entry> {
            self.check()?;
            if p == "/" {
                return Ok(Entry::dir(""));
            }
            let f = self.files.lock().unwrap();
            f.get(p).map(|d| Entry { name: path::file_name(p), is_dir: false, size: d.len() as u64, modified: SystemTime::UNIX_EPOCH }).ok_or_else(|| Error::not_found(p))
        }
        async fn list(&self, _p: &str) -> Result<Vec<Entry>> {
            self.check()?;
            let l: Vec<Entry> = self.files.lock().unwrap().iter().map(|(k, d)| Entry { name: path::file_name(k), is_dir: false, size: d.len() as u64, modified: SystemTime::UNIX_EPOCH }).collect();
            // A slow server: the answer reflects the moment the request was served.
            let delay = *self.list_delay.lock().unwrap();
            if let Some(d) = delay {
                tokio::time::sleep(d).await;
            }
            Ok(l)
        }
        async fn read_range(&self, p: &str, off: u64, len: u64) -> Result<Bytes> {
            self.check()?;
            let f = self.files.lock().unwrap();
            let d = f.get(p).ok_or_else(|| Error::not_found(p))?;
            let s = (off as usize).min(d.len());
            Ok(Bytes::copy_from_slice(&d[s..(s + len as usize).min(d.len())]))
        }
        async fn upload(&self, p: &str, local: &std::path::Path, size: u64, progress: Progress<'_>) -> Result<()> {
            self.check()?;
            self.files.lock().unwrap().insert(p.to_string(), std::fs::read(local)?);
            progress(size);
            Ok(())
        }
        async fn mkdir(&self, _p: &str) -> Result<()> {
            self.check()
        }
        async fn remove_file(&self, p: &str) -> Result<()> {
            self.check()?;
            self.files.lock().unwrap().remove(p).map(|_| ()).ok_or_else(|| Error::not_found(p))
        }
        async fn remove_dir(&self, _p: &str) -> Result<()> {
            self.check()
        }
        async fn rename(&self, a: &str, b: &str) -> Result<()> {
            self.check()?;
            let mut f = self.files.lock().unwrap();
            let d = f.remove(a).ok_or_else(|| Error::not_found(a))?;
            f.insert(b.to_string(), d);
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn survives_server_restart() {
        let server = Arc::new(Flaky::default());
        server.files.lock().unwrap().insert("/a.txt".into(), b"hello".to_vec());
        let fs = DriveFs::new("t", server.clone(), VfsOptions { read_only: false, cache_mb: 16 }, Arc::new(NoEvents)).unwrap();
        assert_eq!(&fs.read("/a.txt", 0, 5).await.unwrap()[..], b"hello");

        // Server goes away: retries, then offline.
        server.down.store(true, Ordering::SeqCst);
        tokio::time::sleep(META_TTL * 2).await;
        let e = fs.stat("/b.txt").await.unwrap_err();
        assert!(e.retryable());
        assert_eq!(fs.status(), DriveStatus::Offline);

        // While offline: one quick attempt, no multi-second retry loop.
        let t = tokio::time::Instant::now();
        assert!(fs.list("/").await.is_err());
        assert!(t.elapsed() < Duration::from_millis(100), "{:?}", t.elapsed());

        // Saving still works; the upload waits for the server. macOS first
        // writes an empty placeholder, then the real content.
        let st = fs.open_write("/new.txt", true).await.unwrap();
        fs.commit("/new.txt", st).await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let st = fs.open_write("/new.txt", true).await.unwrap();
        std::fs::write(&st.path, b"saved offline").unwrap();
        fs.commit("/new.txt", st).await.unwrap();
        assert_eq!(fs.stat("/new.txt").await.unwrap().size, 13);
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(fs.pending_uploads(), 1);

        // Server is back: the queue drains, the drive is connected again.
        server.down.store(false, Ordering::SeqCst);
        for _ in 0..120 {
            if fs.pending_uploads() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(fs.pending_uploads(), 0);
        assert_eq!(server.files.lock().unwrap().get("/new.txt").map(|v| v.as_slice()), Some(&b"saved offline"[..]));
        tokio::time::sleep(META_TTL * 2).await;
        assert!(fs.list("/").await.is_ok());
        assert_eq!(fs.status(), DriveStatus::Connected);
        assert!(fs.transfers().iter().any(|t| t.path == "/new.txt" && t.state == TransferState::Done && t.error.is_none()));
        // The superseded placeholder must not be left "waiting".
        assert!(fs.transfers().iter().all(|t| matches!(t.state, TransferState::Done)), "{:?}", fs.transfers());
    }

    /// Regression (Windows E2E): a listing fetched before a rename finished
    /// must not be cached after the rename's invalidation (Explorer lists the
    /// drive concurrently with the app's own operations).
    #[tokio::test(start_paused = true)]
    async fn listing_in_flight_during_rename_is_not_cached() {
        let server = Arc::new(Flaky::default());
        server.files.lock().unwrap().insert("/a.txt".into(), b"x".to_vec());
        let fs = DriveFs::new("race", server.clone(), VfsOptions { read_only: false, cache_mb: 16 }, Arc::new(NoEvents)).unwrap();

        *server.list_delay.lock().unwrap() = Some(Duration::from_secs(1));
        let slow = tokio::spawn({
            let fs = fs.clone();
            async move { fs.list("/").await }
        });
        tokio::time::sleep(Duration::from_millis(10)).await; // the slow listing has read the old state
        *server.list_delay.lock().unwrap() = None;
        fs.rename("/a.txt", "/b.txt").await.unwrap();

        let names = |l: Vec<Entry>| l.into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(slow.await.unwrap().unwrap()), vec!["b.txt"], "in-flight listing returned stale data");
        assert_eq!(names(fs.list("/").await.unwrap()), vec!["b.txt"], "stale listing was cached");
        assert_eq!(fs.stat("/a.txt").await.unwrap_err().kind, ErrorKind::NotFound);
    }

    /// Regression (Windows 8.4 "save while offline"): once offline, Explorer's
    /// many lookups must answer instantly from what we last saw (not one
    /// network attempt each — a save took 30+ s and then failed), and saving
    /// must go to the upload queue.
    #[tokio::test(start_paused = true)]
    async fn offline_save_uses_last_known_metadata() {
        let server = Arc::new(Flaky::default());
        server.files.lock().unwrap().insert("/a.txt".into(), b"old".to_vec());
        let fs = DriveFs::new("off", server.clone(), VfsOptions { read_only: false, cache_mb: 16 }, Arc::new(NoEvents)).unwrap();
        assert_eq!(fs.list("/").await.unwrap().len(), 1); // the folder was browsed while online

        server.down.store(true, Ordering::SeqCst);
        tokio::time::sleep(META_TTL * 2).await; // cache expired
        let t = Instant::now();
        assert_eq!(fs.stat("/a.txt").await.unwrap().size, 3, "last known entry while the server is gone");
        assert_eq!(fs.status(), DriveStatus::Offline);
        assert!(t.elapsed() < Duration::from_millis(100), "connection refused: no retry backoff ({:?})", t.elapsed());

        // A save as Windows does it: lookups, create/overwrite, write, close.
        let calls = server.calls.load(Ordering::SeqCst);
        for _ in 0..20 {
            assert!(fs.stat("/a.txt").await.is_ok());
            assert_eq!(fs.stat("/new.txt").await.unwrap_err().kind, ErrorKind::NotFound);
            assert!(fs.list("/").await.unwrap().iter().any(|e| e.name == "a.txt"));
        }
        for (p, body) in [("/a.txt", &b"edited offline"[..]), ("/new.txt", &b"created offline"[..])] {
            let st = fs.open_write(p, true).await.unwrap();
            std::fs::write(&st.path, body).unwrap();
            fs.commit(p, st).await.unwrap();
        }
        assert!(server.calls.load(Ordering::SeqCst) - calls <= 2, "offline lookups must not each hit the network");
        assert_eq!(fs.stat("/new.txt").await.unwrap().size, 15);

        // Failing uploads keep the drive "offline" (fast) rather than "reconnecting" (slow retries).
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(fs.status(), DriveStatus::Offline);

        server.down.store(false, Ordering::SeqCst);
        for _ in 0..120 {
            if fs.pending_uploads() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(fs.pending_uploads(), 0);
        let f = server.files.lock().unwrap();
        assert_eq!(f.get("/a.txt").map(|v| v.as_slice()), Some(&b"edited offline"[..]));
        assert_eq!(f.get("/new.txt").map(|v| v.as_slice()), Some(&b"created offline"[..]));
    }

    #[tokio::test]
    async fn read_only_rejects_writes() {
        let fs = DriveFs::new("ro", Arc::new(Flaky::default()), VfsOptions { read_only: true, cache_mb: 16 }, Arc::new(NoEvents)).unwrap();
        assert_eq!(fs.open_write("/x", true).await.err().unwrap().kind, ErrorKind::ReadOnly);
        assert_eq!(fs.mkdir("/d").await.unwrap_err().kind, ErrorKind::ReadOnly);
        // Finder metadata is still accepted locally.
        assert!(fs.open_write("/._x", true).await.is_ok());
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("a.txt");
        std::fs::write(&local, "x").unwrap();
        assert_eq!(fs.upload_from(&local, "/a.txt").await.unwrap_err().kind, ErrorKind::ReadOnly);
    }

    #[tokio::test]
    async fn upload_from_and_download_to_pc_are_tracked() {
        let server = Arc::new(Flaky::default());
        let fs = DriveFs::new("pc", server.clone(), VfsOptions { read_only: false, cache_mb: 16 }, Arc::new(NoEvents)).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        // 3.5 blocks: several chunks, last one partial.
        let data: Vec<u8> = (0..(BLOCK as usize * 7 / 2)).map(|i| (i % 251) as u8).collect();
        let local = tmp.path().join("보고서.bin");
        std::fs::write(&local, &data).unwrap();

        fs.upload_from(&local, "/up/보고서.bin").await.unwrap();
        for _ in 0..200 {
            if fs.pending_uploads() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(server.files.lock().unwrap().get("/up/보고서.bin").map(|v| v.len()), Some(data.len()));
        let up = fs.transfers().into_iter().find(|t| t.path == "/up/보고서.bin").unwrap();
        assert_eq!((up.direction, up.state, up.sent), (Direction::Upload, TransferState::Done, data.len() as u64));

        let out = tmp.path().join("받은.bin");
        fs.download_to("/up/보고서.bin", &out).await.unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), data);
        assert!(!tmp.path().join("받은.bin.part").exists());
        let down = fs.transfers().into_iter().find(|t| t.direction == Direction::Download).unwrap();
        assert_eq!((down.state, down.sent, down.size), (TransferState::Done, data.len() as u64, data.len() as u64));

        // A failed download leaves no file behind and is shown as failed.
        let missing = tmp.path().join("없음.bin");
        assert_eq!(fs.download_to("/nope.bin", &missing).await.unwrap_err().kind, ErrorKind::NotFound);
        assert!(!missing.exists());
    }
}
