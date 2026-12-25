#!/bin/bash
# One command from source to FlowHub: set the version, build + sign + notarize
# the macOS DMG, upload it (plus a Windows installer built elsewhere) and,
# with --publish, make it public.
#
#   NOTARY_PROFILE=<profile> tools/release.sh 0.3.0 --notes-file notes.md --publish
#   NOTARY_PROFILE=<profile> tools/release.sh 0.3.0 --notes "- 바뀐 점" --win ~/Downloads/FlowDrive_0.3.0_x64-setup.exe
#   tools/release.sh 0.3.0 --notes "- 바뀐 점" --dry-run
#
#   <version>            The version users will see. It is written into package.json,
#                        src-tauri/tauri.conf.json and Cargo.toml so the app, the file
#                        name and FlowHub agree (the in-app update check compares them).
#   --notes / --notes-file   What changed, for users (Markdown). Required.
#   --win <setup.exe>    Windows installer for the same version, built on a Windows PC
#                        with tools\package_windows.ps1. FlowHub takes all files of a
#                        version in one upload, so pass it here or the version is macOS only.
#   --publish            Make the version public after upload. Without it the version is
#                        only saved (publish later: flowhub.mjs publish flowdrive <version>).
#   --skip-build         Upload the DMG already in target/ for this version.
#   --dry-run            Change and upload nothing; show what would happen.
#
# Needs: tools/package_macos.sh prerequisites (Developer ID identity, NOTARY_PROFILE),
# node, the FlowHub CLI (~/.claude/skills/flowhub-upload/flowhub.mjs) and its token
# (~/.config/flowhub/token). An un-notarized DMG is not uploaded unless
# ALLOW_UNNOTARIZED=1.
set -euo pipefail
cd "$(dirname "$0")/.."

SLUG=flowdrive
FH="${FLOWHUB_CLI:-$HOME/.claude/skills/flowhub-upload/flowhub.mjs}"

VERSION="" NOTES=() WIN="" PUBLISH=0 SKIP_BUILD=0 DRY=0
while [ $# -gt 0 ]; do
  case "$1" in
    --notes|--notes-file) [ $# -ge 2 ] || { echo "$1 needs a value" >&2; exit 2; }; NOTES=("$1" "$2"); shift 2 ;;
    --win) [ $# -ge 2 ] || { echo "--win needs a path" >&2; exit 2; }; WIN="$2"; shift 2 ;;
    --publish) PUBLISH=1; shift ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --dry-run) DRY=1; shift ;;
    -h|--help) sed -n '2,26p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) [ -z "$VERSION" ] || { echo "unexpected argument: $1" >&2; exit 2; }; VERSION="$1"; shift ;;
  esac
done

