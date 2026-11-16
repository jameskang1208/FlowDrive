//! Real-server tests. Start the servers first:
//!   docker compose -f tools/testserver/docker-compose.yml up -d
//!   FLOWDRIVE_IT=1 cargo test -p flowdrive-core --test integration -- --test-threads=1

use flowdrive_core::backend::{self, RemoteFs};
use flowdrive_core::config::{DriveConfig, DriveKind, Secrets};
use flowdrive_core::error::ErrorKind;
use flowdrive_core::vfs::{DriveFs, NoEvents, VfsOptions};
use std::sync::Arc;
use std::time::Duration;

fn enabled() -> bool {
    std::env::var("FLOWDRIVE_IT").is_ok()
}

fn secrets() -> Secrets {
    Secrets { password: "test".into(), passphrase: String::new() }
}

async fn sftp_cfg() -> DriveConfig {
    let mut c = DriveConfig { id: "sftp".into(), name: "sftp".into(), kind: DriveKind::Sftp, host: "127.0.0.1".into(), port: Some(24022), username: "test".into(), ..Default::default() };
    // First connection: unknown host key → approve the fingerprint.
    let r = flowdrive_core::test_connection(&c, &secrets()).await;
    assert_eq!(r.kind, Some(ErrorKind::HostKeyUnknown), "{r:?}");
    let fp = r.fingerprint.expect("fingerprint");
    assert!(fp.starts_with("SHA256:"));
    c.host_key_sha256 = Some(fp);
    c
}

fn webdav_cfg() -> DriveConfig {
    DriveConfig { id: "dav".into(), name: "dav".into(), kind: DriveKind::Webdav, url: "http://127.0.0.1:24080/".into(), username: "test".into(), proxy: flowdrive_core::config::ProxyMode::None, ..Default::default() }
}

fn ftp_cfg() -> DriveConfig {
    DriveConfig { id: "ftp".into(), name: "ftp".into(), kind: DriveKind::Ftp, host: "127.0.0.1".into(), port: Some(24021), username: "test".into(), ..Default::default() }
}

fn s3_cfg() -> (DriveConfig, Secrets) {
    (
        DriveConfig {
            id: "s3".into(),
            name: "s3".into(),
            kind: DriveKind::S3,
            s3_provider: "minio".into(),
            endpoint: "http://127.0.0.1:24900".into(),
            region: "us-east-1".into(),
            bucket: "bucket".into(),
            path_style: true,
            username: "testkey".into(),
            proxy: flowdrive_core::config::ProxyMode::None,
            ..Default::default()
        },
        Secrets { password: "testsecret".into(), passphrase: String::new() },
    )
}

/// The same protocol-level checks for every backend.
async fn exercise(b: Arc<dyn RemoteFs>, tag: &str) {
    let dir = format!("/it-{tag}-한글 폴더");
    let _ = b.remove_file(&format!("{dir}/b.bin")).await;
    let _ = b.remove_file(&format!("{dir}/a.txt")).await;
    let _ = b.remove_dir(&dir).await;

    b.connect().await.expect("connect");
    b.mkdir(&dir).await.expect("mkdir");
    assert!(b.stat(&dir).await.unwrap().is_dir);

    // Upload 3 MiB + a bit, read back slices.
    let data: Vec<u8> = (0..(3 * 1024 * 1024 + 123)).map(|i| (i * 7 % 251) as u8).collect();
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), &data).unwrap();
    let last = std::sync::atomic::AtomicU64::new(0);
    b.upload(&format!("{dir}/a.txt"), tmp.path(), data.len() as u64, &|n| last.store(n, std::sync::atomic::Ordering::Relaxed))
        .await
        .expect("upload");
    assert_eq!(last.load(std::sync::atomic::Ordering::Relaxed), data.len() as u64);

    let st = b.stat(&format!("{dir}/a.txt")).await.expect("stat");
    assert_eq!(st.size, data.len() as u64);
    assert!(!st.is_dir);

    let r = b.read_range(&format!("{dir}/a.txt"), 1_000_000, 4096).await.expect("read_range");
    assert_eq!(&r[..], &data[1_000_000..1_004_096]);
    let tail = b.read_range(&format!("{dir}/a.txt"), data.len() as u64 - 10, 100).await.unwrap();
    assert_eq!(&tail[..], &data[data.len() - 10..]);

    let names: Vec<String> = b.list(&dir).await.unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, vec!["a.txt".to_string()]);

    b.rename(&format!("{dir}/a.txt"), &format!("{dir}/b.bin")).await.expect("rename");
    assert_eq!(b.stat(&format!("{dir}/a.txt")).await.unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(b.stat(&format!("{dir}/b.bin")).await.unwrap().size, data.len() as u64);

    assert_eq!(b.remove_dir(&dir).await.unwrap_err().kind, ErrorKind::NotEmpty, "{tag}: rmdir non-empty");
    b.remove_file(&format!("{dir}/b.bin")).await.expect("rm");
    b.remove_dir(&dir).await.expect("rmdir");
    assert_eq!(b.stat(&dir).await.unwrap_err().kind, ErrorKind::NotFound);
}

