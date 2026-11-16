//! S3-compatible object storage as a folder tree (`/` delimiter, `dir/`
//! marker objects for empty folders, multipart upload for big files).

use super::{Entry, Progress, RemoteFs};
use crate::config::{DriveConfig, Secrets};
use crate::error::{Error, ErrorKind, Result};
use crate::path;
use async_trait::async_trait;
use bytes::Bytes;
use rusty_s3::actions::{ListObjectsV2, S3Action};
use rusty_s3::{Bucket, Credentials, UrlStyle};
use std::path::Path;
use std::time::{Duration, SystemTime};
use tokio::io::AsyncReadExt;

const SIGN: Duration = Duration::from_secs(600);
pub const PART: u64 = 8 * 1024 * 1024;

pub struct S3Fs {
    cfg: DriveConfig,
    client: reqwest::Client,
    bucket: Bucket,
    creds: Credentials,
    prefix: String,
}

fn ts(s: &Option<String>) -> SystemTime {
    s.as_deref()
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .map(SystemTime::from)
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

impl S3Fs {
    pub fn new(cfg: DriveConfig, secrets: Secrets) -> Result<Self> {
        let endpoint = url::Url::parse(cfg.endpoint.trim()).map_err(|e| Error::config(format!("endpoint: {e}")))?;
        let style = if cfg.path_style { UrlStyle::Path } else { UrlStyle::VirtualHost };
        let region = if cfg.region.trim().is_empty() { "us-east-1".to_string() } else { cfg.region.trim().to_string() };
        let bucket = Bucket::new(endpoint, style, cfg.bucket.trim().to_string(), region)
            .map_err(|e| Error::config(format!("bucket: {e}")))?;
        let creds = Credentials::new(cfg.username.trim(), secrets.password.trim());
        let root = path::normalize(&cfg.remote_root);
        let prefix = if root == "/" { String::new() } else { format!("{}/", root.trim_start_matches('/')) };
        let client = super::http::client(&cfg)?;
        Ok(Self { cfg, client, bucket, creds, prefix })
    }

    /// Object key for a drive path (no leading slash).
    fn key(&self, p: &str) -> String {
        let n = path::normalize(p);
        format!("{}{}", self.prefix, n.trim_start_matches('/'))
    }
    fn dir_prefix(&self, p: &str) -> String {
        let k = self.key(p);
        if k.is_empty() || k.ends_with('/') { k } else { format!("{k}/") }
    }

    async fn send(&self, r: reqwest::RequestBuilder, what: &str) -> Result<reqwest::Response> {
        let resp = r.send().await.map_err(|e| Error::from_reqwest(&e))?;
        let st = resp.status();
        if st.is_success() || st.as_u16() == 206 {
            return Ok(resp);
        }
        let body = resp.text().await.unwrap_or_default();
        let mut e = Error::from_status(st.as_u16(), what);
        if body.contains("SignatureDoesNotMatch") || body.contains("InvalidAccessKeyId") || body.contains("AccessDenied") && st.as_u16() == 403 && what == "list" {
            e.kind = ErrorKind::Auth;
        }
        if body.contains("NoSuchBucket") {
            e.kind = ErrorKind::InvalidConfig;
            e.message = format!("bucket not found: {}", self.cfg.bucket);
        }
        Err(e)
    }

    async fn list_raw(&self, prefix: &str, delimiter: bool, max: Option<usize>) -> Result<(Vec<rusty_s3::actions::list_objects_v2::ListObjectsContent>, Vec<String>)> {
        let mut token: Option<String> = None;
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        loop {
            let mut a: ListObjectsV2 = self.bucket.list_objects_v2(Some(&self.creds));
            if !prefix.is_empty() {
                a.with_prefix(prefix.to_string());
            }
            if delimiter {
                a.with_delimiter("/");
            }
            if let Some(m) = max {
                a.with_max_keys(m);
            }
            if let Some(t) = &token {
                a.with_continuation_token(t.clone());
            }
            let url = a.sign(SIGN);
            let text = self
                .send(self.client.get(url).timeout(Duration::from_secs(30)), "list")
                .await?
                .text()
                .await
                .map_err(|e| Error::from_reqwest(&e))?;
            let r = ListObjectsV2::parse_response(&text).map_err(|e| Error::other(format!("list parse: {e}")))?;
            files.extend(r.contents);
            dirs.extend(r.common_prefixes.into_iter().map(|c| c.prefix));
            match r.next_continuation_token {
                Some(t) if max.is_none() => token = Some(t),
                _ => break,
            }
        }
        Ok((files, dirs))
    }

    async fn head(&self, key: &str) -> Result<Option<Entry>> {
        let url = self.bucket.head_object(Some(&self.creds), key).sign(SIGN);
        let resp = self.client.head(url).timeout(Duration::from_secs(20)).send().await.map_err(|e| Error::from_reqwest(&e))?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(Error::from_status(resp.status().as_u16(), "head"));
        }
        let h = resp.headers();
        let size = h.get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
        let modified = h
            .get("last-modified")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| chrono::DateTime::parse_from_rfc2822(v).ok())
            .map(SystemTime::from)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        Ok(Some(Entry { name: path::file_name(key), is_dir: false, size, modified }))
    }

    async fn put_bytes(&self, key: &str, body: Vec<u8>) -> Result<()> {
        let url = self.bucket.put_object(Some(&self.creds), key).sign(SIGN);
        let len = body.len();
        self.send(self.client.put(url).header("content-length", len).body(body), "put").await.map(|_| ())
    }

    async fn copy(&self, from_key: &str, to_key: &str) -> Result<()> {
        let mut a = self.bucket.put_object(Some(&self.creds), to_key);
        let src = format!("/{}/{}", self.bucket.name(), percent_encoding::utf8_percent_encode(from_key, percent_encoding::NON_ALPHANUMERIC).to_string().replace("%2F", "/"));
        a.headers_mut().insert("x-amz-copy-source", src.clone());
        let url = a.sign(SIGN);
        self.send(self.client.put(url).header("x-amz-copy-source", src).header("content-length", 0), "copy").await.map(|_| ())
    }

    async fn delete_key(&self, key: &str) -> Result<()> {
        let url = self.bucket.delete_object(Some(&self.creds), key).sign(SIGN);
        self.send(self.client.delete(url), "delete").await.map(|_| ())
    }

    async fn multipart(&self, key: &str, local: &Path, size: u64, progress: Progress<'_>) -> Result<()> {
        // Keep under the 10,000 part limit.
        let part = PART.max(size.div_ceil(9_000));
        let url = self.bucket.create_multipart_upload(Some(&self.creds), key).sign(SIGN);
        let text = self.send(self.client.post(url).header("content-length", 0), "multipart").await?.text().await.map_err(|e| Error::from_reqwest(&e))?;
        let created = rusty_s3::actions::CreateMultipartUpload::parse_response(&text).map_err(|e| Error::other(format!("multipart: {e}")))?;
        let upload_id = created.upload_id().to_string();
        let res: Result<Vec<String>> = async {
            let mut f = tokio::fs::File::open(local).await?;
            let mut etags = Vec::new();
            let mut sent = 0u64;
            let mut n: u16 = 1;
            loop {
                let mut buf = Vec::with_capacity(part as usize);
                (&mut f).take(part).read_to_end(&mut buf).await?;
                if buf.is_empty() {
                    break;
                }
                let len = buf.len() as u64;
                let url = self.bucket.upload_part(Some(&self.creds), key, n, &upload_id).sign(SIGN);
                let mut tries = 0;
                let resp = loop {
                    match self.send(self.client.put(url.clone()).body(buf.clone()), "upload part").await {
                        Ok(r) => break r,
                        Err(e) if e.retryable() && tries < 3 => {
                            tries += 1;
                            tokio::time::sleep(Duration::from_millis(500 << tries)).await;
                        }
                        Err(e) => return Err(e),
                    }
                };
                let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                etags.push(etag);
                sent += len;
                progress(sent);
                n += 1;
            }
            Ok(etags)
        }
        .await;
        match res {
            Ok(etags) => {
                let a = self.bucket.complete_multipart_upload(Some(&self.creds), key, &upload_id, etags.iter().map(|s| s.as_str()));
                let url = a.sign(SIGN);
                let body = a.body();
                self.send(self.client.post(url).body(body), "complete").await.map(|_| ())
            }
            Err(e) => {
                let url = self.bucket.abort_multipart_upload(Some(&self.creds), key, &upload_id).sign(SIGN);
                let _ = self.client.delete(url).send().await;
                Err(e)
            }
        }
    }
}

