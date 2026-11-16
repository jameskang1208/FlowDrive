# Windows 2단계 인수인계

FlowDrive 를 Windows 에서 이어서 작업하기 위한 문서입니다. macOS 1단계는 끝났고 검증까지 마쳤습니다
(커밋 `5a57fa1`, 기록은 [DESIGN.md](DESIGN.md) 5–6장). Windows 작업은 **Windows PC 에서** 진행합니다.
macOS 에서는 Windows 코드를 컴파일도, 실행도 해 보지 않았습니다.

## 1. 현재 상태 한눈에

| 영역 | 상태 | 위치 |
|---|---|---|
| 공통 core (백엔드 4종, VFS, 캐시, 업로드 큐, 재연결) | 완료 · macOS 에서 검증. OS 코드 없음 → Windows 에서도 그대로 동작해야 함 | `crates/flowdrive-core` |
| 공통 UI (React) | 완료. 마운트 위치 문구가 OS 에 따라 바뀜(`mountStyle: "letter"` → 드라이브 문자 선택 목록) | `ui/src` |
| 앱 셸 (Tauri: 명령, 트레이, 드라이브 수명주기) | 완료. Windows 전용 분기는 트레이 클릭 1곳뿐 | `src-tauri/src` |
| Windows 비밀 저장 (DPAPI) | **작성만 함, 컴파일 안 해 봄** | `crates/flowdrive-platform/src/windows/mod.rs:44` |
| Windows 자동 시작 (HKCU Run 키) | **작성만 함, 컴파일 안 해 봄** | 같은 파일 `RunKey` (119행) |
| 빈 드라이브 문자 목록 | **작성만 함** (`GetLogicalDrives`) | 같은 파일 24행 |
| **드라이브 문자 마운트 (WinFsp)** | **미구현** — 지금은 호출하면 오류 반환 | 같은 파일 `WinFspMounter` (102행) |
| 설치 파일 (NSIS) | 설정만 있음 (`installMode: currentUser`, 한/영) | `src-tauri/tauri.conf.json` |

## 2. Windows 개발 환경 준비

1. **Rust** (stable, MSVC 툴체인): https://rustup.rs → `x86_64-pc-windows-msvc`
2. **Visual Studio Build Tools** — "C++를 사용한 데스크톱 개발" 워크로드 (MSVC + Windows SDK)
3. **Node.js 20+** 와 **pnpm** (`npm i -g pnpm`)
4. **WebView2 런타임** — Windows 10/11 에는 보통 이미 있음
5. **WinFsp** (런타임 + 개발용 SDK): https://winfsp.dev → 설치 시 "Developer" 항목 체크
6. **LLVM/Clang** — `winfsp` 크레이트가 bindgen 을 쓰면 필요 (`winget install LLVM.LLVM`, `LIBCLANG_PATH` 설정)
7. **Docker Desktop** — 검증용 테스트 서버 (macOS 와 같은 compose 파일 사용)

```powershell
pnpm install
cargo build -p flowdrive-core
cargo build -p flowdrive-platform
pnpm tauri dev
```

## 3. 할 일 (순서대로)

### 3.1 먼저 빌드부터 살리기
- `cargo build -p flowdrive-platform` — Windows 모듈은 처음 컴파일되는 것이라 `windows-sys 0.61` 의
  함수 시그니처(`CryptProtectData` 인자, `LocalFree` 타입), `winreg 0.56` API 차이로 오류가 날 수 있습니다.
  여기서 고칠 것은 `crates/flowdrive-platform/src/windows/mod.rs` 뿐이어야 합니다.
- `cargo test -p flowdrive-core` — OS 무관 단위 테스트 10개가 Windows 에서도 통과해야 합니다.

### 3.2 반드시 고칠 공통 코드 1곳 (Windows 에서 버그가 됨)
`src-tauri/src/drives.rs` 의 `save()` 는 `mount_point` 가 비어 있으면 **드라이브 이름을 넣습니다**.
macOS 에선 볼륨 이름이라 맞지만, Windows 에선 이 칸이 드라이브 문자(`"Z:"`, 빈 값 = 자동)입니다.
→ 이름으로 채우는 동작을 `platform.info().mount_style == "volume"` 일 때만 하도록 바꾸세요.
`connect()` 의 `volume` 계산도 같은 이유로 Windows 에선 "드라이브 문자 또는 자동"으로 해석해야 합니다
(볼륨 레이블은 `cfg.name` 사용).

