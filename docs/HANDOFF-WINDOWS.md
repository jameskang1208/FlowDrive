# Windows 2단계 인수인계

Windows 작업 안내는 **[WINDOWS.md](WINDOWS.md)** 한 곳에 모았습니다 (환경 설치 · 빌드 · WinFsp 구현 · 검증 · 설치 파일 · 서명).

요약:
- macOS 1단계는 완료 · 검증 · Developer ID 서명 · 공증까지 끝났습니다 (`tools/package_macos.sh`).
- 공통 core · UI · 앱 셸은 Windows 에서도 그대로 씁니다.
- Windows 에서 할 일: ① Windows 모듈 첫 컴파일 ② `drives.rs` 의 `mount_point` 처리 1곳 ③ **WinFsp 마운터** ④ 트레이 아이콘
  ⑤ 검증(마운트 E2E Windows 판 포함) ⑥ NSIS 설치 파일 + WinFsp 동반 설치 + 코드 서명.
- WinFsp 라이선스: 소스 공개(MIT) + FLOSS 예외로 결정 (WINDOWS.md 9.3).
- Windows 코드는 macOS 에서 컴파일·실행해 보지 않았습니다.
