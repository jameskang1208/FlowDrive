use crate::AppState;
use flowdrive_core::config::{DriveConfig, Secrets, Settings};
use flowdrive_core::flowhub::{CheckResult, HubStatus};
use flowdrive_core::s3preset::{S3Preset, PRESETS};
use flowdrive_core::vfs::Transfer;
use flowdrive_core::TestResult;
use flowdrive_platform::PlatformInfo;
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager, State};

type R<T> = Result<T, String>;

#[tauri::command]
pub fn platform_info(st: State<'_, AppState>) -> PlatformInfo {
    (st.drives.platform.info)()
}

#[tauri::command]
pub fn list_drives(st: State<'_, AppState>) -> Vec<crate::drives::DriveView> {
    st.drives.list()
}

#[tauri::command]
pub fn save_drive(st: State<'_, AppState>, config: DriveConfig, secrets: Option<Secrets>) -> R<DriveConfig> {
    st.drives.save(config, secrets)
}

#[tauri::command]
pub async fn delete_drive(st: State<'_, AppState>, id: String) -> R<()> {
    st.drives.delete(&id).await
}

/// `secrets == None` with an existing id uses the stored secrets.
#[tauri::command]
pub async fn test_connection(st: State<'_, AppState>, config: DriveConfig, secrets: Option<Secrets>) -> R<TestResult> {
    let s = match secrets {
        Some(s) => s,
        None => st.drives.secrets(&config.id),
    };
    if let Err((f, m)) = config.validate() {
        return Ok(TestResult {
            ok: false,
            kind: Some(flowdrive_core::error::ErrorKind::InvalidConfig),
            message: format!("{f}: {m}"),
            fingerprint: None,
            entries: None,
            elapsed_ms: 0,
        });
    }
    Ok(flowdrive_core::test_connection(&config, &s).await)
}

#[tauri::command]
pub async fn connect_drive(st: State<'_, AppState>, id: String) -> R<TestResult> {
    let d = st.drives.clone();
    Ok(d.connect(&id).await)
}

#[tauri::command]
pub async fn disconnect_drive(st: State<'_, AppState>, id: String) -> R<()> {
    let d = st.drives.clone();
    d.disconnect(&id).await
}

#[tauri::command]
pub fn reveal_drive(st: State<'_, AppState>, id: String) -> R<()> {
    let loc = st.drives.location(&id).ok_or("not connected")?;
    (st.drives.platform.reveal)(std::path::Path::new(&loc));
    Ok(())
}

#[tauri::command]
pub fn list_transfers(st: State<'_, AppState>) -> Vec<Transfer> {
    st.drives.transfers()
}

// Files page. Async so the background upload/download tasks have a runtime.

#[tauri::command]
pub async fn browse_dir(st: State<'_, AppState>, id: String, path: String) -> R<Vec<crate::drives::FileEntry>> {
    st.drives.browse(&id, &path).await
}

#[tauri::command]
pub async fn make_dir(st: State<'_, AppState>, id: String, path: String) -> R<()> {
    st.drives.make_dir(&id, &path).await
}

#[tauri::command]
pub async fn remove_path(st: State<'_, AppState>, id: String, path: String) -> R<()> {
    st.drives.remove(&id, &path).await
}

#[tauri::command]
pub async fn upload_paths(st: State<'_, AppState>, id: String, dir: String, locals: Vec<String>) -> R<()> {
    st.drives.upload(&id, &dir, locals)
}

#[tauri::command]
pub async fn download_paths(st: State<'_, AppState>, id: String, paths: Vec<String>, dest: String) -> R<()> {
    st.drives.download(&id, paths, dest)
}

#[tauri::command]
pub fn default_download_dir(app: AppHandle) -> Option<String> {
    app.path().download_dir().ok().map(|p| p.to_string_lossy().into_owned())
}

// SSH console.

/// Errors come back as a TestResult ({kind, message, fingerprint}) so the
/// console can ask for the password / host-key approval again.
#[tauri::command]
pub async fn ssh_open(st: State<'_, AppState>, target: crate::drives::ShellTarget, cols: u32, rows: u32) -> Result<u64, TestResult> {
    let d = st.drives.clone();
    d.shell_open(&target, cols, rows).await
}

#[tauri::command]
pub fn ssh_save(st: State<'_, AppState>, target: crate::drives::ShellTarget) -> R<DriveConfig> {
    st.drives.shell_save(&target)
}

