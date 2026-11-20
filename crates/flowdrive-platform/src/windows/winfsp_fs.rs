//! WinFsp file system over `DriveFs`: translates Windows I/O requests into
//! `DriveFs` calls. Caching, read-ahead, the upload queue, reconnects and the
//! fast offline failure all live in `DriveFs`; this file only translates.
//!
//! Callbacks run synchronously on WinFsp dispatcher threads (not tokio
//! threads), so they drive `DriveFs` futures with the runtime handle captured
//! at mount time.

use flowdrive_core::error::{Error, ErrorKind};
use flowdrive_core::path;
use flowdrive_core::vfs::{DriveFs, StagedFile};
use std::ffi::c_void;
use std::os::windows::fs::FileExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use winfsp::filesystem::{
    DirBuffer, DirInfo, DirMarker, FileInfo, FileSecurity, FileSystemContext, OpenFileInfo, VolumeInfo, WideNameInfo,
};
use winfsp::{FspError, U16CStr};

// NTSTATUS values (ntstatus.h).
const STATUS_OBJECT_NAME_NOT_FOUND: i32 = 0xC000_0034_u32 as i32;
const STATUS_OBJECT_NAME_COLLISION: i32 = 0xC000_0035_u32 as i32;
const STATUS_DIRECTORY_NOT_EMPTY: i32 = 0xC000_0101_u32 as i32;
const STATUS_MEDIA_WRITE_PROTECTED: i32 = 0xC000_00A2_u32 as i32;
const STATUS_ACCESS_DENIED: i32 = 0xC000_0022_u32 as i32;
const STATUS_NETWORK_UNREACHABLE: i32 = 0xC000_023C_u32 as i32;
const STATUS_NOT_SUPPORTED: i32 = 0xC000_00BB_u32 as i32;
const STATUS_UNEXPECTED_IO_ERROR: i32 = 0xC000_00E9_u32 as i32;
const STATUS_END_OF_FILE: i32 = 0xC000_0011_u32 as i32;
const STATUS_FILE_IS_A_DIRECTORY: i32 = 0xC000_00BA_u32 as i32;
const STATUS_NOT_A_DIRECTORY: i32 = 0xC000_0103_u32 as i32;

const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_DIRECTORY_FILE: u32 = 0x1;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FSP_CLEANUP_DELETE: u32 = 0x1;

/// Owner/group Administrators, full access for SYSTEM, Administrators and Everyone:
/// the remote side has no Windows ACLs, so every file gets the same descriptor.
const SDDL: &str = "O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;WD)";

type FspResult<T> = winfsp::Result<T>;

fn st(code: i32) -> FspError {
    FspError::NTSTATUS(code)
}

pub(crate) fn nt(e: Error) -> FspError {
    st(match e.kind {
        ErrorKind::NotFound => STATUS_OBJECT_NAME_NOT_FOUND,
        ErrorKind::Exists => STATUS_OBJECT_NAME_COLLISION,
        ErrorKind::NotEmpty => STATUS_DIRECTORY_NOT_EMPTY,
        ErrorKind::ReadOnly => STATUS_MEDIA_WRITE_PROTECTED,
        ErrorKind::PermissionDenied | ErrorKind::Auth => STATUS_ACCESS_DENIED,
        ErrorKind::Network | ErrorKind::Timeout | ErrorKind::HostUnreachable => STATUS_NETWORK_UNREACHABLE,
        ErrorKind::Unsupported => STATUS_NOT_SUPPORTED,
        _ => STATUS_UNEXPECTED_IO_ERROR,
    })
}

