# FlowDrive 설계 초안 (v0.1)

원격 저장소(SFTP · WebDAV · FTP/FTPS · S3 호환)를 **로컬 드라이브처럼** 연결하는 트레이 상주 앱.
참고 제품: KingDrive(Windows 전용, WinFsp 기반). FlowDrive 는 Windows · macOS 를 모두 지원한다.

## 1. 기능 분석 (KingDrive → FlowDrive 요구사항)

| # | KingDrive 기능 | FlowDrive 요구사항 | 우선순위 |
|---|---|---|---|
| F1 | 드라이브 문자(Z:)로 연결 | Windows: 드라이브 문자 / macOS: Finder 사이드바 볼륨(`/Volumes/<이름>`) | 필수 |
| F2 | 내려받지 않고 사용(부분 읽기, 스트리밍) | 범위 읽기(Range) + 청크 캐시(1 MiB 블록, LRU) | 필수 |
| F3 | 백그라운드 업로드 | 쓰기는 로컬 스테이징 파일에 기록 → 닫힐 때 업로드 큐에 넣고 즉시 반환 | 필수 |
| F4 | 끊김 대응 | 백엔드 연산 재시도(지수 백오프) + 세션 자동 재연결, 업로드 큐는 재연결 후 이어서 처리 | 필수 |
| F5 | 같은 드라이브 내 이름 바꾸기·이동 서버 처리 | `rename` 을 백엔드 네이티브(SFTP rename, WebDAV MOVE, FTP RNFR/RNTO, S3 copy+delete)로 | 필수 |
| F6 | SFTP: 비밀번호 / 키(RSA·ECDSA·Ed25519), 서버 지문 확인 | 첫 연결 시 지문(SHA256) 표시·승인, 이후 고정(TOFU) | 필수 |
| F7 | WebDAV: https, 자체 서명 인증서 | `insecure_tls` 옵션 | 필수 |
| F8 | FTP·FTPS(명시/암시 TLS), 비 UTF-8 한글 파일명 | `encoding` 옵션(UTF-8/CP949(EUC-KR)) | 필수 |
| F9 | S3 호환(AWS, R2, B2, Wasabi, NAVER, NHN, MinIO), 서비스 선택 시 주소 자동 채움, 큰 파일 분할 업로드 | 프리셋 테이블 + 멀티파트(8 MiB 파트) | 필수 |
| F10 | 드라이브 추가 마법사: 종류 → 주소·계정 → 연결, 필요한 칸만 표시 | 종류별 동적 폼 | 필수 |
| F11 | 저장 전 연결 시험 + 실패 이유 | `test_connection` → 사람이 읽을 수 있는 오류 분류 | 필수 |
| F12 | 드라이브 문자 자동/직접 지정, 서버 특정 폴더만 연결 | `mount_point`(Win: 문자, mac: 볼륨 이름), `remote_root` | 필수 |
| F13 | 시작 시 자동 연결, 읽기 전용 | `auto_mount`, `read_only` | 필수 |
| F14 | 비밀번호는 DPAPI 로 이 PC 에만 저장 | 플랫폼 비밀 저장소(Win: DPAPI, mac: 키체인) — 설정 파일에는 비밀번호 없음 | 필수 |
| F15 | 회사망 프록시(시스템/HTTP) | HTTP 계열(WebDAV·S3)에 `proxy` 옵션: none/system/http(url) | 필수 |
| F16 | 트레이에서 동작 | 트레이(메뉴 막대) 아이콘 + 메뉴(열기/연결/해제/종료) | 필수 |
| F17 | 광고·추적 없음 | 텔레메트리 없음 | 필수 |
| F18 | 한국어 · English | UI i18n(ko/en), 시스템 언어 기본 | 필수 |
| F19 | OneDrive/Dropbox(예정) | 백엔드 trait 확장 지점만 확보 | 후속 |

## 2. 아키텍처

