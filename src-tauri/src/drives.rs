//! Drive lifecycle: configs on disk, secrets in the platform store, connected
//! drives (VFS + loopback server + OS mount).

use flowdrive_core::config::{ConfigStore, DriveConfig, Secrets};
use flowdrive_core::error::{Error, ErrorKind};
use flowdrive_core::shell::{Shell, ShellEvent};
use flowdrive_core::vfs::{DriveFs, DriveStatus, EventSink, Transfer};
use flowdrive_core::{path, ActiveDrive, TestResult};
use flowdrive_platform::{secret_key, MountInfo, MountRequest, Platform};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

/// Who to open a console to: a saved drive with corrections typed at the
/// prompt, or (no `drive_id`) a direct `ssh user@host`.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShellTarget {
    pub drive_id: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub passphrase: Option<String>,
    pub key_path: Option<String>,
    /// Fingerprint the user said "yes" to.
    pub trust_fingerprint: Option<String>,
}

/// One row of the Files page.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Unix seconds (0 when the server doesn't say).
    pub modified: u64,
}

/// `dir/name`, or `dir/name (1).ext`, … if that already exists on this PC.
fn unique_local(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap()
}

struct Active {
    drive: ActiveDrive,
    mount: MountInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    Error,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveView {
    pub config: DriveConfig,
    pub state: State,
    /// Connection health while connected.
    pub link: Option<DriveStatus>,
    pub location: Option<String>,
    pub pending_uploads: usize,
    pub error: Option<TestResult>,
    pub has_password: bool,
}

/// How the drive manager tells the UI that something changed
/// (Tauri events in the app, polling in the dev bridge).
pub trait Notifier: Send + Sync {
    /// `drives-changed`, `drives-tick` or `transfer` (with the transfer as payload).
    fn emit(&self, event: &str, payload: serde_json::Value);
}

pub struct Drives {
    store: ConfigStore,
    pub platform: Platform,
    app: Arc<dyn Notifier>,
    cache_mb: AtomicU32,
    configs: Mutex<Vec<DriveConfig>>,
    active: tokio::sync::Mutex<HashMap<String, Active>>,
    states: Mutex<HashMap<String, (State, Option<TestResult>)>>,
    /// Cheap snapshot for `list()` without awaiting the async lock.
    snapshot: Mutex<HashMap<String, (String, Arc<flowdrive_core::vfs::DriveFs>)>>,
    /// Open SSH consoles by session id.
    shells: Mutex<HashMap<u64, Shell>>,
    next_shell: AtomicU64,
}

struct Sink(Arc<dyn Notifier>);

impl EventSink for Sink {
    fn transfer(&self, t: &Transfer) {
        self.0.emit("transfer", serde_json::to_value(t).unwrap_or_default());
    }
    fn status(&self, _drive_id: &str, _s: DriveStatus) {
        self.0.emit("drives-changed", serde_json::Value::Null);
    }
}

impl Drives {
    pub fn new(store: ConfigStore, platform: Platform, app: Arc<dyn Notifier>, cache_mb: u32) -> Arc<Self> {
        let configs = store.load_drives();
        Arc::new(Self {
            store,
            platform,
            app,
            cache_mb: AtomicU32::new(cache_mb),
            configs: Mutex::new(configs),
            active: tokio::sync::Mutex::new(HashMap::new()),
            states: Mutex::new(HashMap::new()),
            snapshot: Mutex::new(HashMap::new()),
            shells: Mutex::new(HashMap::new()),
            next_shell: AtomicU64::new(1),
        })
    }

    pub fn set_cache_mb(&self, mb: u32) {
        self.cache_mb.store(mb, Ordering::Relaxed);
    }

    fn changed(&self) {
        self.app.emit("drives-changed", serde_json::Value::Null);
    }

    fn set_state(&self, id: &str, s: State, err: Option<TestResult>) {
        self.states.lock().unwrap().insert(id.to_string(), (s, err));
        self.changed();
    }

    pub fn config(&self, id: &str) -> Option<DriveConfig> {
        self.configs.lock().unwrap().iter().find(|c| c.id == id).cloned()
    }