/// SystemTime → FILETIME (100 ns ticks since 1601-01-01).
fn filetime(t: SystemTime) -> u64 {
    let d = t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    (d.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(d.subsec_nanos() / 100)
}

fn fill(info: &mut FileInfo, is_dir: bool, size: u64, modified: SystemTime, read_only: bool) {
    let mut attr = if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    if read_only && !is_dir {
        attr = (attr & !FILE_ATTRIBUTE_NORMAL) | FILE_ATTRIBUTE_READONLY;
    }
    let t = filetime(modified);
    info.file_attributes = attr;
    info.reparse_tag = 0;
    info.file_size = if is_dir { 0 } else { size };
    info.allocation_size = if is_dir { 0 } else { size.div_ceil(4096) * 4096 };
    info.creation_time = t;
    info.last_access_time = t;
    info.last_write_time = t;
    info.change_time = t;
    info.index_number = 0;
    info.hard_links = 0;
    info.ea_size = 0;
}

fn attributes(is_dir: bool, read_only: bool) -> u32 {
    let mut i = FileInfo::default();
    fill(&mut i, is_dir, 0, SystemTime::UNIX_EPOCH, read_only);
    i.file_attributes
}

/// `\Folder\File` (UTF-16 from WinFsp) → `/Folder/File` (NFC, core format).
fn core_path(name: &U16CStr) -> String {
    use unicode_normalization::UnicodeNormalization;
    let s: String = name.to_string_lossy().replace('\\', "/").nfc().collect();
    path::normalize(&s)
}

/// Pick the server's spelling of `wanted` among `names`: an exact match wins,
/// otherwise the first case-insensitive one.
fn pick_name<'a>(names: impl IntoIterator<Item = &'a str> + Clone, wanted: &str) -> Option<&'a str> {
    if let Some(n) = names.clone().into_iter().find(|n| *n == wanted) {
        return Some(n);
    }
    let low = wanted.to_lowercase();
    names.into_iter().find(|n| n.to_lowercase() == low)
}

/// The security descriptor in self-relative form, built once per mount.
fn security_descriptor() -> std::result::Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    let sddl: Vec<u16> = SDDL.encode_utf16().chain(std::iter::once(0)).collect();
    let mut psd: *mut c_void = std::ptr::null_mut();
    let mut len: u32 = 0;
    // SDDL_REVISION_1 = 1
    let ok = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut psd, &mut len) };
    if ok == 0 || psd.is_null() {
        return Err("security descriptor".into());
    }
    let v = unsafe { std::slice::from_raw_parts(psd as *const u8, len as usize).to_vec() };
    unsafe { LocalFree(psd) };
    Ok(v)
}

/// A file being written: the staging file from `DriveFs::open_write`, kept open.
struct Staged {
    staged: StagedFile,
    file: std::fs::File,
}

struct State {
    path: String,
    size: u64,
    modified: SystemTime,
    write: Option<Staged>,
    dirty: bool,
}

pub struct Handle {
    is_dir: bool,
    state: Mutex<State>,
    dir: DirBuffer,
}

impl Handle {
    fn new(path: String, is_dir: bool, size: u64, modified: SystemTime) -> Self {
        Handle { is_dir, state: Mutex::new(State { path, size, modified, write: None, dirty: false }), dir: DirBuffer::new() }
    }
}

pub struct FlowFs {
    fs: Arc<DriveFs>,
    rt: tokio::runtime::Handle,
    label: String,
    read_only: bool,
    sd: Vec<u8>,
    volume: Mutex<Option<(Instant, u64, u64)>>,
}

impl FlowFs {
    pub fn new(fs: Arc<DriveFs>, rt: tokio::runtime::Handle, label: &str, read_only: bool) -> std::result::Result<Self, String> {
        Ok(FlowFs { fs, rt, label: label.to_string(), read_only, sd: security_descriptor()?, volume: Mutex::new(None) })
    }

    fn run<F: std::future::Future>(&self, f: F) -> F::Output {
        self.rt.block_on(f)
    }

    /// The volume is case-insensitive but servers (FTP, SFTP, S3) usually are
    /// not, and WinFsp sometimes hands us names upper-cased ("\E2E\HELLO.TXT").
    /// Map each existing component to the server's spelling; components that
    /// don't exist (a file being created) are kept as given. Exact paths cost
    /// one (cached) stat; only misses list the parent.
    fn resolve(&self, p: String) -> String {
        if p == "/" {
            return p;
        }
        match self.run(self.fs.stat(&p)) {
            Ok(_) => return p,
            Err(e) if e.kind != ErrorKind::NotFound => return p, // offline etc.: don't add round trips
            Err(_) => {}
        }
        let parent = self.resolve(path::parent(&p));
        let leaf = path::file_name(&p);
        let name = match self.run(self.fs.list(&parent)) {
            Ok(list) => pick_name(list.iter().map(|e| e.name.as_str()), &leaf).map(str::to_string).unwrap_or(leaf),
            Err(_) => leaf,
        };
        path::join(&parent, &name)
    }

