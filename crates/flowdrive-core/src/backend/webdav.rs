//! WebDAV client (Nextcloud, NAS): PROPFIND / GET Range / PUT / MKCOL / MOVE / DELETE.

use super::{Entry, Progress, RemoteFs};
use crate::config::{DriveConfig, Secrets};
use crate::error::{Error, ErrorKind, Result};
use crate::path;
use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::{Method, StatusCode};
use std::path::Path;
use std::time::{Duration, SystemTime};
use url::Url;

const SEG: &AsciiSet = &CONTROLS
    .add(b' ').add(b'"').add(b'#').add(b'%').add(b'<').add(b'>').add(b'?')
    .add(b'`').add(b'{').add(b'}').add(b'/').add(b'\\').add(b'^').add(b'|').add(b'[').add(b']');

pub struct WebDavFs {
    cfg: DriveConfig,
    secrets: Secrets,
    client: reqwest::Client,
    base: Url,
}

impl WebDavFs {
    pub fn new(cfg: DriveConfig, secrets: Secrets) -> Result<Self> {
        let mut base = Url::parse(cfg.url.trim()).map_err(|e| Error::config(format!("url: {e}")))?;
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let client = super::http::client(&cfg)?;
        Ok(Self { cfg, secrets, client, base })
    }

    fn url(&self, p: &str, dir: bool) -> Url {
        let full = path::under_root(&self.cfg.remote_root, p);
        let enc: Vec<String> = full
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| utf8_percent_encode(s, SEG).to_string())
            .collect();
        let mut rel = enc.join("/");
        if dir && !rel.is_empty() {
            rel.push('/');
        }
        self.base.join(&rel).unwrap_or_else(|_| self.base.clone())
    }

    fn req(&self, m: Method, u: Url) -> reqwest::RequestBuilder {
        let r = self.client.request(m, u);
        if self.cfg.username.is_empty() {
            r
        } else {
            r.basic_auth(&self.cfg.username, Some(&self.secrets.password))
        }
    }

    async fn propfind(&self, p: &str, depth: &str) -> Result<Vec<(String, Entry)>> {
        let body = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#;
        let u = self.url(p, depth == "1");
        let resp = self
            .req(Method::from_bytes(b"PROPFIND").unwrap(), u)
            .header("Depth", depth)
            .header("Content-Type", "application/xml; charset=utf-8")
            .timeout(Duration::from_secs(30))
            .body(body)
            .send()
            .await
            .map_err(|e| Error::from_reqwest(&e))?;
        let st = resp.status();
        if st != StatusCode::MULTI_STATUS && !st.is_success() {
            return Err(Error::from_status(st.as_u16(), "PROPFIND"));
        }
        let text = resp.text().await.map_err(|e| Error::from_reqwest(&e))?;
        parse_multistatus(&text)
    }
}