#[async_trait]
impl RemoteFs for S3Fs {
    async fn connect(&self) -> Result<()> {
        self.list_raw(&self.prefix, true, Some(1)).await.map(|_| ())
    }
    async fn reset(&self) {}

    async fn stat(&self, p: &str) -> Result<Entry> {
        let np = path::normalize(p);
        if np == "/" {
            return Ok(Entry::dir(""));
        }
        let file = self.head(&self.key(&np)).await?;
        if let Some(e) = &file {
            if e.size > 0 {
                return Ok(e.clone());
            }
        }
        // Folder: a "dir/" marker object or anything below the prefix.
        let marker = self.head(&self.dir_prefix(&np)).await.ok().flatten().is_some();
        if marker {
            return Ok(Entry::dir(path::file_name(&np)));
        }
        let (f, d) = self.list_raw(&self.dir_prefix(&np), true, Some(1)).await?;
        if !f.is_empty() || !d.is_empty() {
            return Ok(Entry::dir(path::file_name(&np)));
        }
        if let Some(e) = file {
            return Ok(e); // empty file
        }
        Err(Error::not_found(p))
    }

    async fn list(&self, p: &str) -> Result<Vec<Entry>> {
        let prefix = self.dir_prefix(p);
        let (files, dirs) = self.list_raw(&prefix, true, None).await?;
        let mut out: Vec<Entry> = dirs
            .iter()
            .map(|d| d[prefix.len()..].trim_end_matches('/').to_string())
            .filter(|n| !n.is_empty())
            .map(Entry::dir)
            .collect();
        for o in files {
            let name = o.key[prefix.len().min(o.key.len())..].to_string();
            if name.is_empty() || name.ends_with('/') {
                continue; // folder marker
            }
            out.push(Entry { name, is_dir: false, size: o.size.unwrap_or(0), modified: ts(&o.last_modified) });
        }
        Ok(out)
    }

