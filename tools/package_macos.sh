#!/bin/bash
# Build, sign, notarize and staple the macOS release (universal: Apple Silicon + Intel).
#
#   NOTARY_PROFILE=<profile> tools/package_macos.sh
#
# Signing:      the first "Developer ID Application" identity in the keychain
#               (override with SIGN_ID="Developer ID Application: …").
# Notarization: a notarytool keychain profile, created once with
#               xcrun notarytool store-credentials <profile> --apple-id <id> --team-id <TEAMID>
#               Without NOTARY_PROFILE the DMG is signed but not notarized.
# DMG is made with hdiutil (no Finder scripting, works without Automation permission).
set -euo pipefail
cd "$(dirname "$0")/.."

# Shells that don't load the rustup/Homebrew profile have no cargo/pnpm on PATH.
for d in "${CARGO_HOME:-$HOME/.cargo}/bin" /opt/homebrew/bin /usr/local/bin; do
  [ -d "$d" ] && case ":$PATH:" in *":$d:"*) ;; *) PATH="$d:$PATH" ;; esac
done
export PATH
for tool in cargo pnpm; do
  command -v "$tool" >/dev/null || { echo "$tool not found on PATH ($PATH)" >&2; exit 1; }
done

SIGN_ID="${SIGN_ID:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)}"
[ -n "$SIGN_ID" ] || { echo "No Developer ID Application identity in the keychain." >&2; exit 1; }
echo "Signing as: $SIGN_ID"

# Tauri signs the app (hardened runtime, secure timestamp) when APPLE_SIGNING_IDENTITY is set.
APPLE_SIGNING_IDENTITY="$SIGN_ID" pnpm tauri build --bundles app --target universal-apple-darwin

APP=target/universal-apple-darwin/release/bundle/macos/FlowDrive.app
codesign --verify --deep --strict --verbose=2 "$APP"
codesign -dv "$APP" 2>&1 | grep -E 'flags=.*runtime' >/dev/null || { echo "Hardened runtime missing" >&2; exit 1; }
lipo -archs "$APP/Contents/MacOS/flowdrive"

VER=$(grep -m1 '"version"' src-tauri/tauri.conf.json | sed 's/.*: "\(.*\)".*/\1/')
OUT=target/release/bundle/dmg/FlowDrive_${VER}_universal.dmg
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
hdiutil create -volname "FlowDrive" -srcfolder "$STAGE" -ov -format UDZO "$OUT" >/dev/null
codesign --force --timestamp --sign "$SIGN_ID" "$OUT"

if [ -z "${NOTARY_PROFILE:-}" ]; then
  echo "Signed, NOT notarized (set NOTARY_PROFILE): $OUT"
  exit 0
fi
LOG=$(xcrun notarytool submit "$OUT" --keychain-profile "$NOTARY_PROFILE" --wait --output-format json) || true
echo "$LOG"
if ! echo "$LOG" | grep -q '"status":"Accepted"'; then
  ID=$(echo "$LOG" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  [ -n "$ID" ] && xcrun notarytool log "$ID" --keychain-profile "$NOTARY_PROFILE" >&2
  echo "Notarization failed." >&2
  exit 1
fi
xcrun stapler staple "$OUT"
xcrun stapler validate "$OUT"
spctl -a -t open --context context:primary-signature -vv "$OUT"
shasum -a 256 "$OUT"
echo "Signed + notarized: $OUT"