```
┌──────────────────────── UI (공통, React + TS, Tauri WebView) ────────────────────────┐
│ 드라이브 목록 · 추가 마법사 · 상세/편집 · 전송 현황 · 설정 · 지문 확인 대화상자       │
└───────────────▲───────────────────────────────────────────────────────────────────────┘
                │ Tauri commands / events (공통)
┌───────────────┴──────────── src-tauri (앱 셸, 공통) ──────────────────────────────────┐
│ commands.rs · tray.rs · state.rs  ── 플랫폼 기능은 `platform::Platform` trait 로만 호출 │
└───────▲──────────────────────────────────────────────────────▲────────────────────────┘
        │                                                      │
┌───────┴────────── crates/flowdrive-core (공통, OS 무관) ──────┐ ┌──┴── 플랫폼 계층(환경 의존) ──────────┐
│ config   : DriveConfig, Settings (JSON, 비밀번호 제외)         │ │ crates/flowdrive-platform            │
│ backend  : RemoteFs trait + sftp / webdav / ftp / s3           │ │  ├ SecretStore  (mac: Keychain,      │
│ vfs      : DriveFs = 캐시 + 재시도 + 업로드 큐 + 읽기전용       │ │  │               win: DPAPI 파일)    │
│ cache    : 블록 캐시(Range), 메타데이터 캐시(TTL)               │ │  ├ Mounter      (mac: 루프백 WebDAV │
│ upload   : 백그라운드 업로드 큐(재시도, 진행 이벤트)            │ │  │   + NetFS mount / umount,         │
│ dav      : DriveFs → WebDAV 서버 어댑터(루프백, 127.0.0.1 전용) │ │  │   win: WinFsp 어댑터 [후속])      │
│ errors   : 사용자용 오류 분류(인증 실패, 호스트 없음, TLS …)     │ │  ├ Autostart    (mac: LaunchAgent,   │
│ s3preset : 서비스 → 엔드포인트 템플릿                           │ │  │               win: Run 레지스트리) │
└────────────────────────────────────────────────────────────────┘ │  └ Shell        (Finder/탐색기 열기)   │
                                                                   └──────────────────────────────────────┘
```

### 2.1 공통 / 환경 의존 분리 원칙
- `flowdrive-core` 는 **어떤 OS API 도 쓰지 않는다**(`cfg(target_os)` 금지). 순수 Rust + 네트워크.
- 환경 의존 코드는 `flowdrive-platform` 한 crate 안의 `macos/`, `windows/` 모듈에만 둔다. 공통 trait:
  ```rust
  trait SecretStore { fn set(&self, id, secret); fn get(&self, id) -> Option<String>; fn delete(&self, id); }
  trait Mounter     { async fn mount(&self, fs: Arc<DriveFs>, opts: &MountOptions) -> Result<MountHandle>;
                      async fn unmount(&self, h: &MountHandle) -> Result<()>;
                      fn suggest_mount_points(&self) -> Vec<String>; }   // win: 빈 문자, mac: 볼륨 이름
  trait Autostart   { fn set_enabled(&self, on: bool) -> Result<()>; fn is_enabled(&self) -> bool; }
  trait Shell       { fn reveal(&self, path: &Path); }
  fn platform() -> Platform  // cfg 로 구현 선택
  ```
- UI 는 OS 에 따라 문구만 달라진다(“드라이브 문자” ↔ “볼륨 이름”) — `platform_info` 명령으로 받는다.

### 2.2 macOS 마운트 방식 결정
| 후보 | 장점 | 단점 | 결론 |
|---|---|---|---|
| macFUSE | 성능 | 커널 확장 설치·재부팅·보안 승인 필요 | ✗ |
| File Provider 확장 | 공식 | 앱 확장·서명·엔타이틀먼트 필수, 드라이브형 UX 아님 | 후속 검토 |
| **루프백 WebDAV + `mount_webdav`/NetFS** | 드라이버 불필요, 일반 사용자 권한, Finder 볼륨으로 표시 | Finder 의 `._*` 파일, 잦은 PROPFIND | **채택** (`._*`, `.DS_Store` 는 서버 측에서 로컬 메모리로 흡수, 메타 캐시로 PROPFIND 비용 흡수) |

