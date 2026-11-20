//! Test SSH server for the console (rclone's SFTP server has no shell).
//! Login test/test; a tiny built-in shell with line editing:
//!   echo <text> · size (terminal cols x rows) · whoami · 한글 · exit [code]
//!
//!   cargo run -p flowdrive-core --example ssh_test_server -- [addr]   (default 127.0.0.1:24222)
//!
//! Not a real shell and nothing is executed on this machine.

use russh::keys::PrivateKey;
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId};
use std::sync::Arc;

#[derive(Clone, Default)]
struct Shell {
    line: String,
    cols: u32,
    rows: u32,
    user: String,
}

impl server::Server for Shell {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        Shell::default()
    }
}

impl Shell {
    fn prompt(&self) -> String {
        format!("\x1b[32m{}@test\x1b[0m:\x1b[34m~\x1b[0m$ ", self.user)
    }

    /// Run one line; `Some(code)` ends the session.
    fn run(&self, line: &str) -> (String, Option<u32>) {
        let line = line.trim();
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        match cmd {
            "" => (String::new(), None),
            "echo" => (format!("{rest}\r\n"), None),
            "size" => (format!("{}x{}\r\n", self.cols, self.rows), None),
            "whoami" => (format!("{}\r\n", self.user), None),
            "한글" => ("한글 출력 확인 ✓\r\n".into(), None),
            "exit" => (String::new(), Some(rest.trim().parse().unwrap_or(0))),
            other => (format!("{other}: command not found\r\n"), None),
        }
    }
}

impl server::Handler for Shell {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if user == "test" && password == "test" {
            self.user = user.to_string();
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn channel_open_session(&mut self, _channel: Channel<Msg>, reply: server::ChannelOpenHandle, _session: &mut Session) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        (self.cols, self.rows) = (cols, rows);
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(&mut self, _channel: ChannelId, cols: u32, rows: u32, _pw: u32, _ph: u32, _session: &mut Session) -> Result<(), Self::Error> {
        (self.cols, self.rows) = (cols, rows);
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, format!("FlowDrive test shell — {}x{}\r\n{}", self.cols, self.rows, self.prompt()).into_bytes())?;
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        let text = String::from_utf8_lossy(data).into_owned();
        let mut out = String::new();
        for ch in text.chars() {
            match ch {
                '\r' | '\n' => {
                    out.push_str("\r\n");
                    let (o, exit) = self.run(&self.line);
                    self.line.clear();
                    out.push_str(&o);
                    if let Some(code) = exit {
                        session.data(channel, out.into_bytes())?;
                        session.exit_status_request(channel, code)?;
                        session.eof(channel)?;
                        session.close(channel)?;
                        return Ok(());
                    }
                    out.push_str(&self.prompt());
                }
                '\u{7f}' | '\u{8}' => {
                    if self.line.pop().is_some() {
                        out.push_str("\x08 \x08");
                    }
                }
                '\u{3}' => {
                    self.line.clear();
                    out.push_str("^C\r\n");
                    out.push_str(&self.prompt());
                }
                c if !c.is_control() => {
                    self.line.push(c);
                    out.push(c);
                }
                _ => {}
            }
        }
        session.data(channel, out.into_bytes())?;
        Ok(())
    }
}

/// Serve on `listener` until the process ends. Prints nothing.
pub async fn serve(listener: tokio::net::TcpListener) {
    let mut config = server::Config::default();
    config.inactivity_timeout = None;
    config.auth_rejection_time = std::time::Duration::from_millis(100);
    // Fresh host key per start (seeded from rand 0.9; russh's own RNG traits differ).
    let seed: [u8; 32] = rand::random();
    let kp = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&seed);
    config.keys.push(PrivateKey::new(russh::keys::ssh_key::private::KeypairData::Ed25519(kp), "flowdrive-test").unwrap());
    let config = Arc::new(config);
    loop {
        let Ok((socket, _)) = listener.accept().await else { continue };
        let config = config.clone();
        tokio::spawn(async move {
            if let Ok(s) = server::run_stream(config, socket, Shell::default()).await {
                let _ = s.await;
            }
        });
    }
}

#[allow(dead_code)]
#[tokio::main]
async fn main() {
    let addr = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:24222".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    println!("test SSH server on {addr} (test/test); new host key each start");
    serve(listener).await;
}