    async fn read_range(&self, p: &str, offset: u64, len: u64) -> Result<Bytes> {
        if len == 0 {
            return Ok(Bytes::new());
        }
        let url = self.bucket.get_object(Some(&self.creds), &self.key(p)).sign(SIGN);
        let r = self
            .client
            .get(url)
            .header("Range", format!("bytes={}-{}", offset, offset + len - 1))
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| Error::from_reqwest(&e))?;
        if r.status().as_u16() == 416 {
            return Ok(Bytes::new());
        }
        if !r.status().is_success() {
            return Err(Error::from_status(r.status().as_u16(), "get"));
        }
        r.bytes().await.map_err(|e| Error::from_reqwest(&e))
    }

    async fn upload(&self, p: &str, local: &Path, size: u64, progress: Progress<'_>) -> Result<()> {
        let key = self.key(p);
        if size >= PART {
            return self.multipart(&key, local, size, progress).await;
        }
        let body = tokio::fs::read(local).await?;
        self.put_bytes(&key, body).await?;
        progress(size);
        Ok(())
    }

    async fn mkdir(&self, p: &str) -> Result<()> {
        self.put_bytes(&self.dir_prefix(p), Vec::new()).await
    }

    async fn remove_file(&self, p: &str) -> Result<()> {
        self.delete_key(&self.key(p)).await
    }

    async fn remove_dir(&self, p: &str) -> Result<()> {
        let prefix = self.dir_prefix(p);
        let (files, dirs) = self.list_raw(&prefix, true, Some(2)).await?;
        if !dirs.is_empty() || files.iter().any(|o| o.key != prefix) {
            return Err(Error::new(ErrorKind::NotEmpty, "directory not empty"));
        }
        self.delete_key(&prefix).await
    }

    async fn rename(&self, from: &str, to: &str) -> Result<()> {
        let src = self.key(from);
        if self.head(&src).await?.is_some() {
            self.copy(&src, &self.key(to)).await?;
            return self.delete_key(&src).await;
        }
        // Folder: copy every object below it.
        let (sp, dp) = (self.dir_prefix(from), self.dir_prefix(to));
        let (files, _) = self.list_raw(&sp, false, None).await?;
        if files.is_empty() {
            return Err(Error::not_found(from));
        }
        for o in &files {
            self.copy(&o.key, &format!("{}{}", dp, &o.key[sp.len()..])).await?;
        }
        for o in &files {
            self.delete_key(&o.key).await?;
        }
        Ok(())
    }
}