- 각 드라이브마다 `127.0.0.1:<임의 포트>` 에 WebDAV 서버를 띄우고, 무작위 경로 토큰(`/<token>/`) 으로 다른 로컬 프로세스의 우연한 접근을 막는다.
- 마운트: `mount_webdav -S -v <볼륨이름> http://127.0.0.1:port/token/ <마운트지점>` (마운트 지점: `~/Library/Application Support/FlowDrive/mnt/<id>`), 사용자 표시 이름으로 Finder 사이드바/데스크톱에 노출. 해제: `umount` → 실패 시 `diskutil unmount force`.
- Windows 는 동일 `DriveFs` 를 WinFsp 파일시스템 어댑터로 노출한다(후속 단계). WebDAV 어댑터는 Windows 에서 대체 경로로도 쓸 수 있다(`net use`).

### 2.3 VFS 동작 (core::vfs::DriveFs)
- **읽기**: `read(path, offset, len)` → 1 MiB 블록 단위로 캐시 조회 → 없으면 `RemoteFs::read_range` (SFTP: seek+read, WebDAV/S3: HTTP Range, FTP: REST+RETR). 순차 읽기 감지 시 다음 2 블록 선행 읽기 → 동영상 스트리밍.
- **쓰기**: 열린 파일 핸들은 스테이징 임시 파일에 기록. 닫힐 때(WebDAV PUT 완료 시) 업로드 큐에 등록하고 즉시 성공 반환 → 큐 워커가 업로드(S3 는 8 MiB 이상이면 멀티파트). 업로드 중 파일은 메타 캐시에서 로컬 크기로 보이도록 오버레이.
- **메타 캐시**: `stat`/`list` 결과 5초 TTL, 쓰기·삭제·이름변경 시 무효화.
- **재시도**: 네트워크 오류는 0.5s→1s→2s→4s 최대 4회, 세션 재생성. 인증 실패는 재시도하지 않음.
- **읽기 전용**: 모든 변경 연산 `EROFS`.

### 2.4 데이터
- 설정: `<config_dir>/FlowDrive/drives.json`, `settings.json` (비밀번호·키 암호 없음).
- 비밀: SecretStore 키 `flowdrive:<drive_id>:password` / `:passphrase` / `:secret_key`.
- SFTP 지문: `DriveConfig.host_key_sha256` 에 승인 후 저장.

### 2.5 UI 화면
1. 메인: 드라이브 카드 목록(상태 점, 종류 아이콘, 마운트 위치, 연결/해제/열기/편집/삭제), 빈 상태 안내.
2. 추가 마법사 1단계: 종류 선택(SFTP / WebDAV / FTP·FTPS / S3).
3. 추가 마법사 2단계: 종류별 필드 + S3 서비스 프리셋 + 고급(원격 폴더, 볼륨 이름, 읽기 전용, 자동 연결, 프록시) + `연결 시험`.
4. 지문 확인 대화상자(SFTP 첫 연결).
5. 전송 현황(업로드 큐: 진행률, 실패 재시도).
6. 설정(언어, 로그인 시 실행, 창 닫으면 트레이로, 캐시 크기, 정보/라이선스).

## 3. 검증 계획
- 단위 테스트: 경로 정규화, 블록 캐시, S3 프리셋, 오류 분류, 설정 직렬화.
- 통합 테스트(Docker 로 실제 서버): SFTP(atmoz/sftp), WebDAV/FTP/S3(rclone serve / MinIO) 각각에 대해 list·read_range·write·rename·delete·mkdir.
- E2E(macOS): 앱에서 드라이브 추가 → 마운트 → 셸로 `ls`, `cat`, `cp`, `mv`, `rm` → 서버 측 결과 확인 → 해제.
- 스크린샷 ≥ 5: 빈 메인, 종류 선택, 폼(S3 프리셋), 연결 시험 결과, 연결된 목록, Finder 볼륨, 전송 현황, 설정.

## 4. 설계 검증 (2026-11-16)