    pub fn configs(&self) -> Vec<DriveConfig> {
        self.configs.lock().unwrap().clone()
    }

    pub fn list(&self) -> Vec<DriveView> {
        let states = self.states.lock().unwrap().clone();
        let snap = self.snapshot.lock().unwrap();
        self.configs()
            .into_iter()
            .map(|c| {
                let (state, error) = states.get(&c.id).cloned().unwrap_or((State::Disconnected, None));
                let live = snap.get(&c.id);
                DriveView {
                    has_password: self.platform.secrets.get(&secret_key(&c.id, "password")).is_some(),
                    state,
                    link: live.map(|(_, fs)| fs.status()),
                    location: live.map(|(l, _)| l.clone()),
                    pending_uploads: live.map(|(_, fs)| fs.pending_uploads()).unwrap_or(0),
                    error,
                    config: c,
                }
            })
            .collect()
    }

    pub fn transfers(&self) -> Vec<Transfer> {
        let mut v: Vec<Transfer> = self.snapshot.lock().unwrap().values().flat_map(|(_, fs)| fs.transfers()).collect();
        v.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
        v
    }

    pub fn secrets(&self, id: &str) -> Secrets {
        Secrets {
            password: self.platform.secrets.get(&secret_key(id, "password")).unwrap_or_default(),
            passphrase: self.platform.secrets.get(&secret_key(id, "passphrase")).unwrap_or_default(),
        }
    }

    /// Insert or update. `secrets == None` keeps the stored ones.
    pub fn save(&self, mut cfg: DriveConfig, secrets: Option<Secrets>) -> Result<DriveConfig, String> {
        if cfg.id.is_empty() {
            cfg.id = uuid::Uuid::new_v4().to_string();
        }
        cfg.name = cfg.name.trim().to_string();
        let by_volume = (self.platform.info)().mount_style == "volume";
        if by_volume && cfg.mount_point.trim().is_empty() {
            cfg.mount_point = cfg.name.clone();
        }
        cfg.validate().map_err(|(f, m)| format!("{f}: {m}"))?;
        if let Some(s) = secrets {
            self.platform.secrets.set(&secret_key(&cfg.id, "password"), &s.password)?;
            self.platform.secrets.set(&secret_key(&cfg.id, "passphrase"), &s.passphrase)?;
        }
        {
            let mut g = self.configs.lock().unwrap();
            match g.iter_mut().find(|c| c.id == cfg.id) {
                Some(c) => *c = cfg.clone(),
                None => g.push(cfg.clone()),
            }
            self.store.save_drives(&g).map_err(|e| e.to_string())?;
        }
        self.changed();
        Ok(cfg)
    }

    pub async fn delete(&self, id: &str) -> Result<(), String> {
        self.disconnect(id).await?;
        {
            let mut g = self.configs.lock().unwrap();
            g.retain(|c| c.id != id);
            self.store.save_drives(&g).map_err(|e| e.to_string())?;
        }
        self.platform.secrets.delete(&secret_key(id, "password"));
        self.platform.secrets.delete(&secret_key(id, "passphrase"));
        self.states.lock().unwrap().remove(id);
        self.changed();
        Ok(())
    }

