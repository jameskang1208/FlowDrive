//! FlowHub (flowhub.im) integration: a one-time install notice and the
//! update check. The only place in the app that talks to FlowHub.
//!
//! * The install notice always goes out, once per install, whatever the
//!   user answered about update checks (owner's decision, 2026-12-22). It is
//!   remembered in `flowhub.json`; a failed attempt is retried on the next
//!   start. Settings tells the user about it.
//! * Update checks are on by default and never asked about; they stop only when the user turns them
//!   off in settings (`consent == Some(false)`).
//!   The manual "check now" is the one exception — the user pressed it.
//! * What is sent: product slug, app version, OS, CPU. Never a device or
//!   user id, a path or a file name.
//! * Automatic update checks run at most every six hours.
//!
//! Server contract: FlowHub `docs/06-api.md` (`POST /api/v1/installs`,
//! `GET /api/v1/client/{slug}/update`).

use crate::config::ConfigStore;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SLUG: &str = "flowdrive";
const DEFAULT_BASE: &str = "https://flowhub.im";
const TIMEOUT: Duration = Duration::from_secs(10);
/// Automatic checks are skipped inside this window, however often the app starts.
pub const AUTO_INTERVAL_SECS: u64 = 6 * 60 * 60;
const FILE: &str = "flowhub.json";

/// Fixed domain; `FLOWHUB_BASE_URL` overrides it for tests only.
pub fn base_url() -> String {
    std::env::var("FLOWHUB_BASE_URL").unwrap_or_else(|_| DEFAULT_BASE.into()).trim_end_matches('/').to_string()
}

/// This machine in FlowHub terms. `None` when FlowHub has no name for it.
pub fn platform() -> (Option<&'static str>, Option<&'static str>) {
    let os = match std::env::consts::OS {
        "macos" => Some("macos"),
        "windows" => Some("windows"),
        _ => None,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => Some("arm64"),
        "x86_64" => Some("x64"),
        _ => None,
    };
    (os, arch)
}