### 3.3 WinFsp 마운터 구현 (핵심 작업)
`WinFspMounter::mount` 에서 `req.fs: Arc<DriveFs>` 를 WinFsp 파일시스템으로 노출합니다.
루프백 WebDAV 서버(`req.server`)는 Windows 에선 쓰지 않아도 됩니다 (`start_drive` 가 띄우지만 무해).

- 크레이트: `winfsp` (crates.io, `winfsp-rs`) 를 `[target.'cfg(windows)'.dependencies]` 에 추가.
  Windows 전용 코드는 **전부 `crates/flowdrive-platform/src/windows/` 안에만** 둡니다 (core 에 넣지 않기).
- `DriveFs` 의 API 가 그대로 대응됩니다 (`crates/flowdrive-core/src/vfs.rs`):

  | WinFsp 콜백 | DriveFs 호출 |
  |---|---|
  | GetFileInfo / GetSecurityByName | `stat(path)` (`Entry { is_dir, size, modified }`) |
  | ReadDirectory | `list(path)` |
  | Open (읽기) / Read | `read(path, offset, len)` — 블록 캐시·선행 읽기 자동 |
  | Create / Overwrite / Write | `open_write(path, truncate)` 로 받은 `StagedFile.path` 로컬 파일에 쓰기 |
  | Cleanup / Close (쓰기 핸들) | `commit(path, staged)` → 즉시 반환, 업로드는 백그라운드 |
  | SetDelete + Cleanup | `remove_file` / `remove_dir` |
  | Rename | `rename(from, to)` (서버에서 직접) |
  | Create (디렉터리) | `mkdir` |
  | GetVolumeInfo | `quota()` (없으면 적당한 큰 값) |

- 경로: WinFsp 는 `\폴더\파일` 을 줍니다 → `/폴더/파일` 로 바꿔서 넘기세요 (`flowdrive_core::path::normalize`).
- **비동기 ↔ 동기**: WinFsp 콜백은 자기 스레드에서 동기로 불립니다. 마운트할 때
  `tokio::runtime::Handle::current()` 를 잡아 두고 콜백 안에서 `handle.block_on(...)` 으로 호출하세요.
  콜백이 tokio 런타임 스레드 위에서 불리지 않으니 `block_on` 해도 됩니다.
- 오류 매핑: `ErrorKind::NotFound → STATUS_OBJECT_NAME_NOT_FOUND`, `Exists → STATUS_OBJECT_NAME_COLLISION`,
  `NotEmpty → STATUS_DIRECTORY_NOT_EMPTY`, `ReadOnly/PermissionDenied → STATUS_ACCESS_DENIED`,
  `Network/Timeout/HostUnreachable → STATUS_NETWORK_UNREACHABLE` (오프라인일 땐 VFS 가 3초 안에 실패하므로 탐색기가 멈추지 않음).
- 대소문자: Windows 는 대소문자를 구분하지 않습니다. `VolumeParams` 에서 case-sensitive 를 끄고
  (`case_sensitive_search(false)`, `case_preserved_names(true)`), 필요하면 `list()` 결과에서 대소문자 무시 비교로 찾으세요.
- 드라이브 문자: `req.mount_point` 가 비면 `free_letters()` 의 **마지막** 문자(Z: 부터)를 씁니다.
  `MountInfo.location` 은 `"Z:\\"` 형식으로 돌려주면 UI·탐색기 열기(`reveal`)가 그대로 동작합니다.
- 읽기 전용: `req.read_only` 면 볼륨을 read-only 로 (VFS 도 이미 쓰기를 거부함).
- 볼륨 레이블: 드라이브 이름 (`cfg.name`, 32자 제한).
- `unmount` → `FileSystemHost::stop()` + `unmount()`. `is_mounted` → 호스트가 살아 있는지 + 문자 존재 여부.
  `Drives::watch()` 가 3초마다 `is_mounted` 를 불러 사용자가 탐색기에서 연결을 끊은 것을 감지합니다.
- `._*`, `.DS_Store`, `Thumbs.db`, `desktop.ini` 는 VFS 가 이미 로컬에서만 처리합니다 (`path::is_local_only`).

임시 대안(권장하지 않음): `net use Z: http://127.0.0.1:<port>/<token>/<이름>/` 로 Windows WebClient 를 쓰면
드라이버 없이 붙지만, 기본 파일 크기 제한(50 MB), WebClient 서비스 의존, 느린 속도 때문에 제품 품질이 안 됩니다.

### 3.4 앱 셸에서 확인할 것
- 트레이: Windows 는 왼쪽 클릭으로 창 열기(`src-tauri/src/tray.rs:86`), 메뉴는 오른쪽 클릭. `icon_as_template` 은 macOS 전용이라 무시됨.
  트레이 아이콘(`src-tauri/icons/tray.png`)은 검은색 템플릿이라 **어두운 작업 표시줄에서 안 보입니다** → Windows 용 흰색/컬러 아이콘을 `assets/make_icon.py` 에 추가하세요.