#[tauri::command]
pub fn ssh_write(st: State<'_, AppState>, sid: u64, data: String) -> R<()> {
    st.drives.shell_write(sid, &data)
}

#[tauri::command]
pub fn ssh_resize(st: State<'_, AppState>, sid: u64, cols: u32, rows: u32) {
    st.drives.shell_resize(sid, cols, rows)
}

#[tauri::command]
pub fn ssh_close(st: State<'_, AppState>, sid: u64) {
    st.drives.shell_close(sid)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    /// Actual OS state (may differ if the user removed the login item).
    launch_at_login_active: bool,
    version: &'static str,
}

#[tauri::command]
pub fn get_settings(st: State<'_, AppState>) -> SettingsView {
    let s = st.settings.lock().unwrap().clone();
    SettingsView { settings: s, launch_at_login_active: st.drives.platform.autostart.is_enabled(), version: env!("CARGO_PKG_VERSION") }
}

#[tauri::command]
pub fn save_settings(app: AppHandle, st: State<'_, AppState>, settings: Settings) -> R<()> {
    st.drives.platform.autostart.set_enabled(settings.launch_at_login)?;
    st.drives.set_cache_mb(settings.cache_mb);
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    flowdrive_core::config::ConfigStore::new(dir).save_settings(&settings).map_err(|e| e.to_string())?;
    *st.settings.lock().unwrap() = settings;
    crate::tray::refresh(&app);
    Ok(())
}

#[tauri::command]
pub fn s3_presets() -> &'static [S3Preset] {
    PRESETS
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretStatus {
    has_password: bool,
    has_passphrase: bool,
}

#[tauri::command]
pub fn secret_status(st: State<'_, AppState>, id: String) -> SecretStatus {
    let s = st.drives.secrets(&id);
    SecretStatus { has_password: !s.password.is_empty(), has_passphrase: !s.passphrase.is_empty() }
}

// ---- FlowHub: install notice + update check (flowdrive_core::flowhub) ----

#[tauri::command]
pub fn flowhub_status(st: State<'_, AppState>) -> HubStatus {
    st.hub.status()
}

#[tauri::command]
pub fn flowhub_set_consent(st: State<'_, AppState>, on: bool) -> HubStatus {
    st.hub.set_consent(on);
    st.hub.status()
}

/// Once per app start, after the user has answered the question: the automatic
/// update check. Does nothing unless the user agreed. (The install notice is
/// sent from `run()` at start, independent of this.)
#[tauri::command]
pub async fn flowhub_startup(st: State<'_, AppState>) -> R<CheckResult> {
    let hub = st.hub.clone();
    Ok(hub.check(false).await)
}

/// "Check for updates" pressed by the user.
#[tauri::command]
pub async fn flowhub_check(st: State<'_, AppState>) -> R<CheckResult> {
    let hub = st.hub.clone();
    Ok(hub.check(true).await)
}

#[tauri::command]
pub fn flowhub_skip(st: State<'_, AppState>, version: String) {
    st.hub.skip_version(&version);
}

/// Open the FlowHub page of a release in the default browser. The app never
/// downloads or runs an installer itself.
#[tauri::command]
pub fn flowhub_open(url: String) -> R<()> {
    if !flowdrive_core::flowhub::is_release_url(&url) {
        return Err("not a FlowHub page".into());
    }
    open_in_browser(&url)
}

/// Pages named in Settings > About (fixed list: the UI cannot open arbitrary URLs).
#[tauri::command]
pub fn open_project_page(page: String) -> R<()> {
    match page.as_str() {
        "source" => open_in_browser("https://github.com/jameskang1208/FlowDrive"),
        "winfsp" => open_in_browser("https://github.com/winfsp/winfsp"),
        _ => Err("unknown page".into()),
    }
}

fn open_in_browser(url: &str) -> R<()> {
    #[cfg(target_os = "macos")]
    let spawned = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let spawned = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let spawned = std::process::Command::new("xdg-open").arg(url).spawn();
    spawned.map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    begin_quit(app);
}

/// Unmount everything, let pending uploads finish, then exit.
pub fn begin_quit(app: AppHandle) {
    let st = app.state::<AppState>();
    if st.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    let drives = st.drives.clone();
    tauri::async_runtime::spawn(async move {
        drives.disconnect_all().await;
        app.exit(0);
    });
}
