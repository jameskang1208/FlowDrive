//! App shell: wires the OS-independent core and the platform layer to the UI.
//! Nothing in here is OS-specific — that lives in `flowdrive-platform`.

mod commands;
pub mod drives;
mod tray;

use drives::Drives;
use flowdrive_core::config::{ConfigStore, Settings};
use flowdrive_core::flowhub::Hub;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, WindowEvent};

/// Drive events → Tauri events (+ tray menu refresh).
struct TauriNotifier(tauri::AppHandle);

impl drives::Notifier for TauriNotifier {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        let _ = self.0.emit(event, payload);
        if event == "drives-changed" {
            tray::refresh(&self.0);
        }
    }
}

pub struct AppState {
    pub drives: Arc<Drives>,
    /// FlowHub: install notice (always, once) + update check (only after the user agreed).
    pub hub: Arc<Hub>,
    pub settings: Mutex<Settings>,
    pub quitting: std::sync::atomic::AtomicBool,
}

pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,russh=warn,dav_server=warn")).init();
    let autostart = std::env::args().any(|a| a == "--autostart");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let data = app.path().app_config_dir().expect("config dir");
            std::fs::create_dir_all(&data).ok();
            let store = ConfigStore::new(&data);
            let settings = store.load_settings();
            let exe = std::env::current_exe().unwrap_or_default();
            let platform = flowdrive_platform::current(&data, exe);
            let drives = Drives::new(store, platform, std::sync::Arc::new(TauriNotifier(app.handle().clone())), settings.cache_mb);
            let hub = Arc::new(Hub::new(&data, env!("CARGO_PKG_VERSION")));
            // Every install reports itself once, window or not (also when started at login).
            let h = hub.clone();
            tauri::async_runtime::spawn(async move {
                h.report_install_once().await;
            });
            app.manage(AppState { drives: drives.clone(), hub, settings: Mutex::new(settings), quitting: false.into() });

            tray::create(app.handle())?;
            #[cfg(target_os = "macos")]
            if autostart {
                // Started at login: live in the menu bar only.
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }
            if autostart {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }
            let d = drives.clone();
            tauri::async_runtime::spawn(async move {
                d.auto_mount().await;
                d.watch().await;
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let st = app.state::<AppState>();
                let to_tray = st.settings.lock().unwrap().close_to_tray;
                if to_tray && !st.quitting.load(std::sync::atomic::Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                    #[cfg(target_os = "macos")]
                    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::platform_info,
            commands::list_drives,
            commands::save_drive,
            commands::delete_drive,
            commands::test_connection,
            commands::connect_drive,
            commands::disconnect_drive,
            commands::reveal_drive,
            commands::list_transfers,
            commands::browse_dir,
            commands::make_dir,
            commands::remove_path,
            commands::upload_paths,
            commands::download_paths,
            commands::default_download_dir,
            commands::ssh_open,
            commands::ssh_save,
            commands::ssh_write,
            commands::ssh_resize,
            commands::ssh_close,
            commands::get_settings,
            commands::save_settings,
            commands::s3_presets,
            commands::secret_status,
            commands::flowhub_status,
            commands::flowhub_set_consent,
            commands::flowhub_startup,
            commands::flowhub_check,
            commands::flowhub_skip,
            commands::flowhub_open,
            commands::open_project_page,
            commands::quit_app,
        ])
        .build(tauri::generate_context!())
        .expect("error while building FlowDrive")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = &event {
                let st = app.state::<AppState>();
                // Unmount cleanly (and finish uploads) before the process ends.
                if code.is_none() && !st.quitting.load(std::sync::atomic::Ordering::SeqCst) {
                    api.prevent_exit();
                    commands::begin_quit(app.clone());
                }
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                tray::show_main(app);
            }
        });
}