/// What the app remembers between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HubState {
    /// `None` = not asked yet.
    pub consent: Option<bool>,
    pub install_reported: bool,
    /// Unix seconds of the last successful update check.
    pub last_checked_at: Option<u64>,
    /// "Skip this version": not announced again by automatic checks.
    pub skipped_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    /// Markdown, as written on FlowHub.
    pub changelog: String,
    /// FlowHub page of that version (has the download button).
    pub release_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum CheckResult {
    Update { update: UpdateInfo },
    UpToDate,
    Failed { message: String },
    /// Automatic check while the user has it switched off (or not answered yet).
    Disabled,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStatus {
    pub needs_consent: bool,
    pub enabled: bool,
}

pub struct Hub {
    store: ConfigStore,
    base: String,
    slug: String,
    version: String,
    state: Mutex<HubState>,
}

impl Hub {
    /// `dir` is the app config directory; `version` the running app version.
    pub fn new(dir: impl Into<std::path::PathBuf>, version: &str) -> Self {
        Self::with_base(dir, version, SLUG, &base_url())
    }

    pub fn with_base(dir: impl Into<std::path::PathBuf>, version: &str, slug: &str, base: &str) -> Self {
        let store = ConfigStore::new(dir);
        let state = store.read::<HubState>(FILE);
        Self { store, base: base.trim_end_matches('/').to_string(), slug: slug.into(), version: version.into(), state: Mutex::new(state) }
    }

    pub fn status(&self) -> HubStatus {
        let s = self.state.lock().unwrap();
        HubStatus { needs_consent: false, enabled: s.consent != Some(false) }
    }

    pub fn state(&self) -> HubState {
        self.state.lock().unwrap().clone()
    }

    pub fn set_consent(&self, on: bool) {
        self.update(|s| s.consent = Some(on));
    }

    pub fn skip_version(&self, version: &str) {
        self.update(|s| s.skipped_version = Some(version.to_string()));
    }

    /// Tell FlowHub once that this install ran. Returns whether it was sent now.
    /// Not tied to the update-check consent: every install reports itself.
    /// Failures are silent: the flag stays unset and the next start tries again.
    pub async fn report_install_once(&self) -> bool {
        if self.state.lock().unwrap().install_reported {
            return false;
        }
        let (os, arch) = platform();
        let mut body = serde_json::json!({ "slug": self.slug, "version": self.version });
        if let Some(os) = os {
            body["os"] = os.into();
        }
        if let Some(arch) = arch {
            body["arch"] = arch.into();
        }
        let sent = async {
            let res = self
                .client()?
                .post(format!("{}/api/v1/installs", self.base))
                .header("content-type", "application/json")
                .body(body.to_string())
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if res.status().as_u16() == 204 { Ok(()) } else { Err(format!("FlowHub {}", res.status())) }
        }
        .await;
        match sent {
            Ok(()) => {
                self.update(|s| s.install_reported = true);
                true
            }
            Err(e) => {
                log::debug!("flowhub install notice not sent: {e}");
                false
            }
        }
    }

    /// Ask FlowHub for a newer version. Automatic checks (`manual == false`)
    /// need consent, respect the six-hour window and the skipped version.
    pub async fn check(&self, manual: bool) -> CheckResult {
        let st = self.state();
        if !manual {
            if st.consent == Some(false) {
                return CheckResult::Disabled;
            }
            if st.last_checked_at.is_some_and(|t| now().saturating_sub(t) < AUTO_INTERVAL_SECS) {
                return CheckResult::UpToDate;
            }
        }
        let found = match self.fetch_update().await {
            Ok(f) => f,
            Err(message) => return CheckResult::Failed { message },
        };
        self.update(|s| s.last_checked_at = Some(now()));
        match found {
            Some(u) if manual || st.skipped_version.as_deref().is_none_or(|sk| compare_versions(&u.version, sk) == Ordering::Greater) => {
                CheckResult::Update { update: u }
            }
            _ => CheckResult::UpToDate,
        }
    }

    async fn fetch_update(&self) -> Result<Option<UpdateInfo>, String> {
        let (os, arch) = platform();
        let mut url = url::Url::parse(&format!("{}/api/v1/client/{}/update", self.base, self.slug)).map_err(|e| e.to_string())?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("version", &self.version);
            if let Some(os) = os {
                q.append_pair("os", os);
            }
            if let Some(arch) = arch {
                q.append_pair("arch", arch);
            }
        }
        let res = self.client()?.get(url).send().await.map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("FlowHub {}", res.status()));
        }
        let bytes = res.bytes().await.map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        // The server decides; null means "nothing to offer for this OS/CPU".
        if v["update_available"].as_bool() != Some(true) {
            return Ok(None);
        }
        let latest = &v["latest"];
        let Some(version) = latest["version"].as_str() else { return Ok(None) };
        let release_url = latest["release_url"].as_str().or(v["page_url"].as_str()).unwrap_or_default();
        Ok(Some(UpdateInfo {
            version: version.to_string(),
            changelog: latest["changelog_md"].as_str().unwrap_or_default().to_string(),
            release_url: release_url.to_string(),
        }))
    }

    /// Goes through the proxy the system or the environment (HTTPS_PROXY) names, like a browser.
    /// Trusts the system certificate store on top of the bundled roots: a company proxy that
    /// inspects TLS re-signs flowhub.im with the company's own CA, which only that store knows.
    /// With the bundled roots alone the install notice and the update check never got out there.
    fn client(&self) -> Result<reqwest::Client, String> {
        crate::backend::tls::install_provider();
        reqwest::Client::builder()
            .tls_built_in_native_certs(true)
            .timeout(TIMEOUT)
            .connect_timeout(TIMEOUT)
            .user_agent(format!("FlowDrive/{}", self.version))
            .build()
            .map_err(|e| e.to_string())
    }

    fn update(&self, f: impl FnOnce(&mut HubState)) {
        let mut s = self.state.lock().unwrap();
        f(&mut s);
        // A failed write only means the question or the notice comes again.
        let _ = self.store.write(FILE, &*s);
    }
}