| 검증 항목 | 방법 | 결과 |
|---|---|---|
| macOS 에서 드라이버 없이, 관리자 권한 없이 마운트 가능한가 | 스파이크: Docker `rclone serve webdav` → `mount_webdav -S -v SpikeDrive http://127.0.0.1:18080/ <사용자 폴더>` → `ls`/`cat` → `umount` | ✅ rc=0, `mounted by <user>`, 읽기·해제 정상 |
| 요구사항 F1–F18 이 모듈에 빠짐없이 배정되었는가 | 표 1 ↔ 2장 모듈 대조 | ✅ F19 만 후속(확장 지점: `RemoteFs` trait) |
| core 에 OS 의존 코드가 없는가 | `flowdrive-core` 에 `cfg(target_os)`·OS crate 금지, CI 성격 검사: `grep -r "target_os" crates/flowdrive-core` 가 비어야 함 | 구현 단계에서 검사 |
| Windows 로 옮길 때 바뀌는 부분이 platform 뿐인가 | Windows 는 `SecretStore`(DPAPI)·`Mounter`(WinFsp)·`Autostart`(Run 키)만 새로 구현, UI·core·셸은 그대로 | ✅ 설계상 충족 |
| 루프백 서버 보안 | 127.0.0.1 바인딩 + 무작위 경로 토큰, 외부 인터페이스 노출 없음 | ✅ |
| `/Volumes/<이름>` 에 마운트 가능한가 (Finder 사이드바 노출) | 스파이크: URL 마지막 경로를 볼륨 이름으로 `http://127.0.0.1:port/<token>/<이름>/` → `osascript -e 'mount volume "…"'`(NetFS) | ✅ `/Volumes/SpikeDrive`, `mounted by <user>`. 채택(실패 시 `mount_webdav` 로 앱 폴더에 대체 마운트) |
| 위험: Finder 의 `._*`/`.DS_Store` 쓰기가 원격을 오염 | DAV 어댑터에서 AppleDouble/`.DS_Store` 를 메모리 전용으로 처리 | 반영 |
| 위험: WebDAV PUT 은 닫힘 전에 전체 본문을 보냄 → 백그라운드 업로드 의미 | PUT 수신 = 로컬 스테이징 완료 시점에 응답, 원격 업로드는 큐에서 비동기 | 반영 |

결정: Tauri 2 + React(TS) UI, Rust workspace(`flowdrive-core`, `flowdrive-platform`, `src-tauri`). 1단계는 macOS, 2단계 Windows(WinFsp).

## 5. 구현 결과 (macOS 1단계)

| 영역 | 위치 | 비고 |
|---|---|---|
| 공통 core | `crates/flowdrive-core` | OS 코드 0줄 (`grep target_os` 결과 없음). SFTP(russh) · WebDAV(reqwest) · FTP/FTPS(suppaftp, CP949) · S3(rusty-s3, 멀티파트) |
| VFS | `crates/flowdrive-core/src/vfs.rs` | 1 MiB 블록 LRU + 선행 읽기 2블록, 스테이징 → 업로드 큐, 재시도(0.5→4s, 4회) · 오프라인 시 1회 3초 제한, 메타 캐시 5초, `._*`/`.DS_Store` 로컬 처리 |
| 루프백 서버 | `crates/flowdrive-core/src/dav.rs` | 127.0.0.1 + 24자 무작위 토큰, NFC 정규화(macOS 자소 분리 방지) |
| 환경 의존 | `crates/flowdrive-platform/src/{macos,windows}` | mac: 키체인 · NetFS(`mount volume`)→`mount_webdav` 대체 · LaunchAgent. win: DPAPI · Run 키 (마운터는 2단계) |
| 앱 셸 | `src-tauri` | `Drives` 는 `Notifier` trait 로 Tauri 와 분리 → 같은 로직을 검증 브리지에서도 사용 |
| UI | `ui/src` | 한국어/English, 라이트/다크, 마법사·목록·전송·설정 |
| 아이콘 | `assets/make_icon.py` | 1024 마스터 → `tauri icon` 으로 icns/ico/png, 메뉴 막대용 템플릿 아이콘 |

## 6. 검증 결과 (2026-11-16)

