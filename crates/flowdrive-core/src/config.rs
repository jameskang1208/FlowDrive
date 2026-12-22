//! Drive definitions and app settings. Secrets are never part of these
//! structs on disk — they live in the platform `SecretStore`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DriveKind {
    Sftp,
    Webdav,
    Ftp,
    S3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SftpAuth {
    #[default]
    Password,
    Key,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FtpTls {
    #[default]
    None,
    Explicit,
    Implicit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FtpEncoding {
    #[default]
    Utf8,
    /// CP949 / EUC-KR for old Korean servers.
    Cp949,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase", tag = "mode", content = "url")]
pub enum ProxyMode {
    None,
    #[default]
    System,
    Http(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DriveConfig {
    pub id: String,
    pub name: String,
    pub kind: DriveKind,

    // Common
    pub host: String,
    pub port: Option<u16>,
    pub username: String,
    /// Only this folder of the server is exposed (e.g. `/home/me/www`).
    pub remote_root: String,
    /// Windows: drive letter ("Z:" or "" = automatic). macOS: volume name.
    pub mount_point: String,
    pub read_only: bool,
    pub auto_mount: bool,

    // SFTP
    pub sftp_auth: SftpAuth,
    pub key_path: String,
    /// Approved server key, `SHA256:…`.
    pub host_key_sha256: Option<String>,

    // WebDAV
    /// Full base URL, e.g. `https://cloud.example.com/remote.php/dav/files/me/`.
    pub url: String,
    /// Accept self-signed / invalid certificates (WebDAV https, FTPS).
    pub insecure_tls: bool,

    // FTP
    pub ftp_tls: FtpTls,
    pub ftp_encoding: FtpEncoding,

    // S3
    pub s3_provider: String,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub path_style: bool,

    // HTTP based (WebDAV, S3)
    pub proxy: ProxyMode,
}

impl Default for DriveConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: DriveKind::Sftp,
            host: String::new(),
            port: None,
            username: String::new(),
            remote_root: String::new(),
            mount_point: String::new(),
            read_only: false,
            auto_mount: false,
            sftp_auth: SftpAuth::Password,
            key_path: String::new(),
            host_key_sha256: None,
            url: String::new(),
            insecure_tls: false,
            ftp_tls: FtpTls::None,
            ftp_encoding: FtpEncoding::Utf8,
            s3_provider: "aws".into(),
            endpoint: String::new(),
            region: String::new(),
            bucket: String::new(),
            path_style: false,
            proxy: ProxyMode::System,
        }
    }
}

impl DriveConfig {
    pub fn default_port(&self) -> u16 {
        match self.kind {
            DriveKind::Sftp => 22,
            DriveKind::Ftp => {
                if self.ftp_tls == FtpTls::Implicit {
                    990
                } else {
                    21
                }
            }
            DriveKind::Webdav | DriveKind::S3 => 443,
        }
    }
    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or_else(|| self.default_port())
    }

    /// Validate fields the chosen kind needs; returns a field key + message.
    pub fn validate(&self) -> std::result::Result<(), (String, String)> {
        let need = |field: &str, v: &str| {
            if v.trim().is_empty() {
                Err((field.to_string(), "required".to_string()))
            } else {
                Ok(())
            }
        };
        need("name", &self.name)?;
        match self.kind {
            DriveKind::Sftp => {
                need("host", &self.host)?;
                need("username", &self.username)?;
                if self.sftp_auth == SftpAuth::Key {
                    need("keyPath", &self.key_path)?;
                }
            }
            DriveKind::Ftp => need("host", &self.host)?,
            DriveKind::Webdav => {
                need("url", &self.url)?;
                let u = url::Url::parse(self.url.trim()).map_err(|_| ("url".to_string(), "invalid".to_string()))?;
                if u.scheme() != "http" && u.scheme() != "https" {
                    return Err(("url".into(), "invalid".into()));
                }
            }
            DriveKind::S3 => {
                need("endpoint", &self.endpoint)?;
                need("bucket", &self.bucket)?;
                need("username", &self.username)?; // access key id
                url::Url::parse(self.endpoint.trim()).map_err(|_| ("endpoint".to_string(), "invalid".to_string()))?;
            }
        }
        if let ProxyMode::Http(u) = &self.proxy {
            url::Url::parse(u).map_err(|_| ("proxy".to_string(), "invalid".to_string()))?;
        }
        Ok(())
    }
}

/// Secrets handed to a backend at connect time (never serialized to disk).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Secrets {
    /// Password (SFTP/FTP/WebDAV) or S3 secret access key.
    pub password: String,
    /// Passphrase of the SFTP private key.
    pub passphrase: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// "auto" | "ko" | "en"
    pub language: String,
    pub launch_at_login: bool,
    pub close_to_tray: bool,
    pub cache_mb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { language: "auto".into(), launch_at_login: false, close_to_tray: true, cache_mb: 256 }
    }
}

/// JSON files in the app config directory.
pub struct ConfigStore {
    dir: PathBuf,
}

impl ConfigStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub(crate) fn read<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> T {
        std::fs::read(self.dir.join(name))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub(crate) fn write<T: Serialize>(&self, name: &str, v: &T) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
        std::fs::rename(tmp, self.dir.join(name))
    }
    pub fn load_drives(&self) -> Vec<DriveConfig> {
        self.read("drives.json")
    }
    pub fn save_drives(&self, d: &[DriveConfig]) -> std::io::Result<()> {
        self.write("drives.json", &d)
    }
    pub fn load_settings(&self) -> Settings {
        self.read("settings.json")
    }
    pub fn save_settings(&self, s: &Settings) -> std::io::Result<()> {
        self.write("settings.json", s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_no_secrets_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path());
        let d = DriveConfig {
            id: "a".into(),
            name: "NAS".into(),
            kind: DriveKind::Ftp,
            host: "nas".into(),
            ftp_encoding: FtpEncoding::Cp949,
            proxy: ProxyMode::Http("http://proxy:3128".into()),
            ..Default::default()
        };
        store.save_drives(&[d.clone()]).unwrap();
        assert_eq!(store.load_drives(), vec![d]);
        let raw = std::fs::read_to_string(dir.path().join("drives.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let keys: Vec<String> = v[0].as_object().unwrap().keys().map(|k| k.to_lowercase()).collect();
        assert!(keys.iter().all(|k| !k.contains("password") && !k.contains("passphrase") && !k.contains("secret")));
    }

    #[test]
    fn validation_per_kind() {
        let mut d = DriveConfig { name: "x".into(), kind: DriveKind::Webdav, url: "ftp://x".into(), ..Default::default() };
        assert_eq!(d.validate().unwrap_err().0, "url");
        d.url = "https://dav.example.com/".into();
        assert!(d.validate().is_ok());
        d.kind = DriveKind::S3;
        assert_eq!(d.validate().unwrap_err().0, "endpoint");
    }

    #[test]
    fn default_ports() {
        let mut d = DriveConfig { kind: DriveKind::Ftp, ..Default::default() };
        assert_eq!(d.effective_port(), 21);
        d.ftp_tls = FtpTls::Implicit;
        assert_eq!(d.effective_port(), 990);
        d.port = Some(2121);
        assert_eq!(d.effective_port(), 2121);
    }
}