/// VFS behaviour: write returns before upload, reads served while pending, rename on server.
async fn exercise_vfs(b: Arc<dyn RemoteFs>, tag: &str) {
    let fs = DriveFs::new(tag, b.clone(), VfsOptions { read_only: false, cache_mb: 32 }, Arc::new(NoEvents)).unwrap();
    let p = format!("/vfs-{tag}.txt");
    let _ = b.remove_file(&p).await;
    let _ = b.remove_file(&format!("/vfs-{tag}-moved.txt")).await;
    let staged = fs.open_write(&p, true).await.unwrap();
    std::fs::write(&staged.path, b"hello from flowdrive").unwrap();
    fs.commit(&p, staged).await.unwrap();
    // Visible immediately even before the upload finished.
    assert_eq!(fs.stat(&p).await.unwrap().size, 20);
    assert_eq!(&fs.read(&p, 6, 4).await.unwrap()[..], b"from");
    // Wait for the background upload.
    for _ in 0..100 {
        if fs.pending_uploads() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(fs.pending_uploads(), 0);
    assert_eq!(b.stat(&p).await.unwrap().size, 20, "{tag}: uploaded");
    fs.rename(&p, &format!("/vfs-{tag}-moved.txt")).await.unwrap();
    assert_eq!(&fs.read(&format!("/vfs-{tag}-moved.txt"), 0, 5).await.unwrap()[..], b"hello");
    fs.remove_file(&format!("/vfs-{tag}-moved.txt")).await.unwrap();
    // Finder junk never reaches the server.
    let st = fs.open_write("/._junk", true).await.unwrap();
    std::fs::write(&st.path, b"x").unwrap();
    fs.commit("/._junk", st).await.unwrap();
    assert!(fs.stat("/._junk").await.is_ok());
    assert_eq!(b.stat("/._junk").await.unwrap_err().kind, ErrorKind::NotFound);
}

#[tokio::test]
async fn sftp() {
    if !enabled() {
        return;
    }
    let c = sftp_cfg().await;
    let r = flowdrive_core::test_connection(&c, &secrets()).await;
    assert!(r.ok, "{r:?}");
    let bad = flowdrive_core::test_connection(&c, &Secrets { password: "nope".into(), ..Default::default() }).await;
    assert_eq!(bad.kind, Some(ErrorKind::Auth), "{bad:?}");
    let b = backend::create(&c, &secrets()).unwrap();
    exercise(b.clone(), "sftp").await;
    exercise_vfs(b, "sftp").await;
}

#[tokio::test]
async fn webdav() {
    if !enabled() {
        return;
    }
    let c = webdav_cfg();
    let bad = flowdrive_core::test_connection(&c, &Secrets { password: "nope".into(), ..Default::default() }).await;
    assert_eq!(bad.kind, Some(ErrorKind::Auth), "{bad:?}");
    let b = backend::create(&c, &secrets()).unwrap();
    exercise(b.clone(), "webdav").await;
    exercise_vfs(b, "webdav").await;
}

#[tokio::test]
async fn ftp() {
    if !enabled() {
        return;
    }
    let c = ftp_cfg();
    let bad = flowdrive_core::test_connection(&c, &Secrets { password: "nope".into(), ..Default::default() }).await;
    assert_eq!(bad.kind, Some(ErrorKind::Auth), "{bad:?}");
    let b = backend::create(&c, &secrets()).unwrap();
    exercise(b.clone(), "ftp").await;
    exercise_vfs(b, "ftp").await;
}

#[tokio::test]
async fn s3() {
    if !enabled() {
        return;
    }
    let (c, s) = s3_cfg();
    // MinIO starts empty: create the bucket (ignore "already owned").
    {
        use rusty_s3::S3Action;
        let bucket = rusty_s3::Bucket::new(c.endpoint.parse().unwrap(), rusty_s3::UrlStyle::Path, "bucket", "us-east-1").unwrap();
        let creds = rusty_s3::Credentials::new("testkey", "testsecret");
        let url = bucket.create_bucket(&creds).sign(Duration::from_secs(60));
        let _ = reqwest::Client::new().put(url).header("content-length", 0).send().await;
    }
    let r = flowdrive_core::test_connection(&c, &s).await;
    assert!(r.ok, "{r:?}");
    let b = backend::create(&c, &s).unwrap();
    exercise(b.clone(), "s3").await;
    exercise_vfs(b.clone(), "s3").await;
    // Multipart (> 8 MiB).
    let big: Vec<u8> = (0..(17 * 1024 * 1024)).map(|i| (i % 253) as u8).collect();
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), &big).unwrap();
    b.upload("/big.bin", tmp.path(), big.len() as u64, &|_| {}).await.expect("multipart");
    assert_eq!(b.stat("/big.bin").await.unwrap().size, big.len() as u64);
    let r = b.read_range("/big.bin", 9 * 1024 * 1024, 10).await.unwrap();
    assert_eq!(&r[..], &big[9 * 1024 * 1024..9 * 1024 * 1024 + 10]);
    b.remove_file("/big.bin").await.unwrap();
}

#[tokio::test]
async fn unreachable_host_is_classified() {
    if !enabled() {
        return;
    }
    let mut c = ftp_cfg();
    c.port = Some(1); // nothing listens
    let r = flowdrive_core::test_connection(&c, &secrets()).await;
    assert_eq!(r.kind, Some(ErrorKind::HostUnreachable), "{r:?}");
}