[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || { echo "usage: tools/release.sh <version, e.g. 0.3.0> --notes-file <md> [--win <exe>] [--publish] [--dry-run]" >&2; exit 2; }
[ ${#NOTES[@]} -eq 2 ] || { echo "--notes or --notes-file is required (what changed, for users)" >&2; exit 2; }
[ "${NOTES[0]}" != "--notes-file" ] || [ -f "${NOTES[1]}" ] || { echo "notes file not found: ${NOTES[1]}" >&2; exit 2; }
command -v node >/dev/null || { echo "node not found on PATH" >&2; exit 1; }
[ -f "$FH" ] || { echo "FlowHub CLI not found: $FH (install the flowhub-upload skill)" >&2; exit 1; }
if [ -n "$WIN" ]; then
  [ -f "$WIN" ] || { echo "Windows installer not found: $WIN" >&2; exit 2; }
  case "$(basename "$WIN")" in *"_${VERSION}_"*) ;; *) echo "Windows installer is not version $VERSION: $(basename "$WIN")" >&2; exit 2 ;; esac
fi

CURRENT=$(grep -m1 '"version"' src-tauri/tauri.conf.json | sed 's/.*: "\(.*\)".*/\1/')
DMG="target/release/bundle/dmg/FlowDrive_${VERSION}_universal.dmg"
NOTARIZE=1
if [ -z "${NOTARY_PROFILE:-}" ]; then
  [ "${ALLOW_UNNOTARIZED:-0}" = 1 ] || [ $SKIP_BUILD = 1 ] || [ $DRY = 1 ] || {
    echo "NOTARY_PROFILE is not set. Gatekeeper blocks an un-notarized DMG, so it is not uploaded (ALLOW_UNNOTARIZED=1 to do it anyway)." >&2; exit 1; }
  NOTARIZE=0
fi

[ $NOTARIZE = 1 ] || [ $SKIP_BUILD = 1 ] || [ "${ALLOW_UNNOTARIZED:-0}" = 1 ] || echo "!! NOTARY_PROFILE is not set — a real run stops before building."
echo "== FlowDrive $CURRENT -> $VERSION"
echo "   macOS:   $DMG  ($([ $SKIP_BUILD = 1 ] && echo "already built" || { [ $NOTARIZE = 1 ] && echo "build, sign, notarize" || echo "build, sign, NOT notarized"; }))"
echo "   Windows: ${WIN:-none — this version will be macOS only}"
echo "   FlowHub: $SLUG v$VERSION, $([ $PUBLISH = 1 ] && echo "upload and PUBLISH" || echo "upload and save (not public)")"

set_version() {
  perl -0pi -e 's/("version":\s*")[^"]*"/${1}'"$VERSION"'"/' package.json src-tauri/tauri.conf.json
  # [workspace.package] version — the crates inherit it
  perl -0pi -e 's/(\[workspace\.package\]\s*\nversion = ")[^"]*"/${1}'"$VERSION"'"/' Cargo.toml
  grep -q "\"version\": \"$VERSION\"" package.json && grep -q "\"version\": \"$VERSION\"" src-tauri/tauri.conf.json && grep -q "^version = \"$VERSION\"" Cargo.toml \
    || { echo "could not set the version in package.json / tauri.conf.json / Cargo.toml" >&2; exit 1; }
}

FILES=(--file "$DMG::macos/universal/installer")
[ -z "$WIN" ] || FILES+=(--file "$WIN::windows/x64/installer")
UPLOAD=(node "$FH" release "$SLUG" --version "$VERSION" "${FILES[@]}" "${NOTES[@]}")
[ $PUBLISH = 0 ] || UPLOAD+=(--publish)

if [ $DRY = 1 ]; then
  echo "== dry run: nothing is changed, built or uploaded"
  [ "$CURRENT" = "$VERSION" ] || echo "   would set the version in package.json, src-tauri/tauri.conf.json, Cargo.toml"
  [ $SKIP_BUILD = 1 ] || echo "   would run tools/package_macos.sh"
  if [ -f "$DMG" ]; then "${UPLOAD[@]}" --dry-run; else echo "   would run: ${UPLOAD[*]}"; fi
  exit 0
fi

if [ $SKIP_BUILD = 0 ]; then
  [ "$CURRENT" = "$VERSION" ] || { echo "== 1) version"; set_version; }
  echo "== 2) build (tools/package_macos.sh)"
  tools/package_macos.sh
fi
[ -f "$DMG" ] || { echo "DMG not found: $DMG" >&2; exit 1; }
# The app inside must be the version on the label.
BUILT=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' target/universal-apple-darwin/release/bundle/macos/FlowDrive.app/Contents/Info.plist 2>/dev/null || true)
[ "$BUILT" = "$VERSION" ] || { echo "built app is version '${BUILT:-?}', not $VERSION — rebuild without --skip-build" >&2; exit 1; }
if [ "${ALLOW_UNNOTARIZED:-0}" != 1 ]; then
  xcrun stapler validate "$DMG" >/dev/null 2>&1 || { echo "DMG is not notarized: $DMG (ALLOW_UNNOTARIZED=1 to upload anyway)" >&2; exit 1; }
fi

echo "== 3) FlowHub"
"${UPLOAD[@]}"

echo "== done. Commit the version change and tag it:"
echo "   git commit -am 'release: v$VERSION' && git tag v$VERSION"