    pub async fn connect(&self, id: &str) -> TestResult {
        let t = std::time::Instant::now();
        let Some(cfg) = self.config(id) else {
            return TestResult::from_error(&Error::config("unknown drive"), t.elapsed());
        };
        if self.active.lock().await.contains_key(id) {
            return TestResult { ok: true, kind: None, message: "already connected".into(), fingerprint: None, entries: None, elapsed_ms: 0 };
        }
        self.set_state(id, State::Connecting, None);
        let secrets = self.secrets(id);
        // macOS: volume name (the drive's name if empty). Windows: "Z:" or "" (= pick automatically).
        let by_volume = (self.platform.info)().mount_style == "volume";
        let volume = if by_volume && cfg.mount_point.trim().is_empty() { cfg.name.clone() } else { cfg.mount_point.trim().to_string() };
        let server_name = if by_volume { volume.clone() } else { cfg.name.clone() };
        let r = async {
            let drive = flowdrive_core::start_drive(&cfg, &secrets, self.cache_mb.load(Ordering::Relaxed), &server_name, Arc::new(Sink(self.app.clone()))).await?;
            let mount = self
                .platform
                .mounter
                .mount(MountRequest { mount_point: &volume, label: &cfg.name, fs: drive.fs.clone(), server: &drive.server, read_only: cfg.read_only })
                .await
                .map_err(|m| Error::new(ErrorKind::Other, format!("mount: {m}")))?;
            Ok::<_, Error>(Active { drive, mount })
        }
        .await;
        match r {
            Ok(a) => {
                log::info!("connected {} at {}", cfg.name, a.mount.location);
                self.snapshot.lock().unwrap().insert(id.to_string(), (a.mount.location.clone(), a.drive.fs.clone()));
                self.active.lock().await.insert(id.to_string(), a);
                self.set_state(id, State::Connected, None);
                TestResult { ok: true, kind: None, message: "ok".into(), fingerprint: None, entries: None, elapsed_ms: t.elapsed().as_millis() as u64 }
            }
            Err(e) => {
                log::warn!("connect {} failed: {e}", cfg.name);
                let tr = TestResult::from_error(&e, t.elapsed());
                self.set_state(id, State::Error, Some(tr.clone()));
                tr
            }
        }
    }

    pub async fn disconnect(&self, id: &str) -> Result<(), String> {
        let Some(mut a) = self.active.lock().await.remove(id) else {
            self.states.lock().unwrap().insert(id.to_string(), (State::Disconnected, None));
            self.changed();
            return Ok(());
        };
        self.set_state(id, State::Disconnecting, None);
        let r = self.platform.mounter.unmount(&a.mount).await;
        // Let the background queue deliver what was saved before the eject.
        for _ in 0..3000 {
            if a.drive.fs.pending_uploads() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        a.drive.server.stop();
        self.snapshot.lock().unwrap().remove(id);
        self.set_state(id, State::Disconnected, None);
        r
    }

    pub async fn disconnect_all(&self) {
        let ids: Vec<String> = self.active.lock().await.keys().cloned().collect();
        for id in ids {
            let _ = self.disconnect(&id).await;
        }
    }

    // ---- Files page: browse, upload from / download to this PC ----

    fn fs(&self, id: &str) -> Result<Arc<DriveFs>, String> {
        self.snapshot.lock().unwrap().get(id).map(|(_, fs)| fs.clone()).ok_or_else(|| "not connected".to_string())
    }

    /// Folder listing, folders first, then by name.
    pub async fn browse(&self, id: &str, dir: &str) -> Result<Vec<FileEntry>, String> {
        let fs = self.fs(id)?;
        let mut v: Vec<FileEntry> = fs
            .list(dir)
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|e| !path::is_local_only(&path::join(dir, &e.name)))
            .map(|e| FileEntry {
                modified: e.modified.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
                name: e.name,
                is_dir: e.is_dir,
                size: e.size,
            })
            .collect();
        v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(v)
    }

    pub async fn make_dir(&self, id: &str, p: &str) -> Result<(), String> {
        self.fs(id)?.mkdir(p).await.map_err(|e| e.to_string())
    }

