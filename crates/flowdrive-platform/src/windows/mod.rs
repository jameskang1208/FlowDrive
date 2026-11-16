//! Windows: DPAPI secret file, Run-key autostart, Explorer reveal.
//!
//! Phase 2 — the WinFsp file-system adapter over `DriveFs` is not built yet;
//! `mount` reports that clearly instead of pretending to work. Everything
//! else in this module is complete but has not been verified on Windows.

use crate::{Autostart, MountInfo, MountRequest, Mounter, Platform, PlatformInfo, Result, SecretStore};
use async_trait::async_trait;
use base64::Engine;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub fn platform(app_data: &Path, exe: PathBuf) -> Platform {
    Platform {
        secrets: Box::new(Dpapi { file: app_data.join("secrets.dat"), lock: Mutex::new(()) }),
        mounter: Box::new(WinFspMounter),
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
    unsafe { LocalFree(out.pbData as _) };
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

// ---------------------------------------------------------------- Mounting (phase 2)

struct WinFspMounter;

#[async_trait]
impl Mounter for WinFspMounter {
    async fn mount(&self, _req: MountRequest<'_>) -> Result<MountInfo> {
        Err("Windows drive letters (WinFsp) arrive in the next release".into())
    }
    async fn unmount(&self, _info: &MountInfo) -> Result<()> {
        Ok(())
    }
    fn is_mounted(&self, _info: &MountInfo) -> bool {
        false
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