    /// Like `resolve`, but keeps the last component exactly as given
    /// (new names, case-only renames).
    fn resolve_parent(&self, p: String) -> String {
        if p == "/" {
            return p;
        }
        path::join(&self.resolve(path::parent(&p)), &path::file_name(&p))
    }

    fn copy_sd(&self, buf: Option<&mut [c_void]>) {
        if let Some(b) = buf {
            if b.len() >= self.sd.len() {
                unsafe { std::ptr::copy_nonoverlapping(self.sd.as_ptr(), b.as_mut_ptr() as *mut u8, self.sd.len()) };
            }
        }
    }

    fn info_of(&self, h: &Handle, s: &State, out: &mut FileInfo) {
        fill(out, h.is_dir, s.size, s.modified, self.read_only);
    }

    /// Make sure the handle has a staging file (copying the current content
    /// unless `truncate`).
    fn ensure_staged(&self, s: &mut State, truncate: bool) -> FspResult<()> {
        if s.write.is_some() && !truncate {
            return Ok(());
        }
        if let Some(old) = s.write.take() {
            drop(old.file);
            let _ = std::fs::remove_file(&old.staged.path);
        }
        let staged = self.run(self.fs.open_write(&s.path, truncate)).map_err(nt)?;
        let file = std::fs::OpenOptions::new().read(true).write(true).open(&staged.path)?;
        let len = file.metadata()?.len();
        s.size = len;
        s.write = Some(Staged { staged, file });
        Ok(())
    }

    /// Hand the staging file to the upload queue.
    fn commit(&self, s: &mut State) -> FspResult<()> {
        if let Some(w) = s.write.take() {
            if s.dirty {
                drop(w.file); // the upload worker reads (and later deletes) the file
                s.dirty = false;
                s.modified = SystemTime::now();
                self.run(self.fs.commit(&s.path, w.staged)).map_err(nt)?;
            } else {
                drop(w.file);
                let _ = std::fs::remove_file(&w.staged.path);
            }
        }
        Ok(())
    }

    fn quota(&self) -> (u64, u64) {
        if let Some((t, total, free)) = *self.volume.lock().unwrap() {
            if t.elapsed() < Duration::from_secs(30) {
                return (total, free);
            }
        }
        let fs = self.fs.clone();
        let q = self.run(async move { tokio::time::timeout(Duration::from_secs(3), fs.quota()).await.ok().flatten() });
        const DEFAULT: u64 = 1 << 40; // 1 TiB when the protocol cannot tell
        let (total, free) = match q {
            Some((free, Some(total))) => (total.max(free), free),
            Some((free, None)) => (free.max(DEFAULT), free),
            None => (DEFAULT, DEFAULT),
        };
        *self.volume.lock().unwrap() = Some((Instant::now(), total, free));
        (total, free)
    }
}

impl FileSystemContext for FlowFs {
    type FileContext = Handle;

    fn get_security_by_name(
        &self,
        file_name: &U16CStr,
        security_descriptor: Option<&mut [c_void]>,
        _reparse_point_resolver: impl FnOnce(&U16CStr) -> Option<FileSecurity>,
    ) -> FspResult<FileSecurity> {
        let p = self.resolve(core_path(file_name));
        let e = self.run(self.fs.stat(&p)).map_err(nt)?;
        self.copy_sd(security_descriptor);
        Ok(FileSecurity { reparse: false, sz_security_descriptor: self.sd.len() as u64, attributes: attributes(e.is_dir, self.read_only) })
    }

    fn open(&self, file_name: &U16CStr, create_options: u32, _granted_access: u32, file_info: &mut OpenFileInfo) -> FspResult<Handle> {
        let p = self.resolve(core_path(file_name));
        let e = self.run(self.fs.stat(&p)).map_err(nt)?;
        if e.is_dir && create_options & FILE_NON_DIRECTORY_FILE != 0 {
            return Err(st(STATUS_FILE_IS_A_DIRECTORY));
        }
        if !e.is_dir && create_options & FILE_DIRECTORY_FILE != 0 {
            return Err(st(STATUS_NOT_A_DIRECTORY));
        }
        let h = Handle::new(p, e.is_dir, e.size, e.modified);
        fill(file_info.as_mut(), e.is_dir, e.size, e.modified, self.read_only);
        Ok(h)
    }

