# Windows 구현 · 빌드 가이드

FlowDrive Windows 판(2단계)을 **Windows PC 에서** 개발·빌드·검증·배포하기 위한 문서입니다.
macOS 판(1단계)은 완료·검증·서명·공증까지 끝났고, 공통 코드(core·UI·앱 셸)는 Windows 에서도 그대로 씁니다.
Windows 에서 새로 할 일은 **드라이브 문자 마운트(WinFsp)** 하나가 핵심이고, 나머지는 빌드 확인과 설치 파일입니다.

> 이 문서의 코드 조각은 `winfsp 0.13.2+winfsp-2.1` 크레이트의 실제 trait 정의를 보고 썼지만 **Windows 에서
> 컴파일해 본 것은 아닙니다.** 시그니처가 다르면 크레이트 문서(docs.rs/winfsp)를 기준으로 맞추세요.

목차
1. [현재 상태](#1-현재-상태)
2. [개발 환경 설치](#2-개발-환경-설치)
3. [받기 · 첫 빌드](#3-받기--첫-빌드)
4. [구현 1 — 빌드 살리기](#4-구현-1--빌드-살리기)
5. [구현 2 — 공통 코드 1곳 수정](#5-구현-2--공통-코드-1곳-수정)
6. [구현 3 — WinFsp 마운터](#6-구현-3--winfsp-마운터)
7. [구현 4 — 트레이 · 자동 시작](#7-구현-4--트레이--자동-시작)
8. [검증](#8-검증)
9. [설치 파일 · 코드 서명](#9-설치-파일--코드-서명)
10. [명령 모음](#10-명령-모음)
11. [문제 해결](#11-문제-해결)
12. [지켜야 할 원칙](#12-지켜야-할-원칙)

---

## 1. 현재 상태

| 영역 | 상태 | 위치 |
|---|---|---|
| 공통 core: 백엔드 4종(SFTP·WebDAV·FTP·S3), VFS(블록 캐시·선행 읽기·업로드 큐·재연결) | 완료, macOS 검증. OS 코드 없음 | `crates/flowdrive-core` |
| 공통 UI (React) | 완료. `mountStyle: "letter"` 이면 마운트 위치가 드라이브 문자 선택 목록으로 바뀜 | `ui/src` |
| 앱 셸 (Tauri: 명령·트레이·드라이브 수명주기) | 완료. Windows 분기는 트레이 클릭 1곳 | `src-tauri/src` |
| 비밀 저장 (DPAPI 파일) | 작성만 함, **컴파일 안 해 봄** | `crates/flowdrive-platform/src/windows/mod.rs` `Dpapi` |
| 자동 시작 (HKCU Run 키) | 작성만 함, **컴파일 안 해 봄** | 같은 파일 `RunKey` |
| 빈 드라이브 문자 목록 | 작성만 함 | 같은 파일 `free_letters()` |
| **드라이브 문자 마운트 (WinFsp)** | 구현됨 (`winfsp_fs.rs`) | 같은 파일 `WinFspMounter` |
| 설치 파일 (NSIS) | 설정만 있음 (`installMode: currentUser`, 한/영) | `src-tauri/tauri.conf.json` |

구조 (Windows 에서 손댈 곳은 굵게):

```
crates/flowdrive-core        공통 — 고치지 않음 (버그를 찾으면 회귀 테스트와 함께)
crates/flowdrive-platform
  ├ src/lib.rs               trait: SecretStore · Mounter · Autostart · PlatformInfo
  ├ src/macos/               참고용 구현
  └ src/windows/             ← 여기에 구현 (mod.rs + 새 파일 winfsp_fs.rs)
src-tauri/src/drives.rs      ← mount_point 처리 1곳 (5장)
src-tauri/src/tray.rs        ← Windows 트레이 아이콘 (7장)
assets/make_icon.py          ← Windows 트레이 아이콘 생성 (7장)
```

## 2. 개발 환경 설치

Windows 10 22H2 이상 / Windows 11, x64. PowerShell(관리자 아님)에서:

```powershell
winget install --id Rustlang.Rustup
winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install --id OpenJS.NodeJS.LTS
winget install --id WinFsp.WinFsp
winget install --id Git.Git
winget install --id Docker.DockerDesktop
```

그다음 새 터미널에서:

```powershell
rustup default stable-x86_64-pc-windows-msvc
npm install -g pnpm
```

| 도구 | 왜 필요한가 | 확인 |
|---|---|---|
| Rust (MSVC) | 전체 빌드 | `rustc -V`, `rustup show` 에 `x86_64-pc-windows-msvc` |
| VS Build Tools (C++ 워크로드 + Windows SDK) | 링커, `ring`·`aws-lc` 등 C 코드 | `where link` |
| Node 20+ / pnpm | UI 빌드, Tauri CLI | `pnpm -v` |
| WebView2 런타임 | Tauri 창 (Win10/11 기본 포함) | 설정 → 앱에 "Microsoft Edge WebView2" |
| **WinFsp 2.1** | 드라이브 문자 마운트 드라이버 | `C:\Program Files (x86)\WinFsp\bin\winfsp-x64.dll` 존재 |
| Docker Desktop | 검증용 SFTP/WebDAV/FTP/S3 서버 | `docker compose version` |

- WinFsp 를 winget 대신 MSI 로 설치할 때는 **"Developer" 구성요소**를 체크하세요(헤더·라이브러리).
  `winfsp` 크레이트는 기본으로 자체 import 라이브러리를 쓰므로 SDK 없이도 빌드되지만, `system` 기능을 켜면 설치된 SDK 를 레지스트리로 찾습니다.
- LLVM/Clang 은 **필요 없습니다** (`winfsp-sys` 는 미리 생성된 바인딩을 씁니다). 빌드가 `libclang` 을 찾으면 그때 `winget install LLVM.LLVM` + `LIBCLANG_PATH`.
- 경로에 한글·공백이 없는 곳에 받으세요 (예: `C:\src\FlowDrive`). 일부 C 빌드 스크립트가 공백 경로에서 실패합니다.

## 3. 받기 · 첫 빌드

```powershell
git clone https://github.com/jameskang1208/FlowDrive.git C:\src\FlowDrive
cd C:\src\FlowDrive
pnpm install
```

순서대로 확인합니다. 앞 단계가 통과해야 다음으로 갑니다.

```powershell
cargo test -p flowdrive-core            # 공통 단위 테스트 10개 — Windows 에서도 통과해야 함
cargo build -p flowdrive-platform       # Windows 모듈 첫 컴파일 (4장)
pnpm build                              # UI → ui/dist
pnpm tauri dev                          # 앱 실행 (창 + 트레이)
```

`pnpm tauri dev` 에서 드라이브를 추가·연결 시험까지는 지금도 동작해야 하고, **연결**을 누르면
"Windows drive letters (WinFsp) arrive in the next release" 오류가 나는 것이 현재 정상 상태입니다.

## 4. 구현 1 — 빌드 살리기

`crates/flowdrive-platform/src/windows/mod.rs` 는 한 번도 컴파일되지 않았습니다. 예상되는 오류와 고치는 법:

| 증상 | 원인 · 수정 |
|---|---|
| `CryptProtectData` / `CryptUnprotectData` 인자 타입 불일치 | `windows-sys 0.61` 시그니처에 맞춥니다. 입력은 `*const CRYPT_INTEGER_BLOB`, 설명 문자열 인자는 `PCWSTR`(`std::ptr::null()`), 반환은 `BOOL`(`i32`) |
| `LocalFree(out.pbData as _)` 타입 오류 | 0.61 에선 `LocalFree(hmem: HLOCAL)`, `HLOCAL = *mut c_void` → `LocalFree(out.pbData.cast())`. 기능 `Win32_Foundation` 필요 |
| `CRYPTPROTECT_UI_FORBIDDEN` 없음 | 기능 `Win32_Security_Cryptography` 확인 (Cargo.toml 에 있음) |
| `winreg` API 오류 | `winreg 0.56`: `create_subkey` 는 `(RegKey, RegDisposition)` 반환 — 현재 코드와 같음. `get_value::<String, _>` 그대로 |
| `GetLogicalDrives` 없음 | 기능 `Win32_Storage_FileSystem` (있음) |

여기서 고치는 파일은 `crates/flowdrive-platform/src/windows/mod.rs` 와 그 `Cargo.toml` 뿐이어야 합니다.
다 되면 DPAPI 를 바로 확인할 수 있게 테스트를 하나 추가하세요:

```rust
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
        assert!(!raw.contains("비밀"));          // 평문이 파일에 남지 않음
        s.delete("id:password");
        assert_eq!(s.get("id:password"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
```

```powershell
cargo test -p flowdrive-platform
```

## 5. 구현 2 — 공통 코드 1곳 수정

`src-tauri/src/drives.rs` 는 `mount_point` 를 macOS 볼륨 이름으로 가정합니다. Windows 에선 이 칸이
**드라이브 문자**(`"Z:"`, 빈 값 = 자동)라서 그대로 두면 이름이 드라이브 문자로 넘어가 마운트가 실패합니다.

현재 (149–150행, 193행):

```rust
if cfg.mount_point.trim().is_empty() {
    cfg.mount_point = cfg.name.clone();
}
...
let volume = if cfg.mount_point.trim().is_empty() { cfg.name.clone() } else { cfg.mount_point.clone() };
```

고친 뒤 (OS 를 직접 보지 말고 플랫폼이 알려 주는 `mount_style` 로 분기):

```rust
let by_volume = (self.platform.info)().mount_style == "volume";
if by_volume && cfg.mount_point.trim().is_empty() {
    cfg.mount_point = cfg.name.clone();
}
...
// macOS: 볼륨 이름(비면 드라이브 이름). Windows: "Z:" 또는 "" (= 자동 선택).
let volume = if by_volume && cfg.mount_point.trim().is_empty() { cfg.name.clone() } else { cfg.mount_point.trim().to_string() };
```

볼륨 레이블(탐색기에 보이는 이름)은 마운터가 `MountRequest` 로 받아야 하므로 `lib.rs` 의 `MountRequest` 에 필드를 하나 추가합니다:

```rust
pub struct MountRequest<'a> {
    pub mount_point: &'a str,
    /// Shown in Finder / Explorer (the drive's name).
    pub label: &'a str,
    ...
}
```

`drives.rs` 에서 `label: &cfg.name` 을 넘기고, macOS 마운터는 이 필드를 무시해도 됩니다.
수정 후 **macOS 에서도** `cargo build` 가 되는지 확인할 수 없으므로, 커밋 메시지에 "macOS 미확인"을 적고
다음에 Mac 에서 `cargo test` + `mount_e2e` 를 한 번 돌립니다.

## 6. 구현 3 — WinFsp 마운터

### 6.1 구조

```
Explorer ──IRP──► WinFsp 드라이버 ──► FlowFs (FileSystemContext, WinFsp 스레드에서 동기 호출)
                                         │ handle.block_on(...)
                                         ▼
                                     DriveFs (core, 비동기) ──► 백엔드(SFTP/WebDAV/FTP/S3)
```

- macOS 는 루프백 WebDAV 서버를 OS 가 마운트하지만, Windows 는 **WinFsp 가 `DriveFs` 를 직접** 부릅니다.
  `start_drive` 가 띄우는 루프백 서버(`req.server`)는 Windows 에선 쓰지 않습니다(127.0.0.1 전용이라 무해, 그대로 둠).
- 캐시·선행 읽기·업로드 큐·재연결·오프라인 빠른 실패는 전부 `DriveFs` 안에 있으므로 어댑터는 **번역만** 합니다.

### 6.2 의존성 · 빌드 스크립트

`crates/flowdrive-platform/Cargo.toml`:

```toml
[target.'cfg(windows)'.dependencies]
winfsp = { version = "0.13", default-features = false, features = ["delayload", "windows-61"] }
windows = { version = "0.61", features = ["Win32_Foundation", "Win32_Storage_FileSystem", "Win32_Security", "Win32_Security_Authorization", "Win32_System_Memory"] }
widestring = "1"

[target.'cfg(windows)'.build-dependencies]
winfsp = { version = "0.13", default-features = false, features = ["delayload"] }
```

`crates/flowdrive-platform/build.rs` (새 파일):

```rust
fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winfsp::build::winfsp_link_delayload();
    }
}
```

- **delayload** 이라 `winfsp-x64.dll` 은 실행 중 처음 쓸 때 불러옵니다. 그래서 WinFsp 가 없는 PC 에서도
  앱은 켜지고, 연결할 때 `winfsp::winfsp_init()` 이 실패하면 "WinFsp 가 설치되어 있지 않습니다" 오류를 UI 로 보여 주면 됩니다
  (`winfsp_init_or_die()` 는 프로세스를 끝내므로 **쓰지 마세요**).
- 앱 실행 파일(`flowdrive.exe`)에도 delayload 링크 옵션이 필요합니다. `src-tauri/build.rs` 에서도
  Windows 일 때 `winfsp::build::winfsp_link_delayload()` 를 부르세요(같은 build-dependency 추가).
  안 하면 실행 시 `STATUS_DLL_NOT_FOUND` 로 바로 죽습니다.

### 6.3 파일 배치

```
crates/flowdrive-platform/src/windows/
  mod.rs        Dpapi · RunKey · free_letters · WinFspMounter (마운트 관리)
  winfsp_fs.rs  FlowFs: FileSystemContext 구현 (DriveFs 번역)
```

### 6.4 `FlowFs` 와 파일 핸들

```rust
use flowdrive_core::vfs::{DriveFs, StagedFile};
use std::sync::{Arc, Mutex};
use winfsp::filesystem::{DirBuffer, FileSecurity, FileInfo, OpenFileInfo, VolumeInfo, DirInfo, DirMarker, FileSystemContext, WideNameInfo};
use widestring::U16CStr;

pub struct FlowFs {
    pub fs: Arc<DriveFs>,
    pub rt: tokio::runtime::Handle,   // 마운트할 때 Handle::current() 로 잡아 둠
    pub label: String,
    pub read_only: bool,
    sd: Vec<u8>,                      // 고정 보안 설명자 (6.6)
}

pub struct Handle {
    path: String,                     // "/폴더/파일" (core 형식)
    is_dir: bool,
    size: Mutex<u64>,
    modified: Mutex<std::time::SystemTime>,
    write: Mutex<Option<StagedFile>>, // 첫 쓰기 때 open_write, 정리 때 commit
    dirty: Mutex<bool>,
    delete: Mutex<bool>,              // set_delete 로 표시 → cleanup 에서 실제 삭제
    dir: DirBuffer,                   // read_directory 용
}

impl FileSystemContext for FlowFs {
    type FileContext = Arc<Handle>;
    ...
}
```

### 6.5 콜백 ↔ `DriveFs` 대응

`DriveFs` (`crates/flowdrive-core/src/vfs.rs`) 의 공개 함수만 씁니다.

| WinFsp 콜백 | 할 일 | `DriveFs` 호출 |
|---|---|---|
| `get_security_by_name(name, sd, _)` | 존재 확인 + 속성, 보안 설명자 복사 | `stat` |
| `open(name, opts, access, info)` | `Handle` 만들기, `info` 채우기. 쓰기 권한이 있어도 **아직 스테이징하지 않음** | `stat` |
| `create(name, opts, …, info)` | `opts & FILE_DIRECTORY_FILE` → `mkdir`, 아니면 빈 스테이징 파일 | `mkdir` / `open_write(p, true)` |
| `overwrite(ctx, …)` | 내용 비우기 | `open_write(p, true)` |
| `read(ctx, buf, off)` | 쓰는 중이면 스테이징 파일에서, 아니면 원격에서 | `read(p, off, len)` |
| `write(ctx, buf, off, to_eof, constrained, info)` | 첫 쓰기면 `open_write(p, false)` 후 스테이징 파일에 씀, `dirty = true` | `open_write` |
| `set_file_size(ctx, size, alloc, info)` | 스테이징 파일 `set_len` (alloc 이면 무시) | `open_write` |
| `flush(ctx, info)` | 성공만 반환 (업로드는 cleanup 에서) | — |
| `get_file_info(ctx, info)` | 핸들의 크기·시간·속성 | — |
| `set_basic_info(…)` | 시간/속성 변경은 무시하고 현재 정보 반환 (서버에 저장 못 함) | — |
| `set_delete(ctx, name, del)` | 디렉터리면 비었는지 확인 후 표시만 | `list` |
| `cleanup(ctx, name, flags)` | `flags & FspCleanupDelete` → 삭제. 아니고 `dirty` → `commit` | `remove_file`/`remove_dir` / `commit` |
| `close(ctx)` | 남은 스테이징 정리 (보통 cleanup 에서 끝남) | — |
| `rename(ctx, from, to, replace)` | 대상이 있고 `replace == false` 면 `STATUS_OBJECT_NAME_COLLISION` | `rename` |
| `read_directory(ctx, pattern, marker, buf)` | 처음(`marker.is_none()`)에 `list` 로 `DirBuffer` 를 채우고, 이후엔 버퍼에서 읽기만 | `list` |
| `get_volume_info(out)` | 총/남은 용량, 레이블 | `quota` |

핵심 규칙:

- **경로**: WinFsp 는 `\폴더\파일` (UTF-16) 을 줍니다. `name.to_string_lossy().replace('\\', "/")` 후
  `flowdrive_core::path::normalize` 로 넘깁니다 (NFC 정규화·`..` 제거가 여기서 됨).
- **동기 ↔ 비동기**: 콜백은 WinFsp 디스패처 스레드에서 동기로 불리고 tokio 런타임 스레드가 아니므로
  `self.rt.block_on(self.fs.stat(&p))` 처럼 불러도 됩니다. **콜백 안에서 `Handle::current()` 를 부르면 안 됩니다**(런타임 밖이라 패닉) —
  마운트 시점(`Mounter::mount`, tokio 위)에서 잡아 둔 핸들을 씁니다.
- **쓰기 저장 패턴**: Office·메모장은 "임시 파일에 쓰기 → 원본 삭제 또는 이름 변경 → 임시 파일을 원본 이름으로 rename" 을 합니다.
  `DriveFs::rename` 은 업로드 대기 중인 파일도 처리하므로 그대로 부르면 됩니다. 검증 시나리오에 반드시 넣으세요(8장).
- **크기**: 쓰기 중인 핸들의 크기는 스테이징 파일 메타데이터에서, 아니면 `stat` 결과에서.
- **로컬 전용 파일**: `Thumbs.db`, `desktop.ini`, `._*`, `.DS_Store` 는 `DriveFs` 가 이미 서버로 보내지 않습니다(`path::is_local_only`). 어댑터에서 따로 처리하지 않습니다.
- **오프라인**: 끊긴 상태에선 `DriveFs` 가 3초 안에 `Network`/`Timeout` 으로 실패합니다. 이걸 그대로 NTSTATUS 로 돌려줘야 탐색기가 멈추지 않습니다.

### 6.6 정보 변환 · 보안 · 오류

```rust
const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

/// SystemTime → FILETIME (1601-01-01 부터 100ns 단위)
fn filetime(t: std::time::SystemTime) -> u64 {
    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (d.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(d.subsec_nanos() / 100)
}

fn fill(info: &mut FileInfo, is_dir: bool, size: u64, modified: std::time::SystemTime, read_only: bool) {
    let mut attr = if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    if read_only && !is_dir { attr = (attr & !FILE_ATTRIBUTE_NORMAL) | FILE_ATTRIBUTE_READONLY; }
    let t = filetime(modified);
    info.file_attributes = attr;
    info.file_size = size;
    info.allocation_size = size.div_ceil(4096) * 4096;
    info.creation_time = t;
    info.last_access_time = t;
    info.last_write_time = t;
    info.change_time = t;
}
```

- **보안 설명자**: 원격 서버엔 Windows ACL 이 없으므로 모든 파일에 같은 설명자를 줍니다. 마운트할 때 한 번
  `ConvertStringSecurityDescriptorToSecurityDescriptorW("O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;WD)")` 로 만들어
  `Vec<u8>` 로 복사해 두고, `get_security_by_name` 에서 `sz_security_descriptor = sd.len()`, 버퍼가 충분하면 복사합니다
  (`LocalFree` 잊지 말기). `get_security` 도 같은 값을 돌려줍니다.
- **오류 매핑** (크레이트 기본 구현과 같은 `STATUS_….into()` 형식):

```rust
use flowdrive_core::error::{Error, ErrorKind};
use windows::Win32::Foundation::*;

fn nt(e: Error) -> winfsp::FspError {
    match e.kind {
        ErrorKind::NotFound => STATUS_OBJECT_NAME_NOT_FOUND,
        ErrorKind::Exists => STATUS_OBJECT_NAME_COLLISION,
        ErrorKind::NotEmpty => STATUS_DIRECTORY_NOT_EMPTY,
        ErrorKind::ReadOnly => STATUS_MEDIA_WRITE_PROTECTED,
        ErrorKind::PermissionDenied | ErrorKind::Auth => STATUS_ACCESS_DENIED,
        ErrorKind::Network | ErrorKind::Timeout | ErrorKind::HostUnreachable => STATUS_NETWORK_UNREACHABLE,
        ErrorKind::Unsupported => STATUS_NOT_SUPPORTED,
        _ => STATUS_UNEXPECTED_IO_ERROR,
    }
    .into()
}
```

### 6.7 볼륨 설정 · 마운트 · 해제

```rust
use winfsp::host::{FileSystemHost, VolumeParams};

let mut vp = VolumeParams::new();
vp.filesystem_name("FlowDrive")
  .sector_size(4096)
  .sectors_per_allocation_unit(1)
  .max_component_length(255)
  .volume_serial_number(serial_from(&drive_id))      // 드라이브마다 고정값 (id 해시)
  .file_info_timeout(1000)                           // 1초 메타 캐시 (core 에도 5초 캐시 있음)
  .case_sensitive_search(false)                      // Windows 는 대소문자 무시
  .case_preserved_names(true)
  .unicode_on_disk(true)
  .persistent_acls(true)
  .post_cleanup_when_modified_only(true)
  .flush_and_purge_on_cleanup(true)
  .read_only_volume(req.read_only);

winfsp::winfsp_init().map_err(|_| "WinFsp 가 설치되어 있지 않습니다")?;
let mut host = FileSystemHost::new(vp, FlowFs::new(req.fs.clone(), tokio::runtime::Handle::current(), req.label, req.read_only)?)
    .map_err(|e| format!("WinFsp: {e:?}"))?;
let letter = if req.mount_point.is_empty() { free_letters().pop().ok_or("빈 드라이브 문자가 없습니다")? } else { req.mount_point.to_string() };
host.mount(letter.as_str()).map_err(|e| format!("{letter} 에 마운트 실패: {e:?}"))?;
host.start().map_err(|e| format!("WinFsp 시작 실패: {e:?}"))?;
Ok(MountInfo { location: format!("{letter}\\") })   // "Z:\" — reveal 이 explorer.exe 로 그대로 엶
```

- `WinFspMounter` 는 `Mutex<HashMap<String /*location*/, FileSystemHost<FlowFs>>>` 로 호스트를 보관합니다.
  `FileSystemHost` 가 `Send` 가 아니면 전용 스레드 하나에서 호스트를 만들고 채널로 마운트/해제 명령을 보내세요.
- `unmount(info)` → 꺼내서 `host.stop(); host.unmount();`.
  `Drives::disconnect` 는 해제한 뒤 업로드 대기 파일이 없어질 때까지 최대 5분 기다리므로(`drives.rs`), 마운터는 해제만 하면 됩니다.
- `is_mounted(info)` → 맵에 있고 `GetLogicalDrives()` 에 그 문자 비트가 켜져 있는지. `Drives::watch()` 가 3초마다 불러서
  사용자가 탐색기에서 "연결 끊기" 한 것을 감지합니다.
- 드라이브 문자 자동 선택은 **Z: 부터 거꾸로** (`free_letters().pop()`), 네트워크 드라이브 관례와 같습니다.
- 볼륨 레이블은 `get_volume_info` 에서 `out.set_volume_label(&self.label)` (32자에서 자르기).

### 6.8 구현 순서 제안

1. 읽기 전용부터: `get_security_by_name`·`open`·`close`·`get_file_info`·`read_directory`·`read`·`get_volume_info` →
   탐색기에서 폴더 탐색·파일 열기·동영상 재생 확인.
2. 쓰기: `create`·`write`·`overwrite`·`set_file_size`·`cleanup`(commit) → 메모장 저장, 큰 파일 복사.
3. 삭제·이름 변경: `set_delete`·`cleanup`(delete)·`rename` → Office 문서 저장 패턴.
4. 끊김·오프라인·읽기 전용 볼륨.

디버깅: 크레이트 기능 `debug` 를 켜면 모든 요청이 표준 출력에 찍힙니다. `pnpm tauri dev` 콘솔에서 보입니다.

## 7. 구현 4 — 트레이 · 자동 시작

- **트레이 아이콘**: `src-tauri/icons/tray.png` 는 macOS 메뉴 막대용 **검은색 템플릿**이라 Windows 어두운 작업 표시줄에서 안 보입니다.
  `assets/make_icon.py` 에 Windows 용 컬러 아이콘(앱 아이콘을 32px 로 줄인 것으로 충분)을 추가해 `src-tauri/icons/tray-windows.png` 로 만들고,
  `src-tauri/src/tray.rs` 에서 Windows 일 때 그 파일을 쓰세요(`include_bytes!` 를 `cfg` 로 분기).
- **클릭 동작**: 왼쪽 클릭 = 창 열기(`tray.rs` 86행, 이미 구현), 오른쪽 클릭 = 메뉴.
- **자동 시작**: 설정 → "로그인 시 FlowDrive 실행" 을 켜면 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\FlowDrive = "<exe>" --autostart`.
  `--autostart` 로 켜지면 창 없이 트레이로 시작하고 자동 연결 드라이브를 붙입니다(`src-tauri/src/lib.rs`, 공통).
  확인: `reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v FlowDrive`.
- **비밀번호 저장 위치**: `%APPDATA%\com.flowdrive.app\secrets.dat` (DPAPI 로 사용자 계정에 묶여 암호화). 설정 파일 `drives.json` 에는 비밀번호가 없어야 합니다.

## 8. 검증

macOS 와 같은 수준으로, 아래를 모두 통과해야 배포합니다.

### 8.1 테스트 서버

```powershell
docker compose -f tools/testserver/docker-compose.yml up -d
```

| 서버 | 주소 | 계정 |
|---|---|---|
| SFTP | `127.0.0.1:24022` | `test` / `test` |
| WebDAV | `http://127.0.0.1:24080/` | `test` / `test` |
| FTP | `127.0.0.1:24021` (패시브 24100–24109) | `test` / `test` |
| S3 (MinIO) | `http://127.0.0.1:24900`, 버킷 `bucket` | `testkey` / `testsecret` |

MinIO 이미지가 Docker Hub 에서 내려가 `minio/minio:latest` 를 못 받으면 `docker-compose.yml` 의 이미지를 다른 태그·미러로 바꾸세요.

### 8.2 자동 테스트

```powershell
cargo test -p flowdrive-core                        # 10/10
cargo test -p flowdrive-platform                    # DPAPI 왕복 등
$env:FLOWDRIVE_IT = "1"
cargo test -p flowdrive-core --test integration -- --test-threads=1   # 5/5 (실서버)
Remove-Item Env:FLOWDRIVE_IT
```

### 8.3 마운트 E2E (새로 만들 것)

`crates/flowdrive-platform/examples/mount_e2e.rs` 는 `/bin/sh` 를 써서 macOS 전용입니다. 같은 시나리오를
`std::fs` 만으로 하는 `examples/mount_e2e_win.rs` 를 만드세요 (macOS 판 구조를 그대로 따라가면 됩니다):

1. 테스트 서버에 드라이브를 띄우고 `Z:` 로 마운트
2. 폴더 만들기 → 작은 파일 쓰기 → 다시 읽어 비교
3. 5 MB 임의 파일 복사 → 바이트 비교 (서버 쪽에서도 크기 확인)
4. 이름 변경 → 파일 끝 1 KB 읽기 (Range 읽기)
5. 한글·공백 이름 파일 (`한글 문서 1.txt`) → 서버 쪽 이름이 NFC 인지
6. `Thumbs.db`, `desktop.ini` 가 서버에 올라가지 않았는지
7. 삭제 → 해제 → 드라이브 문자가 사라졌는지

```powershell
cargo run -p flowdrive-platform --example mount_e2e_win -- sftp     # webdav | ftp | s3 도 각각
```

합격 기준: 4개 프로토콜 모두 ALL PASS.

### 8.4 실제 앱 시나리오 (손으로)

| 시나리오 | 합격 기준 |
|---|---|
| 드라이브 추가(SFTP 지문 확인 → 신뢰) → 저장하고 연결 | `Z:\` 가 탐색기에 레이블과 함께 보임 |
| 탐색기에서 폴더 탐색 · 파일 열기 · 500 MB 동영상 재생 | 받기 전에 재생 시작, 탐색기 멈춤 없음 |
| 메모장 저장, Word/Excel 문서 열기 → 수정 → 저장 → 다시 열기 | 내용 유지, 임시 파일(`~$…`) 남지 않음 |
| 큰 파일 복사 → 전송 화면 | 복사는 바로 끝나고 업로드가 진행률과 함께 표시 |
| 테스트 서버 중지 → 탐색기에서 드라이브 열기 | 3초 안에 오류, 탐색기 멈춤 없음, 앱 상태 "재연결 중" → "오프라인" |
| 오프라인 중 저장 → 서버 재시작 | 자동 재연결 후 업로드 완료 |
| 읽기 전용 드라이브에 저장 | 탐색기가 "디스크가 쓰기 금지되어 있습니다" 오류 (`STATUS_MEDIA_WRITE_PROTECTED`) |
| 탐색기에서 드라이브 연결 끊기 | 3초 안에 앱 상태가 "연결 안 됨" |
| 로그인 시 실행 켜고 재부팅 | 트레이로 시작, 자동 연결 드라이브 마운트 |
| 앱 종료 | 모든 드라이브 문자 해제, 대기 업로드를 마친 뒤 종료 |

### 8.5 스크린샷

Windows 는 화면 캡처 제약이 없으니 **실제 Tauri 창**으로 찍습니다. macOS 와 같은 7개 화면
(빈 목록 · 종류 선택 · SFTP 연결 시험 · S3 프리셋 · 연결됨 · 전송 · 설정) + 탐색기에 붙은 드라이브 1장 + 트레이 메뉴 1장을
`docs/screenshots/windows/` 에 둡니다.

## 9. 설치 파일 · 코드 서명

### 9.1 NSIS 설치 파일

```powershell
pnpm tauri build --bundles nsis
```

결과: `target\release\bundle\nsis\FlowDrive_0.1.0_x64-setup.exe` (macOS 용 `app`·`dmg` 대상은 쓰지 않음).

### 9.2 WinFsp 함께 설치

WinFsp 는 커널 드라이버라 **관리자 권한으로 한 번** 설치해야 합니다. 현재 설치 모드는 `currentUser`(관리자 불필요)이므로:

- WinFsp MSI(`winfsp-2.1.x.msi`)를 `src-tauri/windows/` 에 두고 `tauri.conf.json` 의 `bundle.resources` 에 넣습니다.
- `src-tauri/windows/installer-hooks.nsh` 를 만들고 `bundle.windows.nsis.installerHooks` 에 연결합니다:

```nsis
!macro NSIS_HOOK_POSTINSTALL
  ; WinFsp 가 없을 때만 설치 (UAC 창이 한 번 뜸)
  IfFileExists "$PROGRAMFILES32\WinFsp\bin\winfsp-x64.dll" winfsp_ok
    ExecShellWait "runas" "msiexec.exe" '/i "$INSTDIR\resources\winfsp-2.1.msi" /qb INSTALLLEVEL=1000'
  winfsp_ok:
!macroend
```

- 앱도 연결할 때 `winfsp_init()` 실패를 잡아 "WinFsp 가 필요합니다 — 설치" 안내를 보여 줘야 합니다(설치를 건너뛴 사용자용).

### 9.3 라이선스

FlowDrive 는 MIT 로 소스를 공개하고, WinFsp 는 **GPLv3 의 FLOSS 예외**로 사용합니다(원문: `licenses/WinFsp-License.txt`). 지켜야 할 조건:

- FlowDrive 소스를 오픈소스 라이선스로 공개 상태로 유지합니다.
- 앱 설정 화면과 사용자 문서에서 WinFsp 저작권 문구와 저장소 링크를 지우지 않습니다.
- WinFsp 프로젝트가 배포한 MSI 를 수정하지 않고 동봉합니다.
- 비공개 소프트웨어와 연결하거나 묶어서 배포하지 않습니다.
- Rust 크레이트 `winfsp` 는 0.13.3 이상(LGPL-3.0)을 씁니다. 0.13.2 이하는 GPL-3.0 입니다.

`THIRD-PARTY-NOTICES.txt` 는 `python3 tools/gen_notices.py` 로 만들고 설치 폴더에 함께 들어갑니다.

### 9.4 코드 서명

서명하지 않은 설치 파일은 SmartScreen 경고가 뜹니다. 코드 서명 인증서(OV/EV, 또는 Azure Trusted Signing)를 준비하고 `tauri.conf.json` 에:

```json
"bundle": {
  "windows": {
    "certificateThumbprint": "<인증서 지문>",
    "digestAlgorithm": "sha256",
    "timestampUrl": "http://timestamp.digicert.com"
  }
}
```

확인: `signtool verify /pa /v target\release\bundle\nsis\FlowDrive_0.1.0_x64-setup.exe`.
macOS 의 `tools/package_macos.sh` 처럼 **빌드 → 서명 → 확인 → SHA-256** 을 한 번에 하는 `tools/package_windows.ps1` 을 만들어 두면 좋습니다.

## 10. 명령 모음

| 하는 일 | 명령 |
|---|---|
| 의존성 | `pnpm install` |
| 공통 테스트 | `cargo test -p flowdrive-core` |
| 플랫폼 테스트 | `cargo test -p flowdrive-platform` |
| 실서버 통합 | `$env:FLOWDRIVE_IT="1"; cargo test -p flowdrive-core --test integration -- --test-threads=1` |
| 개발 실행 | `pnpm tauri dev` |
| UI 만 실제 백엔드로 (브라우저) | `pnpm build; cargo run -p flowdrive-devbridge -- 4180` → `http://127.0.0.1:4180/` |
| 마운트 E2E | `cargo run -p flowdrive-platform --example mount_e2e_win -- sftp` |
| 배포 빌드 | `pnpm tauri build --bundles nsis` |
| 아이콘 다시 만들기 | `python assets/make_icon.py; pnpm tauri icon assets/icon.png -o src-tauri/icons` (생성된 `android/`·`ios/` 폴더는 지움) |

## 11. 문제 해결

| 증상 | 해결 |
|---|---|
| `link.exe not found` | VS Build Tools 의 C++ 워크로드 설치 후 **새 터미널** (또는 "Developer PowerShell for VS") |
| `failed to run 'cargo metadata'` | 터미널을 새로 열어 PATH 반영 (`%USERPROFILE%\.cargo\bin`) |
| 실행하자마자 종료, `STATUS_DLL_NOT_FOUND` | 앱 실행 파일에 delayload 링크가 빠짐 → `src-tauri/build.rs` 에 `winfsp_link_delayload()` (6.2) |
| 연결 시 "WinFsp 가 설치되어 있지 않습니다" | WinFsp 2.1 설치, `C:\Program Files (x86)\WinFsp\bin\winfsp-x64.dll` 확인 |
| 마운트 후 탐색기에 안 보임 | 다른 사용자 세션/관리자 권한으로 실행 중인지 확인 (드라이브 문자는 로그인 세션마다 따로) |
| 탐색기가 멈춤 | 콜백 안에서 오래 기다리는 곳이 있음 → `DriveFs` 외의 네트워크 호출 금지, 오류는 바로 NTSTATUS 로 |
| 한글 파일 이름이 깨짐 | 경로 변환 시 UTF-16 → `String` 은 `to_string_lossy` 후 `path::normalize` (NFC) |
| WebView2 오류로 창이 안 뜸 | WebView2 Evergreen 런타임 설치 |
| 테스트 서버 포트 충돌 | `docker compose ... down` 후 다른 프로그램이 24xxx 를 쓰는지 `netstat -ano | findstr 240` |

## 12. 지켜야 할 원칙

- **OS 의존 코드는 `crates/flowdrive-platform/src/windows/` 에만.** core·UI 에 `cfg(windows)` 를 넣지 않습니다.
  앱 셸은 트레이 아이콘·클릭 같은 꼭 필요한 곳만. 확인: `git grep -n "target_os\|cfg(windows)" crates/flowdrive-core` 결과가 비어 있어야 함.
- 분기는 OS 이름이 아니라 `PlatformInfo`(`mount_style` 등)로 합니다.
- 비밀번호는 설정 파일에 쓰지 않습니다 — `SecretStore`(DPAPI)만.
- 버그를 고치면 회귀 테스트를 남깁니다 (`vfs::tests`, `macos::tests::matches_truncated_mount_source` 처럼).
- 공통 코드를 고쳤으면 macOS 에서도 `cargo test` + `mount_e2e` 를 다시 돌립니다.

## 참고

- 설계·결정 근거: [DESIGN.md](DESIGN.md)
- 플랫폼 trait: `crates/flowdrive-platform/src/lib.rs`
- macOS 구현 예: `crates/flowdrive-platform/src/macos/mod.rs`, 패키징 예: `tools/package_macos.sh`
- WinFsp 크레이트: https://github.com/SnowflakePowered/winfsp-rs (0.13.2, WinFsp 2.1), 문서 https://docs.rs/winfsp
- WinFsp: https://winfsp.dev
