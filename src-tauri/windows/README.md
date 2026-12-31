# Windows bundle files

- `installer-hooks.nsh` — NSIS hook: installs WinFsp when it is missing.
- `winfsp.msi` — the WinFsp 2.1 installer (not committed). Only the installer build bundles it
  (`--config src-tauri\tauri.nsis.conf.json`, done by `tools\package_windows.ps1`);
  `cargo build` / `pnpm tauri dev` don't need it. Fetch it with:

```powershell
winget download --id WinFsp.WinFsp --download-directory $env:TEMP\winfsp
Copy-Item (Get-ChildItem $env:TEMP\winfsp\*.msi | Select-Object -First 1).FullName src-tauri\windows\winfsp.msi
```

Licence: WinFsp is used under the FLOSS exception to its GPLv3 (docs/WINDOWS.md 9.3). Bundle only the
unmodified MSI released by the WinFsp project.