    fn close(&self, context: Handle) {
        // Normally committed in cleanup; this catches anything left over.
        let mut s = context.state.lock().unwrap();
        if let Err(e) = self.commit(&mut s) {
            log::warn!("winfsp close: commit {} failed: {e:?}", s.path);
        }
    }

    fn create(
        &self,
        file_name: &U16CStr,
        create_options: u32,
        _granted_access: u32,
        _file_attributes: u32,
        _security_descriptor: Option<&[c_void]>,
        _allocation_size: u64,
        _extra_buffer: Option<&[u8]>,
        _extra_buffer_is_reparse_point: bool,
        file_info: &mut OpenFileInfo,
    ) -> FspResult<Handle> {
        if self.read_only {
            return Err(st(STATUS_MEDIA_WRITE_PROTECTED));
        }
        let p = self.resolve_parent(core_path(file_name));
        if create_options & FILE_DIRECTORY_FILE != 0 {
            self.run(self.fs.mkdir(&p)).map_err(nt)?;
            let now = SystemTime::now();
            fill(file_info.as_mut(), true, 0, now, self.read_only);
            return Ok(Handle::new(p, true, 0, now));
        }
        let h = Handle::new(p, false, 0, SystemTime::now());
        {
            let mut s = h.state.lock().unwrap();
            self.ensure_staged(&mut s, true)?;
            // A new (even empty) file must reach the server.
            s.dirty = true;
            self.info_of(&h, &s, file_info.as_mut());
        }
        Ok(h)
    }

    fn cleanup(&self, context: &Handle, _file_name: Option<&U16CStr>, flags: u32) {
        let mut s = context.state.lock().unwrap();
        if flags & FSP_CLEANUP_DELETE != 0 {
            if let Some(w) = s.write.take() {
                drop(w.file);
                let _ = std::fs::remove_file(&w.staged.path);
            }
            s.dirty = false;
            let r = if context.is_dir { self.run(self.fs.remove_dir(&s.path)) } else { self.run(self.fs.remove_file(&s.path)) };
            if let Err(e) = r {
                if e.kind != ErrorKind::NotFound {
                    log::warn!("winfsp delete {} failed: {e}", s.path);
                }
            }
            return;
        }
        if s.dirty {
            if let Err(e) = self.commit(&mut s) {
                log::warn!("winfsp cleanup: commit {} failed: {e:?}", s.path);
            }
        }
    }

    fn flush(&self, context: Option<&Handle>, file_info: &mut FileInfo) -> FspResult<()> {
        if let Some(h) = context {
            let s = h.state.lock().unwrap();
            if let Some(w) = &s.write {
                let _ = w.file.sync_data();
            }
            self.info_of(h, &s, file_info);
        }
        Ok(())
    }

    fn get_file_info(&self, context: &Handle, file_info: &mut FileInfo) -> FspResult<()> {
        let s = context.state.lock().unwrap();
        self.info_of(context, &s, file_info);
        Ok(())
    }

    fn get_security(&self, _context: &Handle, security_descriptor: Option<&mut [c_void]>) -> FspResult<u64> {
        self.copy_sd(security_descriptor);
        Ok(self.sd.len() as u64)
    }

    fn overwrite(
        &self,
        context: &Handle,
        _file_attributes: u32,
        _replace_file_attributes: bool,
        _allocation_size: u64,
        _extra_buffer: Option<&[u8]>,
        file_info: &mut FileInfo,
    ) -> FspResult<()> {
        let mut s = context.state.lock().unwrap();
        self.ensure_staged(&mut s, true)?;
        s.size = 0;
        s.dirty = true;
        s.modified = SystemTime::now();
        self.info_of(context, &s, file_info);
        Ok(())
    }

