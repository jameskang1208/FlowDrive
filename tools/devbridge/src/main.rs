//! Verification harness: serves `ui/dist` on http://127.0.0.1:<port>/ with a
//! small IPC shim (bridge.js) that forwards the UI's Tauri `invoke` calls to
//! the *real* drive manager over HTTP — real connection tests, Keychain,
//! `/Volumes` mounts and uploads. Only the Tauri window/tray are absent.
//!
//!   pnpm build && cargo run -p flowdrive-devbridge -- [port]

use flowdrive_app::drives::{Drives, Notifier};
use flowdrive_core::config::{ConfigStore, DriveConfig, Secrets, Settings};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const BRIDGE_JS: &str = include_str!("bridge.js");

#[derive(Default)]
struct Events {
    seq: u64,
    list: Vec<(u64, String, Value)>,
}

struct Poll(Arc<Mutex<Events>>);

impl Notifier for Poll {
    fn emit(&self, event: &str, payload: Value) {
        let mut g = self.0.lock().unwrap();
        g.seq += 1;
        let s = g.seq;
        // Only console output needs its payload (every chunk matters).
        let payload = if event.starts_with("ssh-") { payload } else { Value::Null };
        g.list.push((s, event.to_string(), payload));
        if g.list.len() > 2000 {
            g.list.drain(..1000);
        }
    }
}

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(4180);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dist = root.join("ui/dist");
    let data = std::env::temp_dir().join("flowdrive-devbridge");
    std::fs::create_dir_all(data.join("downloads")).unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let events = Arc::new(Mutex::new(Events::default()));
    let store = ConfigStore::new(&data);
    let settings = Mutex::new(store.load_settings());
    let platform = flowdrive_platform::current(&data, std::env::current_exe().unwrap());
    let drives = Drives::new(store, platform, Arc::new(Poll(events.clone())), 256);
    {
        let d = drives.clone();
        rt.spawn(async move { d.watch().await });
    }

    // Like the app: the install notice goes out at start, whatever the consent.
    // It only reaches a server when FLOWHUB_BASE_URL names one (see `hub`).
    rt.spawn(hub(&data).report_install_once());

    let server = tiny_http::Server::http(("127.0.0.1", port)).expect("bind");
    println!("FlowDrive dev bridge on http://127.0.0.1:{port}/  (data: {})", data.display());

    for mut req in server.incoming_requests() {
        let url = req.url().to_string();
        let path = url.split('?').next().unwrap_or("/").to_string();
        if let Some(cmd) = path.strip_prefix("/invoke/") {
            // fetch() percent-encodes the "|" of plugin commands ("plugin:dialog|open").
            let cmd = &cmd.replace("%7C", "|").replace("%7c", "|");
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let args: Value = serde_json::from_str(&body).unwrap_or(json!({}));
            let res = rt.block_on(dispatch(cmd, args, &drives, &settings, &data));
            let (code, out) = match res {
                Ok(v) => (200, v),
                Err(e) => (500, json!({ "error": e })),
            };
            let _ = req.respond(
                tiny_http::Response::from_string(out.to_string())
                    .with_status_code(code)
                    .with_header("Content-Type: application/json".parse::<tiny_http::Header>().unwrap()),
            );
            continue;
        }
        if path == "/events" {
            let since: u64 = url.split("since=").nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            let g = events.lock().unwrap();
            let list: Vec<Value> = g.list.iter().filter(|(s, _, _)| *s > since).map(|(s, e, p)| json!({"seq": s, "event": e, "payload": p})).collect();
            let _ = req.respond(tiny_http::Response::from_string(json!({"seq": g.seq, "events": list}).to_string()));
            continue;
        }
        if path == "/bridge.js" {
            let _ = req.respond(tiny_http::Response::from_string(BRIDGE_JS).with_header("Content-Type: text/javascript".parse::<tiny_http::Header>().unwrap()));
            continue;
        }
        let file = if path == "/" { dist.join("index.html") } else { dist.join(path.trim_start_matches('/')) };
        match std::fs::read(&file) {
            Ok(mut bytes) => {
                let ct = match file.extension().and_then(|e| e.to_str()) {
                    Some("html") => {
                        let html = String::from_utf8_lossy(&bytes).replace("<script type=\"module\"", "<script src=\"/bridge.js\"></script><script type=\"module\"");
                        bytes = html.into_bytes();
                        "text/html; charset=utf-8"
                    }
                    Some("js") => "text/javascript",
                    Some("css") => "text/css",
                    Some("png") => "image/png",
                    _ => "application/octet-stream",
                };
                let _ = req.respond(tiny_http::Response::from_data(bytes).with_header(format!("Content-Type: {ct}").parse::<tiny_http::Header>().unwrap()));
            }
            Err(_) => {
                let _ = req.respond(tiny_http::Response::from_string("not found").with_status_code(404));
            }
        }
    }
}

/// TCP port 9 (discard) on loopback: connection refused at once.
const NO_FLOWHUB: &str = "http://127.0.0.1:9";

fn hub(data: &std::path::Path) -> &'static flowdrive_core::flowhub::Hub {
    static HUB: std::sync::OnceLock<flowdrive_core::flowhub::Hub> = std::sync::OnceLock::new();
    // A developer's machine is not an install: this tool never talks to flowhub.im. Without
    // FLOWHUB_BASE_URL (a local fake server) the calls go to a port nothing listens on and fail
    // the way they do offline. Before, every fresh temp dir counted as a FlowDrive install and
    // each update check as a device in the version statistics.
    HUB.get_or_init(|| {
        let base = std::env::var("FLOWHUB_BASE_URL").unwrap_or_else(|_| NO_FLOWHUB.into());
        flowdrive_core::flowhub::Hub::with_base(data, env!("CARGO_PKG_VERSION"), flowdrive_core::flowhub::SLUG, &base)
    })
}

