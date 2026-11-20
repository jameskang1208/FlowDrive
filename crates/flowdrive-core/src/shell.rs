//! SSH console for SFTP drives: an interactive shell with a PTY, over the
//! drive's own login and approved host key (same as the drive connection).

use crate::backend::sftp::{map_ssh, ssh_login};
use crate::config::{DriveConfig, DriveKind, Secrets};
use crate::error::{Error, ErrorKind, Result};
use russh::ChannelMsg;
use tokio::sync::mpsc;

/// What the shell sends back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    /// Terminal output (stdout and stderr, raw bytes: may split UTF-8).
    Data(Vec<u8>),
    /// The session ended (exit status, if the server sent one).
    Exit(Option<u32>),
}

enum Cmd {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

/// A running shell. Dropping it closes the session.
pub struct Shell {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl Shell {
    /// Log in and start `$SHELL` in a `cols`×`rows` xterm. `on_event` is called
    /// from a background task until `ShellEvent::Exit`.
    pub async fn open(
        cfg: &DriveConfig,
        secrets: &Secrets,
        cols: u32,
        rows: u32,
        on_event: impl Fn(ShellEvent) + Send + Sync + 'static,
    ) -> Result<Shell> {
        if cfg.kind != DriveKind::Sftp {
            return Err(Error::new(ErrorKind::Unsupported, "the console needs an SFTP (SSH) drive"));
        }
        let handle = ssh_login(cfg, secrets).await?;
        let mut ch = handle.channel_open_session().await.map_err(map_ssh)?;
        // Ask for replies: an SFTP-only server (rclone, chrooted accounts) refuses
        // the shell, and the user must see that instead of a silent blank screen.
        let mut early = Vec::new();
        ch.request_pty(true, "xterm-256color", cols.max(1), rows.max(1), 0, 0, &[]).await.map_err(map_ssh)?;
        let _pty = reply(&mut ch, &mut early).await?; // no PTY: the shell may still work
        ch.request_shell(true).await.map_err(map_ssh)?;
        if !reply(&mut ch, &mut early).await? {
            let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            return Err(Error::new(ErrorKind::Unsupported, "this server does not offer a shell (SFTP only)"));
        }
        for d in early {
            on_event(ShellEvent::Data(d));
        }
        let (mut rd, wr) = ch.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Cmd>();
        tokio::spawn(async move {
            let mut exit = None;
            loop {
                tokio::select! {
                    m = rd.wait() => match m {
                        Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => on_event(ShellEvent::Data(data.to_vec())),
                        Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                        // Eof: the server may still send the exit status before Close.
                        Some(ChannelMsg::Close) | None => break,
                        Some(_) => {}
                    },
                    c = rx.recv() => match c {
                        Some(Cmd::Data(b)) => {
                            if wr.data_bytes(b).await.is_err() {
                                break;
                            }
                        }
                        Some(Cmd::Resize(c, r)) => {
                            let _ = wr.window_change(c.max(1), r.max(1), 0, 0).await;
                        }
                        Some(Cmd::Close) | None => {
                            let _ = wr.close().await;
                            break;
                        }
                    },
                }
            }
            let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            on_event(ShellEvent::Exit(exit));
        });
        Ok(Shell { tx })
    }

    /// Keystrokes / pasted text.
    pub fn write(&self, data: Vec<u8>) {
        let _ = self.tx.send(Cmd::Data(data));
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.tx.send(Cmd::Resize(cols, rows));
    }

    pub fn close(&self) {
        let _ = self.tx.send(Cmd::Close);
    }
}

/// Wait for the answer to a `want_reply` request: true = success. Output that
/// arrives meanwhile is kept in `early`.
async fn reply(ch: &mut russh::Channel<russh::client::Msg>, early: &mut Vec<Vec<u8>>) -> Result<bool> {
    let wait = async {
        loop {
            match ch.wait().await {
                Some(ChannelMsg::Success) => return Ok(true),
                Some(ChannelMsg::Failure) => return Ok(false),
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => early.push(data.to_vec()),
                Some(ChannelMsg::Close) | Some(ChannelMsg::Eof) | None => return Ok(false),
                Some(_) => {}
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(15), wait)
        .await
        .unwrap_or_else(|_| Err(Error::new(ErrorKind::Timeout, "the server did not answer the shell request")))
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.close();
    }
}