/// Parse a PROPFIND multistatus body into (decoded href path, entry).
pub fn parse_multistatus(xml: &str) -> Result<Vec<(String, Entry)>> {
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(true);
    let mut out = Vec::new();
    let (mut href, mut is_dir, mut size, mut modified, mut ok) = (String::new(), false, 0u64, SystemTime::UNIX_EPOCH, true);
    let mut cur = String::new();
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.local_name().as_ref() == b"collection" => is_dir = true,
            Ok(Event::Start(e)) => {
                cur = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if cur == "response" {
                    href.clear();
                    is_dir = false;
                    size = 0;
                    modified = SystemTime::UNIX_EPOCH;
                    ok = true;
                }
            }
            Ok(Event::Text(t)) => {
                let v = t.decode().map(|c| c.into_owned()).unwrap_or_default();
                let v = quick_xml::escape::unescape(&v).map(|c| c.into_owned()).unwrap_or(v);
                match cur.as_str() {
                    "href" => href.push_str(&v),
                    "getcontentlength" => size = v.trim().parse().unwrap_or(0),
                    "getlastmodified" => {
                        if let Ok(d) = chrono::DateTime::parse_from_rfc2822(v.trim()) {
                            modified = SystemTime::from(d);
                        }
                    }
                    // A propstat with 404 only means a property is missing; ignore.
                    "status" => {
                        let _ = ok;
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let n = e.local_name();
                if n.as_ref() == b"response" && ok && !href.is_empty() {
                    let raw = if let Ok(u) = Url::parse(&href) { u.path().to_string() } else { href.clone() };
                    let decoded = percent_decode_str(&raw).decode_utf8_lossy().to_string();
                    let name = path::file_name(&decoded);
                    out.push((decoded, Entry { name, is_dir, size: if is_dir { 0 } else { size }, modified }));
                }
                cur.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(Error::other(format!("PROPFIND parse: {e}"))),
            _ => {}
        }
    }
    Ok(out)
}

fn check(st: StatusCode, what: &str) -> Result<()> {
    if st.is_success() {
        Ok(())
    } else {
        Err(Error::from_status(st.as_u16(), what))
    }
}

#[async_trait]
impl RemoteFs for WebDavFs {
    async fn connect(&self) -> Result<()> {
        let e = self.stat("/").await?;
        if !e.is_dir {
            return Err(Error::config("URL is not a folder"));
        }
        Ok(())
    }
    async fn reset(&self) {}

    async fn stat(&self, p: &str) -> Result<Entry> {
        let mut v = self.propfind(p, "0").await?;
        let (_, mut e) = v.pop().ok_or_else(|| Error::not_found(p))?;
        e.name = path::file_name(p);
        Ok(e)
    }

    async fn list(&self, p: &str) -> Result<Vec<Entry>> {
        let own = path::normalize(self.url(p, true).path());
        let own = percent_decode_str(&own).decode_utf8_lossy().to_string();
        let all = self.propfind(p, "1").await?;
        Ok(all
            .into_iter()
            .filter(|(href, _)| path::normalize(href) != own)
            .map(|(_, e)| e)
            .filter(|e| !e.name.is_empty())
            .collect())
    }

    async fn read_range(&self, p: &str, offset: u64, len: u64) -> Result<Bytes> {
        if len == 0 {
            return Ok(Bytes::new());
        }
        let resp = self
            .req(Method::GET, self.url(p, false))
            .header("Range", format!("bytes={}-{}", offset, offset + len - 1))
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| Error::from_reqwest(&e))?;
        let st = resp.status();
        if st == StatusCode::RANGE_NOT_SATISFIABLE {
            return Ok(Bytes::new());
        }
        check(st, "GET")?;
        let full = st == StatusCode::OK; // server ignored Range
        let b = resp.bytes().await.map_err(|e| Error::from_reqwest(&e))?;
        if full {
            let s = (offset as usize).min(b.len());
            let e = (s + len as usize).min(b.len());
            return Ok(b.slice(s..e));
        }
        Ok(b)
    }

    async fn upload(&self, p: &str, local: &Path, size: u64, progress: Progress<'_>) -> Result<()> {
        let f = tokio::fs::File::open(local).await?;
        let sent = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u64>();
        let s2 = sent.clone();
        let stream = tokio_util::io::ReaderStream::with_capacity(f, 256 * 1024).map(move |c| {
            if let Ok(b) = &c {
                let n = s2.fetch_add(b.len() as u64, std::sync::atomic::Ordering::Relaxed) + b.len() as u64;
                let _ = tx.send(n);
            }
            c
        });
        let fut = self
            .req(Method::PUT, self.url(p, false))
            .header("Content-Length", size)
            .body(reqwest::Body::wrap_stream(stream))
            .send();
        tokio::pin!(fut);
        let resp = loop {
            tokio::select! {
                r = &mut fut => break r,
                Some(n) = rx.recv() => progress(n),
            }
        };
        let resp = resp.map_err(|e| Error::from_reqwest(&e))?;
        check(resp.status(), "PUT")?;
        progress(size);
        Ok(())
    }

    async fn mkdir(&self, p: &str) -> Result<()> {
        let r = self
            .req(Method::from_bytes(b"MKCOL").unwrap(), self.url(p, true))
            .send()
            .await
            .map_err(|e| Error::from_reqwest(&e))?;
        check(r.status(), "MKCOL")
    }

    async fn remove_file(&self, p: &str) -> Result<()> {
        let r = self.req(Method::DELETE, self.url(p, false)).send().await.map_err(|e| Error::from_reqwest(&e))?;
        check(r.status(), "DELETE")
    }

    async fn remove_dir(&self, p: &str) -> Result<()> {
        if !self.list(p).await?.is_empty() {
            return Err(Error::new(ErrorKind::NotEmpty, "directory not empty"));
        }
        let r = self.req(Method::DELETE, self.url(p, true)).send().await.map_err(|e| Error::from_reqwest(&e))?;
        check(r.status(), "DELETE")
    }

    async fn rename(&self, from: &str, to: &str) -> Result<()> {
        let is_dir = self.stat(from).await.map(|e| e.is_dir).unwrap_or(false);
        let r = self
            .req(Method::from_bytes(b"MOVE").unwrap(), self.url(from, is_dir))
            .header("Destination", self.url(to, is_dir).as_str())
            .header("Overwrite", "T")
            .send()
            .await
            .map_err(|e| Error::from_reqwest(&e))?;
        check(r.status(), "MOVE")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_nextcloud_style() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
 <d:response><d:href>/dav/files/me/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getlastmodified>Mon, 16 Nov 2026 05:35:00 GMT</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
 <d:response><d:href>/dav/files/me/%ED%95%9C%EA%B8%80%20a.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>12</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let v = parse_multistatus(xml).unwrap();
        assert_eq!(v.len(), 2);
        assert!(v[0].1.is_dir);
        assert_eq!(v[1].1.name, "한글 a.txt");
        assert_eq!(v[1].1.size, 12);
    }
}
