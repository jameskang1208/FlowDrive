# FlowDrive

SFTP · WebDAV · FTP/FTPS · S3 호환 저장소를 **로컬 드라이브처럼** 연결하는 트레이(메뉴 막대) 앱.
Windows · macOS 지원 — Windows 빌드는 [Windows 구현 · 빌드 가이드](docs/WINDOWS.md) 참고.

- 내려받지 않고 사용: 1 MiB 블록 캐시 + 순차 읽기 선행 읽기 → 큰 동영상도 받으면서 재생
- 백그라운드 업로드: 저장은 즉시 끝나고 업로드는 큐에서 처리 (전송 화면에서 확인)
- 끊김 대응: 재시도 · 자동 재연결, 오프라인일 땐 빠르게 실패해서 Finder가 멈추지 않음
- 이름 바꾸기 · 이동은 서버에서 직접 (SFTP rename, WebDAV MOVE, FTP RNFR/RNTO, S3 copy)
- SFTP: 비밀번호 / 키(RSA·ECDSA·Ed25519), 서버 지문 확인(TOFU)
- WebDAV/FTPS: 자체 서명 인증서 허용 옵션, FTP: CP949(EUC-KR) 파일 이름
- S3: AWS · R2 · B2 · Wasabi · NAVER · NHN · MinIO 프리셋, 8 MiB 멀티파트 업로드
- 비밀번호는 OS 비밀 저장소에만 (macOS 키체인 / Windows DPAPI), 텔레메트리 없음
- 한국어 / English

설계와 검증 기록: [docs/DESIGN.md](docs/DESIGN.md) · 스크린샷: [docs/screenshots](docs/screenshots)

| 드라이브 목록 | 전송 |
|---|---|
| ![드라이브 목록](docs/screenshots/05-drives-connected.jpg) | ![전송](docs/screenshots/06-transfers.jpg) |
| ![연결 시험](docs/screenshots/03-sftp-test-ok.jpg) | ![S3 프리셋](docs/screenshots/04-s3-presets.jpg) |

화면 전체: 01 빈 목록 · 02 종류 선택 · 03 SFTP 연결 시험 · 04 S3 프리셋 · 05 연결됨 · 06 전송 · 07 설정,
앱 아이콘: [00-app-icon.jpg](docs/screenshots/00-app-icon.jpg)

## 구조

```
crates/flowdrive-core       OS 무관 공통 모듈: 백엔드, VFS(캐시·업로드 큐·재연결), 루프백 WebDAV 서버, 설정
crates/flowdrive-platform   환경 의존 부분만: SecretStore · Mounter · Autostart · reveal
  ├ src/macos               키체인, NetFS/mount_webdav 마운트, LaunchAgent
  └ src/windows             DPAPI, Run 키, WinFsp 마운터
src-tauri                   앱 셸(공통): 명령, 트레이, 드라이브 수명주기
ui                          공통 UI (React + TypeScript)
tools/testserver            검증용 SFTP/WebDAV/FTP/S3 서버 (Docker)
tools/devbridge             검증용: 실제 백엔드 + UI 를 브라우저로 (Tauri 창 없이)
tools/package_macos.sh      서명 · DMG · 공증 · 스테이플 (Finder 스크립팅 없음)
```

macOS 는 드라이버 없이 동작합니다. 드라이브마다 `127.0.0.1` 에만 열리는 WebDAV 서버(무작위 경로 토큰)를
띄우고, macOS 내장 WebDAV 클라이언트로 `/Volumes/<이름>` 에 마운트합니다(관리자 권한 불필요).

## 빌드

```bash
pnpm install
```

배포용(유니버설 · Developer ID 서명 · 공증 · 스테이플) DMG:

```bash
NOTARY_PROFILE=<notarytool 프로필> tools/package_macos.sh
```

`NOTARY_PROFILE` 없이 실행하면 서명만 하고 공증은 건너뜁니다. 프로필은 한 번만 만들면 됩니다:
`xcrun notarytool store-credentials <프로필> --apple-id <Apple ID> --team-id <팀 ID>`.

FlowHub 에 새 버전 올리기(버전 맞추기 → 빌드·서명·공증 → 업로드 → 공개)를 한 번에:

```bash
NOTARY_PROFILE=<notarytool 프로필> tools/release.sh 0.3.0 --notes-file notes.md --publish
```

`--publish` 를 빼면 저장만 하고 공개하지 않습니다. `--dry-run` 은 아무것도 바꾸지 않고 할 일만 보여 줍니다.
Windows 설치 파일은 Windows PC 에서 `tools\package_windows.ps1` 로 만든 뒤 `--win <setup.exe>` 로 함께 올립니다
(FlowHub 는 한 버전의 파일을 한 번에 받습니다). FlowHub CLI 와 토큰은 `flowhub-upload` 스킬의 것을 씁니다.

앱은 처음 실행할 때 FlowHub(flowhub.im)에 설치 사실을 한 번 알리고(항상), 사용자가 켠 경우에만 업데이트를 확인합니다
(`crates/flowdrive-core/src/flowhub.rs`). 보내는 값은 제품 이름·버전·OS·CPU 뿐입니다.

아이콘 다시 만들기:

```bash
python3 assets/make_icon.py && pnpm tauri icon assets/icon.png -o src-tauri/icons
```

## 검증

```bash
cargo test -p flowdrive-core
```

실서버 통합 테스트(4개 프로토콜):

```bash
docker compose -f tools/testserver/docker-compose.yml up -d
```

```bash
FLOWDRIVE_IT=1 cargo test -p flowdrive-core --test integration -- --test-threads=1
```

UI 를 실제 백엔드에 연결해 브라우저에서 확인(검증 전용 브리지):

```bash
pnpm build && cargo run -p flowdrive-devbridge -- 4180
```

macOS 실제 마운트 E2E (`sftp` | `webdav` | `ftp` | `s3`):

```bash
cargo run -p flowdrive-platform --example mount_e2e -- sftp
```

## 라이선스

FlowDrive 는 [MIT 라이선스](LICENSE) 오픈소스입니다. 구성 요소의 라이선스는 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)에 있습니다
(의존성을 바꾸면 `python3 tools/gen_notices.py` 로 다시 만듭니다).

Windows 판은 WinFsp 를 사용하고 수정하지 않은 WinFsp 설치 파일을 함께 배포합니다(GPLv3 의 FLOSS 예외):

> WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos — https://github.com/winfsp/winfsp
