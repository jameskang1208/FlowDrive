//! Windows: DPAPI secret file, Run-key autostart, Explorer reveal and
//! drive-letter mounting through WinFsp (`winfsp_fs.rs`).

mod winfsp_fs;

use crate::{Autostart, MountInfo, MountRequest, Mounter, Platform, PlatformInfo, Result, SecretStore};
use async_trait::async_trait;
use base64::Engine;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use winfsp::host::{FileSystemHost, VolumeParams};
use winfsp_fs::FlowFs;

pub fn platform(app_data: &Path, exe: PathBuf) -> Platform {
    Platform {
        secrets: Box::new(Dpapi { file: app_data.join("secrets.dat"), lock: Mutex::new(()) }),
        mounter: Box::new(WinFspMounter { hosts: Mutex::new(HashMap::new()) }),
        autostart: Box::new(RunKey { exe }),
        info,
        reveal,
    }
}

fn free_letters() -> Vec<String> {
    let used = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (b'D'..=b'Z').filter(|c| used & (1 << (c - b'A')) == 0).map(|c| format!("{}:", c as char)).collect()
}

fn info() -> PlatformInfo {
    PlatformInfo { os: "windows", mount_style: "letter", free_letters: free_letters(), file_manager: "Explorer", secret_store: "DPAPI" }
}

fn reveal(p: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
}

// ---------------------------------------------------------------- DPAPI

struct Dpapi {
    file: PathBuf,
    lock: Mutex<()>,
}

fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        }
    };
    if ok == 0 {
        return None;
    }
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData.cast()) };
    Some(v)
}