    /// Delete a file, or a folder with everything in it.
    pub async fn remove(&self, id: &str, p: &str) -> Result<(), String> {
        let fs = self.fs(id)?;
        let e = fs.stat(p).await.map_err(|e| e.to_string())?;
        if !e.is_dir {
            return fs.remove_file(p).await.map_err(|e| e.to_string());
        }
        // Collect folders breadth-first (deleting files on the way), then remove deepest first.
        let mut dirs = vec![path::normalize(p)];
        let mut i = 0;
        while i < dirs.len() {
            let d = dirs[i].clone();
            for c in fs.list(&d).await.map_err(|e| e.to_string())? {
                let cp = path::join(&d, &c.name);
                if c.is_dir {
                    dirs.push(cp);
                } else {
                    fs.remove_file(&cp).await.map_err(|e| e.to_string())?;
                }
            }
            i += 1;
        }
        for d in dirs.iter().rev() {
            fs.remove_dir(d).await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Upload files and folders from this PC into `dir`, in the background.
    /// Each file goes through the drive's upload queue (shown in transfers).
    pub fn upload(&self, id: &str, dir: &str, locals: Vec<String>) -> Result<(), String> {
        let fs = self.fs(id)?;
        if fs.read_only() {
            return Err("read-only drive".into());
        }
        let dir = path::normalize(dir);
        tokio::spawn(async move {
            let mut work: Vec<(PathBuf, String)> = locals
                .into_iter()
                .map(PathBuf::from)
                .filter_map(|l| {
                    let name = l.file_name()?.to_string_lossy().into_owned();
                    Some((l, path::join(&dir, &name)))
                })
                .collect();
            while let Some((local, remote)) = work.pop() {
                let r = if local.is_dir() {
                    match fs.mkdir(&remote).await {
                        Err(e) if e.kind != ErrorKind::Exists => Err(e.to_string()),
                        _ => match std::fs::read_dir(&local) {
                            Ok(rd) => {
                                for c in rd.flatten() {
                                    let name = c.file_name().to_string_lossy().into_owned();
                                    work.push((c.path(), path::join(&remote, &name)));
                                }
                                Ok(())
                            }
                            Err(e) => Err(e.to_string()),
                        },
                    }
                } else {
                    fs.upload_from(&local, &remote).await.map_err(|e| e.to_string())
                };
                if let Err(e) = r {
                    log::warn!("upload {} -> {remote}: {e}", local.display());
                }
            }
        });
        Ok(())
    }

    /// Download files and folders into `dest` on this PC, in the background.
    /// Existing local files are kept: the new one gets " (1)" etc.
    pub fn download(&self, id: &str, paths: Vec<String>, dest: String) -> Result<(), String> {
        let fs = self.fs(id)?;
        let dest = PathBuf::from(dest);
        if !dest.is_dir() {
            return Err(format!("not a folder: {}", dest.display()));
        }
        tokio::spawn(async move {
            let mut work: Vec<(String, PathBuf)> = paths.into_iter().map(|p| (path::normalize(&p), dest.clone())).collect();
            while let Some((remote, into)) = work.pop() {
                let name = path::file_name(&remote);
                let r = match fs.stat(&remote).await {
                    Ok(e) if e.is_dir => {
                        let local = unique_local(&into, &name);
                        match std::fs::create_dir_all(&local) {
                            Ok(()) => match fs.list(&remote).await {
                                Ok(list) => {
                                    for c in list {
                                        work.push((path::join(&remote, &c.name), local.clone()));
                                    }
                                    Ok(())
                                }
                                Err(e) => Err(e.to_string()),
                            },
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(_) => fs.download_to(&remote, &unique_local(&into, &name)).await.map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                if let Err(e) = r {
                    log::warn!("download {remote}: {e}");
                }
            }
        });
        Ok(())
    }

    // ---- SSH console ----

    /// A saved drive plus what the user typed at the console prompt (or, with
    /// no drive, a direct `ssh user@host`): connect from the base config with
    /// these replaced.
    fn shell_config(&self, t: &ShellTarget) -> Result<(DriveConfig, Secrets), String> {
        let (mut cfg, mut sec) = match &t.drive_id {
            Some(id) => (self.config(id).ok_or("unknown drive")?, self.secrets(id)),
            None => (
                DriveConfig { kind: flowdrive_core::config::DriveKind::Sftp, ..Default::default() },
                Secrets::default(),
            ),
        };
        if cfg.kind != flowdrive_core::config::DriveKind::Sftp {
            return Err("the console needs an SFTP (SSH) drive".into());
        }
        if let Some(h) = t.host.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
            if h != cfg.host.trim() {
                cfg.host_key_sha256 = None; // another server: its key must be confirmed
            }
            cfg.host = h.to_string();
        }
        if let Some(p) = t.port {
            if Some(p) != cfg.port {
                cfg.host_key_sha256 = None;
            }
            cfg.port = Some(p);
        }
        if let Some(u) = t.username.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            cfg.username = u.to_string();
        }
        if let Some(k) = t.key_path.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            cfg.key_path = k.to_string();
            cfg.sftp_auth = flowdrive_core::config::SftpAuth::Key;
        }
        if let Some(p) = &t.password {
            sec.password = p.clone();
        }
        if let Some(p) = &t.passphrase {
            sec.passphrase = p.clone();
        }
        if let Some(fp) = &t.trust_fingerprint {
            cfg.host_key_sha256 = Some(fp.clone());
        }
        if cfg.name.trim().is_empty() {
            cfg.name = format!("{}@{}", cfg.username, cfg.host);
        }
        Ok((cfg, sec))
    }

    /// Remember a login that worked at the console: update the drive, or add
    /// a new SFTP drive for a direct `ssh user@host`.
    pub fn shell_save(&self, t: &ShellTarget) -> Result<DriveConfig, String> {
        let (cfg, sec) = self.shell_config(t)?;
        self.save(cfg, Some(sec))
    }

    /// Start a shell; output arrives as `ssh-data` {sid, data: base64},
    /// the end as `ssh-exit` {sid, code}. Errors keep their kind and the
    /// server fingerprint so the console can ask again.
    pub async fn shell_open(self: &Arc<Self>, target: &ShellTarget, cols: u32, rows: u32) -> Result<u64, TestResult> {
        let started = std::time::Instant::now();
        let (cfg, secrets) = self.shell_config(target).map_err(|m| TestResult::from_error(&Error::config(m), started.elapsed()))?;
        let sid = self.next_shell.fetch_add(1, Ordering::SeqCst);
        let app = self.app.clone();
        let me = Arc::downgrade(self);
        let shell = Shell::open(&cfg, &secrets, cols, rows, move |ev| match ev {
            ShellEvent::Data(b) => {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.encode(b);
                app.emit("ssh-data", serde_json::json!({ "sid": sid, "data": data }));
            }
            ShellEvent::Exit(code) => {
                app.emit("ssh-exit", serde_json::json!({ "sid": sid, "code": code }));
                if let Some(d) = me.upgrade() {
                    d.shells.lock().unwrap().remove(&sid);
                }
            }
        })
        .await
        .map_err(|e| TestResult::from_error(&e, started.elapsed()))?;
        self.shells.lock().unwrap().insert(sid, shell);
        Ok(sid)
    }

    pub fn shell_write(&self, sid: u64, data: &str) -> Result<(), String> {
        self.shells.lock().unwrap().get(&sid).ok_or("console closed")?.write(data.as_bytes().to_vec());
        Ok(())
    }

    pub fn shell_resize(&self, sid: u64, cols: u32, rows: u32) {
        if let Some(s) = self.shells.lock().unwrap().get(&sid) {
            s.resize(cols, rows);
        }
    }

    pub fn shell_close(&self, sid: u64) {
        // Dropping the session closes it.
        self.shells.lock().unwrap().remove(&sid);
    }

    pub fn location(&self, id: &str) -> Option<String> {
        self.snapshot.lock().unwrap().get(id).map(|(l, _)| l.clone())
    }

    pub async fn auto_mount(&self) {
        for c in self.configs().into_iter().filter(|c| c.auto_mount) {
            let _ = self.connect(&c.id).await;
        }
    }

    /// Notice when the user ejects a volume in Finder / Explorer.
    pub async fn watch(&self) {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let gone: Vec<String> = {
                let g = self.active.lock().await;
                g.iter().filter(|(_, a)| !self.platform.mounter.is_mounted(&a.mount)).map(|(k, _)| k.clone()).collect()
            };
            for id in gone {
                log::info!("drive {id} was unmounted externally");
                let _ = self.disconnect(&id).await;
            }
            // Keep the pending-upload counters in the UI fresh.
            if !self.snapshot.lock().unwrap().is_empty() {
                self.app.emit("drives-tick", serde_json::Value::Null);
            }
        }
    }
}
