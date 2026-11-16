//! Error type shared by every backend, classified so the UI can explain
//! *why* a connection failed and the VFS knows what is worth retrying.

use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    NotFound,
    Exists,
    NotEmpty,
    PermissionDenied,
    ReadOnly,
    /// Wrong user name / password / key.
    Auth,
    /// DNS failure or connection refused.
    HostUnreachable,
    /// Connection dropped or timed out: worth retrying after reconnecting.
    Network,
    Timeout,
    Tls,
    /// SFTP server key seen for the first time — needs the user's approval.
    HostKeyUnknown,
    /// SFTP server key differs from the approved one.
    HostKeyMismatch,
    InvalidConfig,
    Unsupported,
    Other,
}

#[derive(Debug, Clone)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    /// SHA256 fingerprint for HostKeyUnknown / HostKeyMismatch.
    pub fingerprint: Option<String>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), fingerprint: None }
    }
    pub fn not_found(p: &str) -> Self {
        Self::new(ErrorKind::NotFound, format!("not found: {p}"))
    }
    pub fn network(m: impl fmt::Display) -> Self {
        Self::new(ErrorKind::Network, m.to_string())
    }
    pub fn other(m: impl fmt::Display) -> Self {
        Self::new(ErrorKind::Other, m.to_string())
    }
    pub fn config(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidConfig, m)
    }
    /// The connection (not the request) failed: reconnect and try again.
    /// Includes "host unreachable" so a drive survives a server restart.
    pub fn retryable(&self) -> bool {
        matches!(self.kind, ErrorKind::Network | ErrorKind::Timeout | ErrorKind::HostUnreachable)
    }

    /// Classify a free-form transport error message.
    pub fn classify_io(e: &std::io::Error) -> Self {
        use std::io::ErrorKind as K;
        let kind = match e.kind() {
            K::NotFound => ErrorKind::NotFound,
            K::PermissionDenied => ErrorKind::PermissionDenied,
            K::AlreadyExists => ErrorKind::Exists,
            K::ConnectionRefused | K::AddrNotAvailable => ErrorKind::HostUnreachable,
            K::TimedOut => ErrorKind::Timeout,
            K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe | K::UnexpectedEof | K::NotConnected => {
                ErrorKind::Network
            }
            _ => ErrorKind::Other,
        };
        Self::new(kind, e.to_string())
    }

    pub fn from_reqwest(e: &reqwest::Error) -> Self {
        let msg = format!("{e}");
        let chain = error_chain(e);
        if e.is_timeout() {
            return Self::new(ErrorKind::Timeout, msg);
        }
        let low = chain.to_lowercase();
        if low.contains("certificate") || low.contains("tls") || low.contains("handshake") {
            return Self::new(ErrorKind::Tls, chain);
        }
        if e.is_connect() {
            if low.contains("dns") || low.contains("resolve") || low.contains("refused") || low.contains("nodename") {
                return Self::new(ErrorKind::HostUnreachable, chain);
            }
            return Self::new(ErrorKind::Network, chain);
        }
        if e.is_request() || e.is_body() {
            return Self::new(ErrorKind::Network, chain);
        }
        Self::new(ErrorKind::Other, chain)
    }

    pub fn from_status(status: u16, what: &str) -> Self {
        let kind = match status {
            401 => ErrorKind::Auth,
            403 => ErrorKind::PermissionDenied,
            404 => ErrorKind::NotFound,
            405 | 412 => ErrorKind::Exists,
            409 => ErrorKind::NotFound, // parent collection missing
            423 => ErrorKind::PermissionDenied,
            500..=599 if status == 502 || status == 503 || status == 504 => ErrorKind::Network,
            _ => ErrorKind::Other,
        };
        Self::new(kind, format!("{what}: HTTP {status}"))
    }
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut cur = e.source();
    while let Some(c) = cur {
        let t = c.to_string();
        if !s.contains(&t) {
            s.push_str(": ");
            s.push_str(&t);
        }
        cur = c.source();
    }
    s
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::classify_io(&e)
    }
}
