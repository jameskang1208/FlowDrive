//! End-to-end check on Windows: connect a test server, mount it on a drive
//! letter through WinFsp, use it with plain `std::fs`, then unmount.
//!
//!   docker compose -f tools/testserver/docker-compose.yml up -d
//!   cargo run -p flowdrive-platform --example mount_e2e_win -- <sftp|webdav|ftp|s3> [--letter Y:] [--hold SECONDS]

#[cfg(not(windows))]
fn main() {
    eprintln!("mount_e2e_win runs on Windows only (use mount_e2e on macOS)");
}

#[cfg(windows)]
fn main() {
    use flowdrive_core::config::{DriveConfig, DriveKind, ProxyMode, Secrets};
    use flowdrive_core::vfs::NoEvents;
    use flowdrive_platform::MountRequest;
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::Arc;
    use std::time::Duration;

    let args: Vec<String> = std::env::args().collect();
    let kind = args.get(1).map(String::as_str).unwrap_or("sftp").to_string();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let hold: u64 = opt("--hold").and_then(|s| s.parse().ok()).unwrap_or(0);
    let letter = opt("--letter").unwrap_or_default();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let _enter = rt.enter();

    let mut s = Secrets { password: "test".into(), passphrase: String::new() };
    let mut cfg = DriveConfig { id: format!("e2e-{kind}"), name: format!("E2E {kind}"), proxy: ProxyMode::None, username: "test".into(), host: "127.0.0.1".into(), ..Default::default() };
    match kind.as_str() {
        "sftp" => {
            cfg.kind = DriveKind::Sftp;
            cfg.port = Some(24022);
            let r = rt.block_on(flowdrive_core::test_connection(&cfg, &s));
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
    let label = format!("FlowDrive E2E {}", kind.to_uppercase());
    let app_data = std::env::temp_dir().join("flowdrive-e2e");
    let platform = flowdrive_platform::current(&app_data, std::env::current_exe().unwrap());

    let drive = rt.block_on(flowdrive_core::start_drive(&cfg, &s, 64, &label, Arc::new(NoEvents))).expect("start drive");
    let info = rt
        .block_on(platform.mounter.mount(MountRequest { mount_point: &letter, label: &label, fs: drive.fs.clone(), server: &drive.server, read_only: false }))
        .expect("mount");
    println!("mounted at: {}", info.location);
    let root = std::path::PathBuf::from(&info.location);
    let p = |rel: &str| root.join(rel);

    let mut failures = 0;
    let mut check = |name: &str, cond: bool, detail: String| {
        println!("{} {name}{}", if cond { "PASS" } else { "FAIL" }, if cond { String::new() } else { format!(" — {detail}") });
        if !cond {
            failures += 1;
        }
    };
    let err = |e: std::io::Error| e.to_string();

    // All file-system calls below run on this (non-runtime) thread, like Explorer would.
    let _ = std::fs::remove_dir_all(p("e2e"));
    let r = std::fs::create_dir(p("e2e"));
    check("mkdir", r.is_ok(), format!("{r:?}"));

    let r = std::fs::write(p("e2e\\hello.txt"), "hello 한글");
    check("write file", r.is_ok(), format!("{r:?}"));
    let r = std::fs::read_to_string(p("e2e\\hello.txt"));
    check("read back", r.as_deref().ok() == Some("hello 한글"), format!("{r:?}"));

    // 5 MiB pseudo-random file: copy in, compare bytes.
    let mut big = vec![0u8; 5 * 1024 * 1024];
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for b in big.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = x as u8;
    }
    let local = std::env::temp_dir().join("fd-e2e.bin");
    std::fs::write(&local, &big).unwrap();
    let r = std::fs::copy(&local, p("e2e\\big.bin"));
    check("copy 5 MiB", r.as_ref().ok() == Some(&(big.len() as u64)), format!("{r:?}"));
    let r = std::fs::read(p("e2e\\big.bin"));
    check("compare 5 MiB", r.as_ref().map(|v| v == &big).unwrap_or(false), r.map(|v| v.len().to_string()).unwrap_or_else(err));

    let r = std::fs::rename(p("e2e\\hello.txt"), p("e2e\\한글 문서 1.txt"));
    check("rename (server side)", r.is_ok(), format!("{r:?}"));
    let names: Vec<String> = std::fs::read_dir(p("e2e")).map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    check("list", names.contains(&"한글 문서 1.txt".to_string()) && names.contains(&"big.bin".to_string()) && !names.contains(&"hello.txt".to_string()), format!("{names:?}"));

    // Range read: the last 1 KiB.
    let tail = (|| -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(p("e2e\\big.bin"))?;
        f.seek(SeekFrom::End(-1024))?;
        let mut v = Vec::new();
        f.read_to_end(&mut v)?;
        Ok(v)
    })();
    check("partial read (last 1 KiB)", tail.as_ref().map(|v| v[..] == big[big.len() - 1024..]).unwrap_or(false), format!("{:?}", tail.map(|v| v.len())));

    // Office-style save: write temp, replace the original by rename.
    let r = std::fs::write(p("e2e\\~save.tmp"), "v2").and_then(|_| std::fs::rename(p("e2e\\~save.tmp"), p("e2e\\한글 문서 1.txt")));
    check("save by rename over existing", r.is_ok(), format!("{r:?}"));
    let r = std::fs::read_to_string(p("e2e\\한글 문서 1.txt"));
    check("replaced content", r.as_deref().ok() == Some("v2"), format!("{r:?}"));

    // Explorer junk stays local.
    let _ = std::fs::write(p("e2e\\Thumbs.db"), "x");
    let _ = std::fs::write(p("e2e\\desktop.ini"), "x");

    // Wait for the background upload queue, then look at the server directly.
    for _ in 0..300 {
        if drive.fs.pending_uploads() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let b = flowdrive_core::backend::create(&cfg, &s).unwrap();
    rt.block_on(b.connect()).expect("backend connect");
    let names: Vec<String> = rt.block_on(b.list("/e2e")).map(|v| v.into_iter().map(|e| e.name).collect()).unwrap_or_default();
    check("server has files (NFC names)", names.contains(&"한글 문서 1.txt".to_string()) && names.contains(&"big.bin".to_string()), format!("{names:?}"));
    check("no Thumbs.db / desktop.ini on server", !names.iter().any(|n| n == "Thumbs.db" || n == "desktop.ini"), format!("{names:?}"));
    check("no temp file left", !names.iter().any(|n| n == "~save.tmp"), format!("{names:?}"));
    let size = rt.block_on(b.stat("/e2e/big.bin")).map(|e| e.size).unwrap_or(0);
    check("server size", size == 5 * 1024 * 1024, size.to_string());

    if hold > 0 {
        println!("holding mount for {hold}s …");
        std::thread::sleep(Duration::from_secs(hold));
    }

    let r = std::fs::remove_dir_all(p("e2e"));
    check("delete tree", r.is_ok(), format!("{r:?}"));
    rt.block_on(platform.mounter.unmount(&info)).expect("unmount");
    std::thread::sleep(Duration::from_millis(500));
    check("unmounted (letter gone)", !platform.mounter.is_mounted(&info) && !root.exists(), String::new());
    let _ = std::fs::remove_file(&local);
    println!("{}", if failures == 0 { "ALL PASS" } else { "SOME FAILED" });
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
