//! Drive lifecycle: configs on disk, secrets in the platform store, connected
//! drives (VFS + loopback server + OS mount).

use flowdrive_core::config::{ConfigStore, DriveConfig, Secrets};
use flowdrive_core::error::{Error, ErrorKind};
use flowdrive_core::vfs::{DriveStatus, EventSink, Transfer};
use flowdrive_core::{ActiveDrive, TestResult};
use flowdrive_platform::{secret_key, MountInfo, MountRequest, Platform};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