/// Only FlowHub's own https pages may be opened in the browser.
pub fn is_release_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str() == Some("flowhub.im"))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// FlowHub's rule: a leading `v` and `+build` are ignored, missing parts are
/// 0, numeric parts compare as numbers, a pre-release (`-beta`) is lower
/// than the release.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    fn split(v: &str) -> (Vec<&str>, Option<Vec<&str>>) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let v = v.split('+').next().unwrap_or("");
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p.split('.').collect())),
            None => (v, None),
        };
        (core.split('.').collect(), pre)
    }
    fn parts(a: &[&str], b: &[&str], missing: &str) -> Ordering {
        for i in 0..a.len().max(b.len()) {
            let (x, y) = (a.get(i).copied().unwrap_or(missing), b.get(i).copied().unwrap_or(missing));
            let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => x.cmp(y),
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    }
    let ((ca, pa), (cb, pb)) = (split(a), split(b));
    parts(&ca, &cb, "0").then_with(|| match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            // A longer pre-release with an equal prefix is the later one.
            let n = x.len().min(y.len());
            parts(&x[..n], &y[..n], "").then(x.len().cmp(&y.len()))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Records requests and answers from a script.
    #[derive(Default)]
    struct Fake {
        requests: StdMutex<Vec<(String, String, String)>>, // method, target, body
        install_status: StdMutex<u16>,
        update: StdMutex<serde_json::Value>,
    }

    async fn serve() -> (String, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        *fake.install_status.lock().unwrap() = 204;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let f = fake.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let f = f.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let (head, body) = loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        if let Some((h, b)) = text.split_once("\r\n\r\n") {
                            let len = h.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                            if b.len() >= len || n == 0 {
                                break (h.to_string(), b.to_string());
                            }
                        } else if n == 0 {
                            return;
                        }
                    };
                    let mut first = head.lines().next().unwrap_or("").split(' ');
                    let (method, target) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                    f.requests.lock().unwrap().push((method.clone(), target.clone(), body));
                    let (status, payload) = if method == "POST" && target == "/api/v1/installs" {
                        (*f.install_status.lock().unwrap(), String::new())
                    } else {
                        (200, f.update.lock().unwrap().to_string())
                    };
                    let reason = if status == 204 { "No Content" } else { "OK" };
                    let res = format!("HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}", payload.len());
                    let _ = sock.write_all(res.as_bytes()).await;
                });
            }
        });
        (base, fake)
    }

    fn update_body(latest: &str, available: bool) -> serde_json::Value {
        serde_json::json!({
            "slug": "flowdrive", "page_url": "https://flowhub.im/apps/flowdrive", "update_available": available,
            "latest": { "version": latest, "changelog_md": "- faster", "release_url": format!("https://flowhub.im/apps/flowdrive/v/{latest}"), "files": [] }
        })
    }

    #[test]
    fn versions_follow_the_server_rule() {
        use Ordering::*;
        assert_eq!(compare_versions("1.2.0", "1.10.0"), Less);
        assert_eq!(compare_versions("1.2", "1.2.0"), Equal);
        assert_eq!(compare_versions("v1.2.0+5", "1.2.0"), Equal);
        assert_eq!(compare_versions("1.0.0-beta", "1.0.0"), Less);
        assert_eq!(compare_versions("1.0.0-beta.2", "1.0.0-beta.10"), Less);
        assert_eq!(compare_versions("1.0.0-beta", "1.0.0-beta.1"), Less);
        assert_eq!(compare_versions("0.3.0", "0.2.0"), Greater);
    }

    #[test]
    fn only_flowhub_https_pages_open() {
        assert!(is_release_url("https://flowhub.im/apps/flowdrive/v/0.3.0"));
        assert!(!is_release_url("http://flowhub.im/apps/flowdrive"));
        assert!(!is_release_url("https://flowhub.im.evil.example/x"));
        assert!(!is_release_url("file:///etc/passwd"));
    }

    #[tokio::test]
    async fn checks_by_default_without_an_answer() {
        let (base, fake) = serve().await;
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
        assert_ne!(hub.check(false).await, CheckResult::Disabled);
        assert!(!fake.requests.lock().unwrap().is_empty(), "the check goes out without asking first");
    }

    #[tokio::test]
    async fn no_update_check_once_turned_off() {
        let (base, fake) = serve().await;
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
        assert!(hub.status().enabled, "on by default");
        assert!(!hub.status().needs_consent, "never asks");
        hub.set_consent(false);
        assert_eq!(hub.check(false).await, CheckResult::Disabled);
        assert!(fake.requests.lock().unwrap().is_empty());
        assert!(!Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base).status().enabled, "the answer is kept on disk");
    }

    #[tokio::test]
    async fn install_notice_goes_out_without_consent() {
        for answer in [None, Some(false), Some(true)] {
            let (base, fake) = serve().await;
            let dir = tempfile::tempdir().unwrap();
            let hub = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
            if let Some(on) = answer {
                hub.set_consent(on);
            }
            assert!(hub.report_install_once().await, "consent = {answer:?}");
            assert_eq!(fake.requests.lock().unwrap().len(), 1);
            assert_eq!(hub.status().enabled, answer != Some(false), "the notice does not change the setting");
        }
    }

    #[tokio::test]
    async fn install_notice_goes_out_once_with_four_values() {
        let (base, fake) = serve().await;
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
        assert!(hub.report_install_once().await);
        assert!(!hub.report_install_once().await);
        assert!(!Hub::with_base(dir.path(), "0.2.0", "flowdrive", &base).report_install_once().await, "not again after an upgrade");
        let reqs = fake.requests.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        let body: serde_json::Value = serde_json::from_str(&reqs[0].2).unwrap();
        let keys: Vec<&str> = body.as_object().unwrap().keys().map(|k| k.as_str()).collect();
        assert!(keys.iter().all(|k| ["slug", "version", "os", "arch"].contains(k)), "{keys:?}");
        assert_eq!(body["slug"], "flowdrive");
        assert_eq!(body["version"], "0.1.0");
    }

    #[tokio::test]
    async fn failed_install_notice_is_retried_next_time() {
        let (base, fake) = serve().await;
        *fake.install_status.lock().unwrap() = 500;
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
        assert!(!hub.report_install_once().await);
        *fake.install_status.lock().unwrap() = 204;
        assert!(Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base).report_install_once().await);
    }

    #[tokio::test]
    async fn update_check_interval_skip_and_manual() {
        let (base, fake) = serve().await;
        *fake.update.lock().unwrap() = update_body("0.2.0", true);
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
        hub.set_consent(true);

        let CheckResult::Update { update } = hub.check(false).await else { panic!("expected an update") };
        assert_eq!(update.version, "0.2.0");
        assert_eq!(update.release_url, "https://flowhub.im/apps/flowdrive/v/0.2.0");
        let target = fake.requests.lock().unwrap()[0].1.clone();
        assert!(target.starts_with("/api/v1/client/flowdrive/update?version=0.1.0"), "{target}");

        // Inside six hours an automatic check does not ask again.
        assert_eq!(hub.check(false).await, CheckResult::UpToDate);
        assert_eq!(fake.requests.lock().unwrap().len(), 1);

        // Skipped: automatic checks stay quiet, the manual one still shows it.
        hub.skip_version("0.2.0");
        let later = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
        later.update(|s| s.last_checked_at = None);
        assert_eq!(later.check(false).await, CheckResult::UpToDate);
        assert!(matches!(later.check(true).await, CheckResult::Update { .. }));

        // A newer one is announced again.
        *fake.update.lock().unwrap() = update_body("0.3.0", true);
        later.update(|s| s.last_checked_at = None);
        assert!(matches!(later.check(false).await, CheckResult::Update { .. }));

        // The server's verdict wins.
        *fake.update.lock().unwrap() = update_body("0.3.0", false);
        assert_eq!(later.check(true).await, CheckResult::UpToDate);
    }

    #[tokio::test]
    async fn manual_check_works_without_consent_and_reports_failure() {
        let (base, fake) = serve().await;
        *fake.update.lock().unwrap() = update_body("0.2.0", true);
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::with_base(dir.path(), "0.1.0", "flowdrive", &base);
        hub.set_consent(false);
        assert!(matches!(hub.check(true).await, CheckResult::Update { .. }));
        let dead = Hub::with_base(dir.path(), "0.1.0", "flowdrive", "http://127.0.0.1:1");
        assert!(matches!(dead.check(true).await, CheckResult::Failed { .. }));
    }
}
