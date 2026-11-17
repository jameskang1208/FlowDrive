//! macOS: Keychain, NetFS/`mount_webdav` mounting of the loopback WebDAV
//! server, LaunchAgent autostart, Finder reveal.

use crate::{Autostart, MountInfo, MountRequest, Mounter, Platform, PlatformInfo, Result, SecretStore};
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const SERVICE: &str = "FlowDrive";
const AGENT_LABEL: &str = "com.flowdrive.app";

pub fn platform(app_data: &Path, exe: PathBuf) -> Platform {
    Platform {
        secrets: Box::new(Keychain),
        mounter: Box::new(MacMounter { fallback_dir: app_data.join("mnt") }),
        autostart: Box::new(LaunchAgent { exe }),
        info,
        reveal,
    }
}

fn info() -> PlatformInfo {
    PlatformInfo { os: "macos", mount_style: "volume", free_letters: vec![], file_manager: "Finder", secret_store: "Keychain" }
}

fn reveal(p: &Path) {
    let _ = Command::new("open").arg(p).spawn();
}

// ---------------------------------------------------------------- Keychain

struct Keychain;

impl SecretStore for Keychain {
    fn set(&self, key: &str, secret: &str) -> Result<()> {
        if secret.is_empty() {
            self.delete(key);
            return Ok(());
        }
        security_framework::passwords::set_generic_password(SERVICE, key, secret.as_bytes()).map_err(|e| e.to_string())
    }
    fn get(&self, key: &str) -> Option<String> {
        security_framework::passwords::get_generic_password(SERVICE, key)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
    }
    fn delete(&self, key: &str) {
        let _ = security_framework::passwords::delete_generic_password(SERVICE, key);
    }
}

// ---------------------------------------------------------------- Mounting

struct MacMounter {
    fallback_dir: PathBuf,
}

/// `(url, mount point)` pairs of current WebDAV mounts.
fn webdav_mounts() -> Vec<(String, String)> {
    let out = Command::new("/sbin/mount").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    out.lines()
        .filter(|l| l.contains("(webdav"))
        .filter_map(|l| {
            let (url, rest) = l.split_once(" on ")?;
            let mp = rest.rsplit_once(" (")?.0;
            Some((url.to_string(), mp.to_string()))
        })
        .collect()
}

fn find_mount(url: &str) -> Option<String> {
    find_in(url, webdav_mounts())
}

/// `mount` prints the source URL cut to ~90 bytes, so a long (percent-encoded Korean) volume
/// name never matches in full. `http://127.0.0.1:<port>/<token>/` is unique per drive, so a
/// listed URL that keeps at least that much and is a prefix of ours is the same mount.
fn find_in(url: &str, mounts: Vec<(String, String)>) -> Option<String> {
    let want = url.trim_end_matches('/');
    let base: String = want.split('/').take(4).collect::<Vec<_>>().join("/");
    mounts
        .into_iter()
        .find(|(u, _)| {
            let u = u.trim_end_matches('/');
            u == want || (u.len() >= base.len() && u.starts_with(&base) && want.starts_with(u))
        })
        .map(|(_, m)| m)
}

#[cfg(test)]
mod tests {
    use super::find_in;

    #[test]
    fn matches_truncated_mount_source() {
        let url = "http://127.0.0.1:51037/397fc031d4f7e3bc249b8267/%EB%AF%B8%EB%94%94%EC%96%B4%20%EC%95%84%EC%B9%B4%EC%9D%B4%EB%B8%8C/";
        let listed = "http://127.0.0.1:51037/397fc031d4f7e3bc249b8267/%EB%AF%B8%EB%94%94%EC%96%B4%20%EC%95%84%E";
        let other = "http://127.0.0.1:51037/aaaaaaaaaaaaaaaaaaaaaaaa/%EB%AF%B8";
        let mounts = vec![(other.to_string(), "/Volumes/x".to_string()), (listed.to_string(), "/Volumes/미디어 아카이브".to_string())];
        assert_eq!(find_in(url, mounts).as_deref(), Some("/Volumes/미디어 아카이브"));
        // Too short to carry the token: no match.
        let mounts = vec![("http://127.0.0.1:51037/397f".to_string(), "/Volumes/y".to_string())];
        assert_eq!(find_in(url, mounts), None);
    }
}

async fn run(cmd: &str, args: &[&str], timeout: Duration) -> Result<String> {
    let fut = tokio::process::Command::new(cmd).args(args).kill_on_drop(true).output();
    match tokio::time::timeout(timeout, fut).await {
        Err(_) => Err(format!("{cmd}: timed out")),
        Ok(Err(e)) => Err(format!("{cmd}: {e}")),
        Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Ok(Ok(o)) => Err(format!("{cmd}: {}", String::from_utf8_lossy(&o.stderr).trim())),
    }
}

#[async_trait]
impl Mounter for MacMounter {
    async fn mount(&self, req: MountRequest<'_>) -> Result<MountInfo> {
        let url = req.server.url();
        // 1) NetFS (same as Finder's "Connect to Server"): mounts at /Volumes/<name>
        //    without admin rights; the last URL segment is the volume name.
        let script = format!("mount volume \"{}\"", url.replace('"', "%22"));
        let first = run("/usr/bin/osascript", &["-e", &script], Duration::from_secs(30)).await;
        if let Some(mp) = find_mount(&url) {
            return Ok(MountInfo { location: mp });
        }
        log::warn!("NetFS mount failed ({first:?}); falling back to mount_webdav");
        // 2) mount_webdav into our own folder.
        let name = if req.mount_point.trim().is_empty() { "FlowDrive" } else { req.mount_point.trim() };
        let dir = self.fallback_dir.join(name);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let d = dir.to_string_lossy().to_string();
        run("/sbin/mount_webdav", &["-S", "-v", name, &url, &d], Duration::from_secs(30)).await?;
        find_mount(&url).map(|location| MountInfo { location }).ok_or_else(|| "mount not visible after mount_webdav".into())
    }

    async fn unmount(&self, info: &MountInfo) -> Result<()> {
        if !self.is_mounted(info) {
            return Ok(());
        }
        let r = run("/sbin/umount", &[&info.location], Duration::from_secs(20)).await;
        if r.is_err() && self.is_mounted(info) {
            run("/usr/sbin/diskutil", &["unmount", "force", &info.location], Duration::from_secs(20)).await?;
        }
        Ok(())
    }

    fn is_mounted(&self, info: &MountInfo) -> bool {
        webdav_mounts().iter().any(|(_, m)| m == &info.location)
    }
}

// ---------------------------------------------------------------- Autostart

struct LaunchAgent {
    exe: PathBuf,
}

impl LaunchAgent {
    fn plist(&self) -> PathBuf {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join("Library/LaunchAgents").join(format!("{AGENT_LABEL}.plist"))
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl Autostart for LaunchAgent {
    fn set_enabled(&self, on: bool) -> Result<()> {
        let p = self.plist();
        if !on {
            let _ = std::fs::remove_file(&p);
            return Ok(());
        }
        let body = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>--autostart</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#,
            xml_escape(&self.exe.to_string_lossy())
        );
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, body).map_err(|e| e.to_string())
    }
    fn is_enabled(&self) -> bool {
        self.plist().exists()
    }
}