    fn read_directory(&self, context: &Handle, _pattern: Option<&U16CStr>, marker: DirMarker<'_>, buffer: &mut [u8]) -> FspResult<u32> {
        if marker.is_none() {
            let p = context.state.lock().unwrap().path.clone();
            let list = self.run(self.fs.list(&p)).map_err(nt)?;
            let lock = context.dir.acquire(true, None)?;
            let mut di: DirInfo = DirInfo::new();
            if p != "/" {
                for dot in [".", ".."] {
                    di.reset();
                    di.set_name(dot)?;
                    fill(di.file_info_mut(), true, 0, SystemTime::UNIX_EPOCH, self.read_only);
                    lock.write(&mut di)?;
                }
            }
            for e in list {
                di.reset();
                if di.set_name(&e.name).is_err() {
                    continue; // longer than 255 UTF-16 units
                }
                fill(di.file_info_mut(), e.is_dir, e.size, e.modified, self.read_only);
                lock.write(&mut di)?;
            }
        }
        Ok(context.dir.read(marker, buffer))
    }

    fn rename(&self, context: &Handle, _file_name: &U16CStr, new_file_name: &U16CStr, replace_if_exists: bool) -> FspResult<()> {
        let mut s = context.state.lock().unwrap();
        // On a case-insensitive volume WinFsp hands us the source name
        // upper-cased ("\E2E\HELLO.TXT"); case-sensitive servers (FTP, S3)
        // would not find it. The handle keeps the case it was opened with.
        let from = s.path.clone();
        let to = core_path(new_file_name);
        // The target's folders may be upper-cased too ("\E2E\new.txt"). A
        // case-only rename keeps the new name as typed; otherwise an existing
        // target is matched in the server's spelling so it gets replaced.
        let to = if from.to_lowercase() == to.to_lowercase() { self.resolve_parent(to) } else { self.resolve(to) };
        // Data written through this handle but not yet committed: commit it
        // first so the rename moves the new content (it is not on the server yet).
        if s.dirty {
            self.commit(&mut s)?;
        }
        if from.to_lowercase() != to.to_lowercase() {
            if let Ok(t) = self.run(self.fs.stat(&to)) {
                if !replace_if_exists {
                    return Err(st(STATUS_OBJECT_NAME_COLLISION));
                }
                if t.is_dir {
                    return Err(st(STATUS_ACCESS_DENIED));
                }
                // Not every protocol overwrites on rename (SFTP v3): remove first.
                self.run(self.fs.remove_file(&to)).map_err(nt)?;
            }
        }
        self.run(self.fs.rename(&from, &to)).map_err(nt)?;
        s.path = to;
        Ok(())
    }

    fn set_basic_info(
        &self,
        context: &Handle,
        _file_attributes: u32,
        _creation_time: u64,
        _last_access_time: u64,
        _last_write_time: u64,
        _last_change_time: u64,
        file_info: &mut FileInfo,
    ) -> FspResult<()> {
        // Times and attributes cannot be stored on the server: accept and ignore.
        let s = context.state.lock().unwrap();
        self.info_of(context, &s, file_info);
        Ok(())
    }

    fn set_delete(&self, context: &Handle, _file_name: &U16CStr, delete_file: bool) -> FspResult<()> {
        if !delete_file {
            return Ok(());
        }
        if self.read_only {
            return Err(st(STATUS_MEDIA_WRITE_PROTECTED));
        }
        if context.is_dir {
            let p = context.state.lock().unwrap().path.clone();
            let list = self.run(self.fs.list(&p)).map_err(nt)?;
            if !list.is_empty() {
                return Err(st(STATUS_DIRECTORY_NOT_EMPTY));
            }
        }
        Ok(())
    }

    fn set_file_size(&self, context: &Handle, new_size: u64, set_allocation_size: bool, file_info: &mut FileInfo) -> FspResult<()> {
        let mut s = context.state.lock().unwrap();
        // Truncating to empty ("open + SetLength(0)" saves) needs none of the
        // old content: don't download it (it may be unreachable offline).
        let fresh = new_size == 0 && s.write.is_none();
        if set_allocation_size {
            // Allocation is ours to manage; only shrink the file if asked below its size.
            if new_size < s.size {
                self.ensure_staged(&mut s, fresh)?;
                s.write.as_ref().unwrap().file.set_len(new_size)?;
                s.size = new_size;
                s.dirty = true;
            }
        } else if new_size != s.size || s.write.is_none() {
            self.ensure_staged(&mut s, fresh)?;
            s.write.as_ref().unwrap().file.set_len(new_size)?;
            s.size = new_size;
            s.dirty = true;
            s.modified = SystemTime::now();
        }
        self.info_of(context, &s, file_info);
        Ok(())
    }

