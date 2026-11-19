//! Tray / menu-bar icon: open the window, connect or disconnect drives, quit.

use crate::drives::State as DState;
use crate::AppState;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime};

const TRAY_ID: &str = "main";

fn korean(app: &AppHandle) -> bool {
    let lang = app.state::<AppState>().settings.lock().unwrap().language.clone();
    match lang.as_str() {
        "ko" => true,
        "en" => false,
        _ => std::env::var("LANG").map(|l| l.starts_with("ko")).unwrap_or(true),
    }
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let ko = korean(app);
    let t = |k: &str, e: &str| if ko { k.to_string() } else { e.to_string() };
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(app, "open", t("FlowDrive 열기", "Open FlowDrive"), true, None::<&str>)?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let views = app.state::<AppState>().drives.list();
    if views.is_empty() {
        menu.append(&MenuItem::with_id(app, "none", t("드라이브 없음", "No drives"), false, None::<&str>)?)?;
    }
    for v in views {
        let on = v.state == DState::Connected;
        let busy = matches!(v.state, DState::Connecting | DState::Disconnecting);
        let label = if v.pending_uploads > 0 { format!("{} (↑{})", v.config.name, v.pending_uploads) } else { v.config.name.clone() };
        menu.append(&CheckMenuItem::with_id(app, format!("drive:{}", v.config.id), label, !busy, on, None::<&str>)?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "disconnect_all", t("모두 연결 해제", "Disconnect all"), true, None::<&str>)?)?;
    menu.append(&MenuItem::with_id(app, "quit", t("종료", "Quit"), true, None::<&str>)?)?;
    Ok(menu)
}

pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    // macOS: black template for the menu bar. Windows: colour icon (a template
    // would be invisible on a dark taskbar).
    #[cfg(windows)]
    let (icon, template) = (tauri::image::Image::from_bytes(include_bytes!("../icons/tray-windows.png"))?, false);
    #[cfg(not(windows))]
    let (icon, template) = (tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?, true);
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .icon_as_template(template)
        .tooltip("FlowDrive")
        .menu(&build_menu(app)?)
        // macOS: the menu opens on click. Windows: left click opens the window, right click the menu.
        .show_menu_on_left_click(cfg!(not(windows)))
        .on_menu_event(|app, e| {
            let id = e.id().as_ref().to_string();
            match id.as_str() {
                "open" => show_main(app),
                "quit" => crate::commands::begin_quit(app.clone()),
                "disconnect_all" => {
                    let d = app.state::<AppState>().drives.clone();
                    tauri::async_runtime::spawn(async move { d.disconnect_all().await });
                }
                s if s.starts_with("drive:") => {
                    let did = s.trim_start_matches("drive:").to_string();
                    let d = app.state::<AppState>().drives.clone();
                    tauri::async_runtime::spawn(async move {
                        let connected = d.list().iter().any(|v| v.config.id == did && v.state == DState::Connected);
                        if connected {
                            let _ = d.disconnect(&did).await;
                        } else {
                            let _ = d.connect(&did).await;
                        }
                    });
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } | TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                #[cfg(windows)]
                show_main(tray.app_handle());
                let _ = tray;
            }
        })
        .build(app)?;
    Ok(())
}

pub fn refresh(app: &AppHandle) {
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let (Some(tray), Ok(menu)) = (app2.tray_by_id(TRAY_ID), build_menu(&app2)) {
            let _ = tray.set_menu(Some(menu));
        }
    });
}
