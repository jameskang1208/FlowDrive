//! End-to-end check on macOS: connect a test server, mount it as a volume,
//! use it through the real file system with shell tools, then unmount.
//!
//!   docker compose -f tools/testserver/docker-compose.yml up -d
//!   cargo run -p flowdrive-platform --example mount_e2e -- <sftp|webdav|ftp|s3> [--hold SECONDS]

use flowdrive_core::config::{DriveConfig, DriveKind, ProxyMode, Secrets};
use flowdrive_core::vfs::NoEvents;
use flowdrive_platform::MountRequest;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

fn sh(cmd: &str) -> (bool, String) {
    let o = Command::new("/bin/sh").arg("-c").arg(cmd).output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let kind = args.get(1).map(String::as_str).unwrap_or("sftp");
    let hold: u64 = args.iter().position(|a| a == "--hold").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut s = Secrets { password: "test".into(), passphrase: String::new() };
    let mut cfg = DriveConfig { id: format!("e2e-{kind}"), name: format!("E2E {kind}"), proxy: ProxyMode::None, username: "test".into(), host: "127.0.0.1".into(), ..Default::default() };
    match kind {
        "sftp" => {
            cfg.kind = DriveKind::Sftp;
            cfg.port = Some(24022);
            let r = flowdrive_core::test_connection(&cfg, &s).await;
            cfg.host_key_sha256 = r.fingerprint;
        }
        "webdav" => {
            cfg.kind = DriveKind::Webdav;
            cfg.url = "http://127.0.0.1:24080/".into();
        }
        "ftp" => {
            cfg.kind = DriveKind::Ftp;
            cfg.port = Some(24021);
        }
        _ => {
            cfg.kind = DriveKind::S3;
            cfg.endpoint = "http://127.0.0.1:24900".into();
            cfg.bucket = "bucket".into();
            cfg.path_style = true;
            cfg.username = "testkey".into();
            s.password = "testsecret".into();
        }
    }
    let volume = format!("FlowDrive E2E {}", kind.to_uppercase());
    let app_data = std::env::temp_dir().join("flowdrive-e2e");
    let platform = flowdrive_platform::current(&app_data, std::env::current_exe().unwrap());

    let drive = flowdrive_core::start_drive(&cfg, &s, 64, &volume, Arc::new(NoEvents)).await.expect("start drive");
    println!("server: {}", drive.server.url());
    let info = platform
        .mounter
        .mount(MountRequest { mount_point: &volume, label: &volume, fs: drive.fs.clone(), server: &drive.server, read_only: false })
        .await
        .expect("mount");
    println!("mounted at: {}", info.location);
    let m = info.location.clone();
    let q = |p: &str| format!("'{}/{}'", m, p);

    let mut failures = 0;
    let mut check = |name: &str, cond: bool, detail: String| {
        println!("{} {name}{}", if cond { "PASS" } else { "FAIL" }, if cond { String::new() } else { format!(" — {detail}") });
        if !cond {
            failures += 1;
        }
    };

    let _ = sh(&format!("rm -rf {}", q("e2e")));
    let (ok, out) = sh(&format!("mkdir {}", q("e2e")));
    check("mkdir", ok, out);
    let (ok, out) = sh(&format!("printf 'hello 한글' > {}", q("e2e/hello.txt")));
    check("write file", ok, out);
    let (ok, out) = sh(&format!("cat {}", q("e2e/hello.txt")));
    check("read back", ok && out == "hello 한글", out);
    let (ok, out) = sh(&format!("dd if=/dev/urandom of=/tmp/fd-e2e.bin bs=1m count=5 2>/dev/null && cp /tmp/fd-e2e.bin {} && cmp /tmp/fd-e2e.bin {}", q("e2e/big.bin"), q("e2e/big.bin")));
    check("copy 5 MiB + compare", ok, out);
    let (ok, out) = sh(&format!("mv {} {}", q("e2e/hello.txt"), q("e2e/renamed 파일.txt")));
    check("rename (server side)", ok, out);
    let (ok, out) = sh(&format!("ls {}", q("e2e")));
    check("list", ok && out.contains("renamed 파일.txt") && out.contains("big.bin") && !out.contains("hello.txt"), out);
    let (ok, out) = sh(&format!("tail -c 100 {} | wc -c", q("e2e/big.bin")));
    check("partial read (tail)", ok && out.trim() == "100", out);

    // Wait for the background upload queue, then look at the server directly.
    for _ in 0..100 {
        if drive.fs.pending_uploads() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let b = flowdrive_core::backend::create(&cfg, &s).unwrap();
    let names: Vec<String> = b.list("/e2e").await.map(|v| v.into_iter().map(|e| e.name).collect()).unwrap_or_default();
    check("server has files (NFC names, no ._ junk)", names.contains(&"renamed 파일.txt".to_string()) && names.contains(&"big.bin".to_string()) && !names.iter().any(|n| n.starts_with("._")), format!("{names:?}"));
    let size = b.stat("/e2e/big.bin").await.map(|e| e.size).unwrap_or(0);
    check("server size", size == 5 * 1024 * 1024, size.to_string());

    if hold > 0 {
        println!("holding mount for {hold}s …");
        tokio::time::sleep(Duration::from_secs(hold)).await;
    }

    let (ok, out) = sh(&format!("rm -rf {}", q("e2e")));
    check("delete tree", ok, out);
    platform.mounter.unmount(&info).await.expect("unmount");
    check("unmounted", !platform.mounter.is_mounted(&info), String::new());
    println!("{}", if failures == 0 { "ALL PASS" } else { "SOME FAILED" });
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
