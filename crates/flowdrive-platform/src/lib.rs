//! Everything that depends on the operating system, behind small traits.
//! The app shell only talks to [`Platform`]; `flowdrive-core` and the UI stay
//! identical on Windows and macOS.

use async_trait::async_trait;
use flowdrive_core::dav::DavServer;
use flowdrive_core::vfs::DriveFs;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub type Result<T> = std::result::Result<T, String>;

/// Per-machine secret storage (macOS Keychain / Windows DPAPI).
pub trait SecretStore: Send + Sync {
    fn set(&self, key: &str, secret: &str) -> Result<()>;
    fn get(&self, key: &str) -> Option<String>;
    fn delete(&self, key: &str);
}

/// What a mounted drive looks like to the user.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MountInfo {
    /// `/Volumes/My NAS` or `Z:\`
    pub location: String,
}

pub struct MountRequest<'a> {
    /// Volume name (macOS) or drive letter like `Z:` / empty = automatic (Windows).
    pub mount_point: &'a str,
    /// The drive's name, shown in Finder / Explorer (volume label on Windows).
    pub label: &'a str,
    pub fs: Arc<DriveFs>,
    pub server: &'a DavServer,
    pub read_only: bool,
}

#[async_trait]
pub trait Mounter: Send + Sync {
    async fn mount(&self, req: MountRequest<'_>) -> Result<MountInfo>;
    async fn unmount(&self, info: &MountInfo) -> Result<()>;
    /// Is the location still mounted (e.g. the user ejected it in Finder)?
    fn is_mounted(&self, info: &MountInfo) -> bool;
}

pub trait Autostart: Send + Sync {
    fn set_enabled(&self, on: bool) -> Result<()>;
    fn is_enabled(&self) -> bool;
}

/// Static facts the UI adapts its wording to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    /// "macos" | "windows"
    pub os: &'static str,
    /// "volume" (macOS: name shown in Finder) | "letter" (Windows)
    pub mount_style: &'static str,
    /// Drive letters still free (Windows) — empty on macOS.
    pub free_letters: Vec<String>,
    pub file_manager: &'static str,
    pub secret_store: &'static str,
}

pub struct Platform {
    pub secrets: Box<dyn SecretStore>,
    pub mounter: Box<dyn Mounter>,
    pub autostart: Box<dyn Autostart>,
    pub info: fn() -> PlatformInfo,
    /// Open a folder in Finder / Explorer.
    pub reveal: fn(&Path),
}

/// The implementation for the OS this binary was built for.
pub fn current(app_data: &Path, exe: PathBuf) -> Platform {
    #[cfg(target_os = "macos")]
    {
        macos::platform(app_data, exe)
    }
    #[cfg(windows)]
    {
        windows::platform(app_data, exe)
    }
}

/// Keys used in the secret store.
pub fn secret_key(drive_id: &str, what: &str) -> String {
    format!("{drive_id}:{what}")
}