- `--autostart` 로 시작하면 창을 숨기고 트레이로만 시작 (`src-tauri/src/lib.rs`).
- 단일 인스턴스, 창 닫기 → 트레이 숨김은 공통 코드라 그대로 동작해야 함.

### 3.5 설치 파일
- `pnpm tauri build --bundles nsis` (macOS 용 `app`, `dmg` 대상은 Windows 에서 쓰지 않음).
- **WinFsp 동반 설치**: NSIS 훅에서 WinFsp MSI 가 없으면 설치 (`msiexec /i winfsp-x.y.msi /qn`).
  참고: FlowZip 의 `platform/windows/installer-hooks.nsh` 구조. `tauri.conf.json` 의 `bundle.windows.nsis.installerHooks` 에 연결.
- **라이선스 확인 필요**: WinFsp 는 GPLv3 + FLOSS 예외 또는 상용 라이선스입니다. 배포 전에 어느 쪽으로 갈지 결정해야 합니다
  (참고 제품 KingDrive 는 상용 라이선스를 사용). `THIRD-PARTY-NOTICES.txt` 도 만들어야 합니다.
- 코드 서명: `tauri.conf.json` 에 `digestAlgorithm`, `timestampUrl` 추가 (FlowZip 설정 참고).

## 4. 검증 방법 (macOS 1단계와 같은 수준으로)

| 단계 | 명령 / 방법 | 합격 기준 |
|---|---|---|
| 단위 | `cargo test -p flowdrive-core` | 10/10 |
| 실서버 통합 | `docker compose -f tools/testserver/docker-compose.yml up -d` 후 `$env:FLOWDRIVE_IT=1; cargo test -p flowdrive-core --test integration -- --test-threads=1` | 5/5 |
| 마운트 E2E | `crates/flowdrive-platform/examples/mount_e2e.rs` 는 `/bin/sh` 를 써서 **macOS 전용**입니다. Windows 판을 만들어 주세요: 같은 시나리오(mkdir · 쓰기 · 5 MB 복사+비교 · 이름 변경 · 끝부분 읽기 · 서버 측 확인 · 삭제 · 해제)를 `std::fs` 로 | 4개 프로토콜 모두 통과 |
| 탐색기 시나리오 | 실제 앱에서 드라이브 추가 → 탐색기에서 열기·저장·이름 변경·동영상 재생 · Office 문서 저장(임시 파일 + rename 패턴) | 오류 없음 |
| 끊김 | 테스트 서버 정지 → 탐색기가 멈추지 않는지, 오프라인 저장 → 서버 재시작 후 업로드되는지 | macOS 와 동일 |
| UI | 실제 Tauri 창에서 스크린샷 5장 이상 (Windows 는 화면 캡처 권한 문제가 없음) | |

- 테스트 서버 포트: SFTP 24022, WebDAV 24080, FTP 24021(패시브 24100–24109), S3(MinIO) 24900. 계정 `test`/`test`, S3 `testkey`/`testsecret`, 버킷 `bucket`.
- MinIO 이미지는 Docker Hub 에서 내려졌습니다. Windows PC 에 `minio/minio:latest` 가 없으면 다른 태그나 미러로 `docker-compose.yml` 의 이미지를 바꾸세요.
- UI 만 따로 실제 백엔드와 확인하려면 `pnpm build` 후 `cargo run -p flowdrive-devbridge -- 4180` → 브라우저에서 `http://127.0.0.1:4180/`.

## 5. 지켜야 할 원칙
- **OS 의존 코드는 `crates/flowdrive-platform/src/windows/` 에만.** core·UI·앱 셸에 `cfg(windows)` 를 늘리지 않습니다.
  (core 확인: `grep -r target_os crates/flowdrive-core` 결과가 비어 있어야 함)
- 비밀번호는 설정 파일에 절대 쓰지 않습니다 — `SecretStore`(DPAPI) 만 사용.
- 새 동작을 고치면 `vfs::tests` 처럼 회귀 테스트를 남깁니다.

## 6. 참고
- 설계·결정 근거: [DESIGN.md](DESIGN.md) (2.1 공통/환경 의존 분리, 2.3 VFS 동작)
- 플랫폼 trait 정의: `crates/flowdrive-platform/src/lib.rs` (`SecretStore`, `Mounter`, `Autostart`, `PlatformInfo`)
- macOS 구현 예시: `crates/flowdrive-platform/src/macos/mod.rs`