    fn read(&self, context: &Handle, buffer: &mut [u8], offset: u64) -> FspResult<u32> {
        let p = {
            let s = context.state.lock().unwrap();
            if let Some(w) = &s.write {
                if offset >= s.size {
                    return Err(st(STATUS_END_OF_FILE));
                }
                let want = buffer.len().min((s.size - offset) as usize);
                let mut done = 0;
                while done < want {
                    let n = w.file.seek_read(&mut buffer[done..want], offset + done as u64)?;
                    if n == 0 {
                        break;
                    }
                    done += n;
                }
                return Ok(done as u32);
            }
            s.path.clone()
        };
        if buffer.is_empty() {
            return Ok(0);
        }
        let data = self.run(self.fs.read(&p, offset, buffer.len() as u64)).map_err(nt)?;
        if data.is_empty() {
            return Err(st(STATUS_END_OF_FILE));
        }
        let n = data.len().min(buffer.len());
        buffer[..n].copy_from_slice(&data[..n]);
        Ok(n as u32)
    }

    fn write(
        &self,
        context: &Handle,
        buffer: &[u8],
        offset: u64,
        write_to_eof: bool,
        constrained_io: bool,
        file_info: &mut FileInfo,
    ) -> FspResult<u32> {
        if self.read_only {
            return Err(st(STATUS_MEDIA_WRITE_PROTECTED));
        }
        let mut s = context.state.lock().unwrap();
        self.ensure_staged(&mut s, false)?;
        let size = s.size;
        let offset = if write_to_eof { size } else { offset };
        let mut len = buffer.len();
        if constrained_io {
            // Paging I/O: never extend the file.
            if offset >= size {
                self.info_of(context, &s, file_info);
                return Ok(0);
            }
            len = len.min((size - offset) as usize);
        }
        {
            let f = &s.write.as_ref().unwrap().file;
            let mut done = 0;
            while done < len {
                let n = f.seek_write(&buffer[done..len], offset + done as u64)?;
                if n == 0 {
                    break;
                }
                done += n;
            }
            len = done;
        }
        s.size = s.size.max(offset + len as u64);
        s.dirty = true;
        s.modified = SystemTime::now();
        self.info_of(context, &s, file_info);
        Ok(len as u32)
    }

    fn get_volume_info(&self, out_volume_info: &mut VolumeInfo) -> FspResult<()> {
        let (total, free) = self.quota();
        out_volume_info.total_size = total;
        out_volume_info.free_size = free;
        let label: String = self.label.chars().take(32).collect();
        out_volume_info.set_volume_label(label);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn filetime_epoch() {
        assert_eq!(super::filetime(std::time::SystemTime::UNIX_EPOCH), 116_444_736_000_000_000);
    }

    #[test]
    fn core_path_from_windows() {
        let w = winfsp::U16CString::from_str("\\폴더\\한글 문서 1.txt").unwrap();
        assert_eq!(super::core_path(&w), "/폴더/한글 문서 1.txt");
        let root = winfsp::U16CString::from_str("\\").unwrap();
        assert_eq!(super::core_path(&root), "/");
    }

    #[test]
    fn pick_name_prefers_exact_then_case_insensitive() {
        let names = ["e2e", "Report.TXT", "a", "A"];
        assert_eq!(super::pick_name(names, "E2E"), Some("e2e"));
        assert_eq!(super::pick_name(names, "REPORT.txt"), Some("Report.TXT"));
        assert_eq!(super::pick_name(names, "A"), Some("A")); // exact beats case-insensitive
        assert_eq!(super::pick_name(names, "한글"), None);
        assert_eq!(super::pick_name(["한글 문서.TXT"], "한글 문서.txt"), Some("한글 문서.TXT"));
    }

    #[test]
    fn security_descriptor_builds() {
        assert!(!super::security_descriptor().unwrap().is_empty());
    }
}