impl Dpapi {
    fn load(&self) -> BTreeMap<String, String> {
        std::fs::read(&self.file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    fn save(&self, m: &BTreeMap<String, String>) -> Result<()> {
        if let Some(d) = self.file.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.file, serde_json::to_vec(m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

impl SecretStore for Dpapi {
    fn set(&self, key: &str, secret: &str) -> Result<()> {
        let _g = self.lock.lock().unwrap();
        let mut m = self.load();
        if secret.is_empty() {
            m.remove(key);
        } else {
            let enc = dpapi(secret.as_bytes(), true).ok_or("CryptProtectData failed")?;
            m.insert(key.to_string(), base64::engine::general_purpose::STANDARD.encode(enc));
        }
        self.save(&m)
    }
    fn get(&self, key: &str) -> Option<String> {
        let _g = self.lock.lock().unwrap();
        let b = base64::engine::general_purpose::STANDARD.decode(self.load().get(key)?).ok()?;
        String::from_utf8(dpapi(&b, false)?).ok()
    }
    fn delete(&self, key: &str) {
        let _ = self.set(key, "");
    }
}

// ---------------------------------------------------------------- Mounting (WinFsp)

/// Mounted drives by location (`Z:\\`). Dropping a host unmounts it and stops
/// its dispatcher.
struct WinFspMounter {
    hosts: Mutex<HashMap<String, FileSystemHost<FlowFs>>>,
}

const WINFSP_MISSING: &str = "WinFsp is not installed (WinFsp 가 설치되어 있지 않습니다) — install WinFsp 2.1 from https://winfsp.dev";

/// Load `winfsp-x64.dll` from the WinFsp install folder (it is not on PATH),
/// then let the crate bind to it. Never exits the process.
fn load_winfsp() -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let hklm = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let dir = [r"SOFTWARE\WOW6432Node\WinFsp", r"SOFTWARE\WinFsp"]
        .iter()
        .find_map(|k| hklm.open_subkey(k).and_then(|k| k.get_value::<String, _>("InstallDir")).ok());
    if let Some(d) = dir {
        let dll = Path::new(&d).join("bin").join("winfsp-x64.dll");
        let w: Vec<u16> = dll.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(w.as_ptr()) };
    }
    winfsp::winfsp_init().map(|_| ()).map_err(|_| WINFSP_MISSING.to_string())
}

/// `"z"`, `"Z:"`, `"Z:\\"` → `"Z:"`; empty → the last free letter (Z: downwards).
fn pick_letter(requested: &str) -> Result<String> {
    let r = requested.trim();
    if r.is_empty() {
        return free_letters().pop().ok_or_else(|| "no free drive letter (빈 드라이브 문자가 없습니다)".to_string());
    }
    let c = r.chars().next().unwrap().to_ascii_uppercase();
    if !c.is_ascii_uppercase() {
        return Err(format!("invalid drive letter: {r}"));
    }
    let letter = format!("{c}:");
    if !free_letters().contains(&letter) {
        return Err(format!("drive letter {letter} is in use (이미 사용 중인 드라이브 문자)"));
    }
    Ok(letter)
}

/// Stable per-drive serial number (FNV-1a of the drive id).
fn serial_from(id: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in id.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn letter_mounted(location: &str) -> bool {
    let Some(c) = location.chars().next().map(|c| c.to_ascii_uppercase()) else { return false };
    if !c.is_ascii_uppercase() {
        return false;
    }
    let used = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    used & (1 << (c as u8 - b'A')) != 0
}

#[async_trait]
impl Mounter for WinFspMounter {
    async fn mount(&self, req: MountRequest<'_>) -> Result<MountInfo> {
        load_winfsp()?;
        let letter = pick_letter(req.mount_point)?;
        let mut vp = VolumeParams::new();
        vp.filesystem_name("FlowDrive")
            .sector_size(4096)
            .sectors_per_allocation_unit(1)
            .max_component_length(255)
            .volume_serial_number(serial_from(&req.fs.id))
            .volume_creation_time(0)
            .file_info_timeout(1000)
            .case_sensitive_search(false)
            .case_preserved_names(true)
            .unicode_on_disk(true)
            .persistent_acls(true)
            .post_cleanup_when_modified_only(false)
            .flush_and_purge_on_cleanup(true)
            .read_only_volume(req.read_only);
        let ctx = FlowFs::new(req.fs.clone(), tokio::runtime::Handle::current(), req.label, req.read_only)?;
        // Pin the guard strategy (FineGuard, the default) so `start` is unambiguous.
        let mut host: FileSystemHost<FlowFs> = FileSystemHost::new(vp, ctx).map_err(|e| format!("WinFsp: {e}"))?;
        host.mount(letter.clone()).map_err(|e| format!("mount {letter} failed: {e}"))?;
        host.start().map_err(|e| format!("WinFsp start failed: {e}"))?;
        let location = format!("{letter}\\");
        log::info!("WinFsp mounted {} at {location}", req.label);
        self.hosts.lock().unwrap().insert(location.clone(), host);
        Ok(MountInfo { location })
    }

    async fn unmount(&self, info: &MountInfo) -> Result<()> {
        let host = self.hosts.lock().unwrap().remove(&info.location);
        if let Some(host) = host {
            // Dropping unmounts, stops the dispatcher and waits for in-flight
            // requests (which may be waiting on this runtime): do it off the
            // async workers.
            tokio::task::spawn_blocking(move || drop(host))
            .await
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn is_mounted(&self, info: &MountInfo) -> bool {
        self.hosts.lock().unwrap().contains_key(&info.location) && letter_mounted(&info.location)
    }
}

// ---------------------------------------------------------------- Autostart

struct RunKey {
    exe: PathBuf,
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

impl Autostart for RunKey {
    fn set_enabled(&self, on: bool) -> Result<()> {
        let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        let (key, _) = hkcu.create_subkey(RUN).map_err(|e| e.to_string())?;
        if on {
            key.set_value("FlowDrive", &format!("\"{}\" --autostart", self.exe.display())).map_err(|e| e.to_string())
        } else {
            let _ = key.delete_value("FlowDrive");
            Ok(())
        }
    }
    fn is_enabled(&self) -> bool {
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(RUN)
            .and_then(|k| k.get_value::<String, _>("FlowDrive"))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dpapi_roundtrip() {
        let dir = std::env::temp_dir().join(format!("fd-dpapi-{}", std::process::id()));
        let s = super::Dpapi { file: dir.join("secrets.dat"), lock: Default::default() };
        use crate::SecretStore;
        s.set("id:password", "비밀🔑").unwrap();
        assert_eq!(s.get("id:password").as_deref(), Some("비밀🔑"));
        let raw = std::fs::read_to_string(dir.join("secrets.dat")).unwrap();
        assert!(!raw.contains("비밀")); // no plaintext on disk
        s.delete("id:password");
        assert_eq!(s.get("id:password"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn letters() {
        assert!(super::free_letters().iter().all(|l| l.len() == 2 && l.ends_with(':')));
        assert_eq!(super::serial_from("a"), super::serial_from("a"));
        assert_ne!(super::serial_from("a"), super::serial_from("b"));
        assert!(super::letter_mounted("C:\\"));
        assert!(!super::letter_mounted(""));
    }
}
