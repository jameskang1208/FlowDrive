//! SSH console against the in-process test server (no external server needed).

#[path = "../examples/ssh_test_server.rs"]
mod srv;

use flowdrive_core::config::{DriveConfig, DriveKind, Secrets};
use flowdrive_core::error::ErrorKind;
use flowdrive_core::shell::{Shell, ShellEvent};
use std::sync::{Arc, Mutex};
use std::time::Duration;

async fn start() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(srv::serve(l));
    port
}

fn cfg(port: u16) -> DriveConfig {
    DriveConfig { id: "t".into(), name: "t".into(), kind: DriveKind::Sftp, host: "127.0.0.1".into(), port: Some(port), username: "test".into(), ..Default::default() }
}

fn secrets() -> Secrets {
    Secrets { password: "test".into(), passphrase: String::new() }
}

/// Collects output; `wait_for` polls until a string shows up.
#[derive(Clone, Default)]
struct Out(Arc<Mutex<(String, Option<Option<u32>>)>>);

impl Out {
    fn sink(&self) -> impl Fn(ShellEvent) + Send + Sync + 'static {
        let me = self.clone();
        move |ev| {
            let mut g = me.0.lock().unwrap();
            match ev {
                ShellEvent::Data(b) => g.0.push_str(&String::from_utf8_lossy(&b)),
                ShellEvent::Exit(c) => g.1 = Some(c),
            }
        }
    }
    async fn wait_for(&self, s: &str) -> String {
        for _ in 0..100 {
            let text = self.0.lock().unwrap().0.clone();
            if text.contains(s) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        panic!("timed out waiting for {s:?}; got {:?}", self.0.lock().unwrap().0);
    }
    async fn exit(&self) -> Option<u32> {
        for _ in 0..100 {
            if let Some(c) = self.0.lock().unwrap().1 {
                return c;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        panic!("no exit");
    }
}

/// Trust-on-first-use: learn the fingerprint like the drive wizard does.
async fn trusted(port: u16) -> DriveConfig {
    let mut c = cfg(port);
    let r = flowdrive_core::test_connection(&c, &secrets()).await;
    c.host_key_sha256 = r.fingerprint;
    assert!(c.host_key_sha256.is_some(), "fingerprint: {}", r.message);
    c
}

#[tokio::test]
async fn shell_roundtrip_resize_and_exit() {
    let port = start().await;
    let c = trusted(port).await;
    let out = Out::default();
    let sh = Shell::open(&c, &secrets(), 100, 30, out.sink()).await.expect("open");
    out.wait_for("100x30").await;
    out.wait_for("$ ").await;

    sh.write(b"echo hello flowdrive\r".to_vec());
    out.wait_for("hello flowdrive\r\n").await;

    sh.write("한글\r".as_bytes().to_vec());
    out.wait_for("한글 출력 확인").await;

    sh.resize(132, 40);
    tokio::time::sleep(Duration::from_millis(100)).await;
    sh.write(b"size\r".to_vec());
    out.wait_for("132x40").await;

    sh.write(b"exit 3\r".to_vec());
    assert_eq!(out.exit().await, Some(3));
}

#[tokio::test]
async fn unknown_host_key_is_refused() {
    let port = start().await;
    let out = Out::default();
    let err = Shell::open(&cfg(port), &secrets(), 80, 24, out.sink()).await.err().expect("must refuse");
    assert_eq!(err.kind, ErrorKind::HostKeyUnknown);
}

#[tokio::test]
async fn wrong_password_is_auth_error() {
    let port = start().await;
    let c = trusted(port).await;
    let bad = Secrets { password: "nope".into(), passphrase: String::new() };
    let err = Shell::open(&c, &bad, 80, 24, Out::default().sink()).await.err().expect("must fail");
    assert_eq!(err.kind, ErrorKind::Auth);
}

/// rclone's SFTP server (tools/testserver) has no shell: must be a clear error,
/// not a blank "connected" console. Needs the running test server.
#[tokio::test]
async fn sftp_only_server_is_unsupported() {
    if std::env::var("FLOWDRIVE_IT").is_err() {
        return;
    }
    let c = trusted(24022).await;
    let err = Shell::open(&c, &secrets(), 80, 24, Out::default().sink()).await.err().expect("must refuse");
    assert_eq!(err.kind, ErrorKind::Unsupported, "{}", err.message);
}

#[tokio::test]
async fn console_needs_sftp_drive() {
    let mut c = cfg(1);
    c.kind = DriveKind::Ftp;
    let err = Shell::open(&c, &secrets(), 80, 24, Out::default().sink()).await.err().expect("must fail");
    assert_eq!(err.kind, ErrorKind::Unsupported);
}
