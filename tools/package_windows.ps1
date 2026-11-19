# FlowDrive Windows package: WinFsp MSI → NSIS installer → (optional) signature check → SHA-256.
#
#   powershell -ExecutionPolicy Bypass -File tools\package_windows.ps1
#
# Signing happens inside `tauri build` when bundle.windows.certificateThumbprint is set
# (docs/WINDOWS.md 9.4); this script then verifies it.

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$msi = "src-tauri\windows\winfsp.msi"
if (-not (Test-Path $msi)) {
    Write-Host "Fetching WinFsp MSI..."
    $tmp = Join-Path $env:TEMP "flowdrive-winfsp"
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    winget download --id WinFsp.WinFsp --download-directory $tmp --accept-source-agreements --accept-package-agreements | Out-Host
    $found = Get-ChildItem $tmp -Filter *.msi | Select-Object -First 1
    if (-not $found) { throw "WinFsp MSI not found (winget download failed)" }
    Copy-Item $found.FullName $msi
}

pnpm install --frozen-lockfile
# The WinFsp MSI is bundled only here (tauri.nsis.conf.json), so dev builds don't need it.
pnpm tauri build --bundles nsis --config src-tauri\tauri.nsis.conf.json
if ($LASTEXITCODE -ne 0) { throw "tauri build failed" }

$setup = Get-ChildItem "target\release\bundle\nsis\*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $setup) { throw "installer not found" }

$sig = Get-AuthenticodeSignature $setup.FullName
Write-Host ("signature: " + $sig.Status)
$hash = (Get-FileHash -Algorithm SHA256 $setup.FullName).Hash.ToLower()
"$hash  $($setup.Name)" | Set-Content -Encoding ascii "$($setup.FullName).sha256"
Write-Host "installer: $($setup.FullName)"
Write-Host "sha256:    $hash"