fn arg<T: serde::de::DeserializeOwned>(v: &Value, k: &str) -> Result<T, String> {
    serde_json::from_value(v.get(k).cloned().unwrap_or(Value::Null)).map_err(|e| format!("{k}: {e}"))
}

fn to<T: serde::Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// Mirrors src-tauri/src/commands.rs (same Drives calls).
async fn dispatch(cmd: &str, a: Value, d: &Arc<Drives>, settings: &Mutex<Settings>, data: &std::path::Path) -> Result<Value, String> {
    match cmd {
        "platform_info" => to((d.platform.info)()),
        "list_drives" => to(d.list()),
        "save_drive" => to(d.save(arg::<DriveConfig>(&a, "config")?, arg::<Option<Secrets>>(&a, "secrets")?)?),
        "delete_drive" => to(d.delete(&arg::<String>(&a, "id")?).await?),
        "test_connection" => {
            let c: DriveConfig = arg(&a, "config")?;
            let s = arg::<Option<Secrets>>(&a, "secrets")?.unwrap_or_else(|| d.secrets(&c.id));
            if let Err((f, m)) = c.validate() {
                return to(json!({"ok": false, "kind": "invalidConfig", "message": format!("{f}: {m}"), "fingerprint": null, "entries": null, "elapsedMs": 0}));
            }
            to(flowdrive_core::test_connection(&c, &s).await)
        }
        "connect_drive" => to(d.connect(&arg::<String>(&a, "id")?).await),
        "disconnect_drive" => to(d.disconnect(&arg::<String>(&a, "id")?).await?),
        "reveal_drive" => Ok(Value::Null),
        "list_transfers" => to(d.transfers()),
        "browse_dir" => to(d.browse(&arg::<String>(&a, "id")?, &arg::<String>(&a, "path")?).await?),
        "make_dir" => to(d.make_dir(&arg::<String>(&a, "id")?, &arg::<String>(&a, "path")?).await?),
        "remove_path" => to(d.remove(&arg::<String>(&a, "id")?, &arg::<String>(&a, "path")?).await?),
        "upload_paths" => to(d.upload(&arg::<String>(&a, "id")?, &arg::<String>(&a, "dir")?, arg(&a, "locals")?)?),
        "download_paths" => to(d.download(&arg::<String>(&a, "id")?, arg(&a, "paths")?, arg(&a, "dest")?)?),
        "default_download_dir" => to(data.join("downloads").to_string_lossy()),
        // Error = TestResult as a JSON string (the UI parses it).
        "ssh_open" => match d.shell_open(&arg(&a, "target")?, arg(&a, "cols")?, arg(&a, "rows")?).await {
            Ok(sid) => to(sid),
            Err(tr) => Err(serde_json::to_string(&tr).unwrap_or_default()),
        },
        "ssh_save" => to(d.shell_save(&arg(&a, "target")?)?),
        "ssh_write" => to(d.shell_write(arg(&a, "sid")?, &arg::<String>(&a, "data")?)?),
        "ssh_resize" => to(d.shell_resize(arg(&a, "sid")?, arg(&a, "cols")?, arg(&a, "rows")?)),
        "ssh_close" => to(d.shell_close(arg(&a, "sid")?)),
        "get_settings" => {
            let mut v = to(settings.lock().unwrap().clone())?;
            v["launchAtLoginActive"] = json!(settings.lock().unwrap().launch_at_login);
            v["version"] = json!(env!("CARGO_PKG_VERSION"));
            Ok(v)
        }
        "save_settings" => {
            // The bridge never installs a real login item.
            let s: Settings = arg(&a, "settings")?;
            d.set_cache_mb(s.cache_mb);
            ConfigStore::new(data).save_settings(&s).map_err(|e| e.to_string())?;
            *settings.lock().unwrap() = s;
            Ok(Value::Null)
        }
        "s3_presets" => to(flowdrive_core::s3preset::PRESETS),
        "secret_status" => {
            let s = d.secrets(&arg::<String>(&a, "id")?);
            to(json!({"hasPassword": !s.password.is_empty(), "hasPassphrase": !s.passphrase.is_empty()}))
        }
        // FlowHub: same core calls as the app, against the local fake FLOWHUB_BASE_URL names.
        // Without it they fail as if offline (see `hub`): this tool never reaches flowhub.im.
        "flowhub_status" => to(hub(data).status()),
        "flowhub_set_consent" => {
            hub(data).set_consent(arg(&a, "on")?);
            to(hub(data).status())
        }
        "flowhub_startup" => to(hub(data).check(false).await),
        "flowhub_check" => to(hub(data).check(true).await),
        "flowhub_skip" => to(hub(data).skip_version(&arg::<String>(&a, "version")?)),
        // No browser hand-off from the harness; just say whether the app would open it.
        "flowhub_open" => {
            if flowdrive_core::flowhub::is_release_url(&arg::<String>(&a, "url")?) { Ok(Value::Null) } else { Err("not a FlowHub page".into()) }
        }
        "quit_app" => {
            d.disconnect_all().await;
            Ok(Value::Null)
        }
        // No native dialog in a browser: answer with <data>/pick.json if present
        // (a path or list of paths, written by whoever drives the test).
        "plugin:dialog|open" => Ok(std::fs::read_to_string(data.join("pick.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)),
        other => Err(format!("unknown command {other}")),
    }
}