| 단계 | 방법 | 결과 |
|---|---|---|
| 단위 테스트 | `cargo test -p flowdrive-core` (경로, 설정·비밀 미저장, S3 프리셋, PROPFIND 파싱, FTP LIST/MLSD, CP949, 서버 재시작 복구, 읽기 전용) | 10/10 통과 |
| 실서버 통합 | Docker: rclone(SFTP·WebDAV·FTP) + MinIO(S3). 접속·잘못된 비밀번호=Auth·호스트 키 TOFU·mkdir·3 MiB 업로드·Range 읽기·이름 변경·비어있지 않은 폴더 삭제 거부·삭제·17 MiB 멀티파트·백그라운드 업로드 | 5/5 통과 |
| macOS 마운트 E2E | `mount_e2e` × 4 프로토콜: `/Volumes` 마운트 → mkdir·쓰기·5 MiB `cp`+`cmp`·`mv`·`tail -c`·서버 측 NFC 이름/`._` 없음·크기 확인 → 삭제 → 해제 | 4/4 ALL PASS |
| UI + 실제 백엔드 | 같은 UI 번들을 `tools/devbridge`(실제 `Drives`)에 연결해 브라우저 패널에서 조작 | 아래 시나리오 전부 통과 |
| 패키징 · 서명 | `NOTARY_PROFILE=… tools/package_macos.sh`: 유니버설(arm64+x86_64) 빌드 → Developer ID 서명(hardened runtime, 보안 타임스탬프) → DMG 서명 → 공증 → 스테이플 | 앱 34 MiB, DMG 15 MB. 공증 Accepted, `stapler validate` 통과, `spctl` DMG·앱 모두 `accepted / Notarized Developer ID`, 다운로드 격리 속성을 붙인 사본도 실행 후 오류 없음 |

UI 시나리오: 빈 화면 → 종류 선택 → 필수 항목 검증 → SFTP 첫 연결 지문 확인·신뢰 → 연결 시험(항목 4개) → 저장하고 연결(`/Volumes/사내 NAS`)
→ 40 MiB 저장 0.18 초 반환·서버 사본 `cmp` 일치 → S3 프리셋(NAVER 자동 채움) → 잘못된 비밀 키 = 로그인 실패 표시 → MinIO 연결
→ 30 MiB 저장 0.13 초·되읽기 일치 → **서버 중지**: 첫 접근 4초 후 오프라인, 이후 즉시 실패(멈춤 없음), 오프라인 저장 성공·대기
→ **서버 재시작**: 11초 내 업로드 완료·연결 복귀 → Finder 에서 꺼내기(umount) 3초 내 감지 → 편집(저장된 비밀번호 유지) → 삭제 시 키체인 항목·마운트 0개.

검증 중 발견해 고친 결함: (1) 서버 재시작 시 `connection refused` 를 재연결 대상으로 보지 않아 오프라인 처리가 안 됨,
(2) 대기 중 덮어쓴 업로드 항목이 "연결 대기"로 남음, (3) MinIO 선택 시 이전 서비스 엔드포인트가 남음, (4) 종류 배지 글자 정렬,
(5) 재연결 상태 색상·전송 배지 중복 집계. (1)(2) 는 회귀 테스트 `vfs::tests::survives_server_restart` 로 고정.

스크린샷: `docs/screenshots/01-…07-*.jpg` 화면별 7장(헤드리스 Chrome 2배, 실제 UI·실제 백엔드·실제 마운트), `00-app-icon.jpg` 아이콘 크기별 모음. 1차 검증 때 찍은 오프라인·다크 모드 등은 `docs/screenshots/verification/`.

화면 촬영 중 발견해 고친 버그: 이름이 긴 한글 드라이브(`미디어 아카이브`)는 마운트가 되고도 "mount not visible" 오류가 났습니다. `mount` 목록이 원본 URL을 약 90바이트에서 자르는데 퍼센트 인코딩된 한글 이름이 그보다 길어, URL 전체를 비교하던 마운트 확인이 실패한 것입니다. 드라이브마다 고유한 `http://127.0.0.1:<port>/<token>/` 부분이 남아 있고 그 앞부분이 일치하면 같은 마운트로 보도록 고쳤습니다(`find_in` 회귀 테스트).
한계: 데스크톱 제어 권한이 없어 Tauri 창·메뉴 막대·Finder 화면은 캡처하지 못함(마운트는 셸로 확인). Windows 마운터(WinFsp)는 2단계.
