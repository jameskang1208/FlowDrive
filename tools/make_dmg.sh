#!/bin/sh
# Package target/release/bundle/macos/FlowDrive.app into a DMG without Finder
# scripting (works in CI / terminals without Automation permission).
set -e
cd "$(dirname "$0")/.."
APP=target/release/bundle/macos/FlowDrive.app
VER=$(grep -m1 '"version"' src-tauri/tauri.conf.json | sed 's/.*: "\(.*\)".*/\1/')
OUT=target/release/bundle/dmg/FlowDrive_${VER}_$(uname -m).dmg
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
hdiutil create -volname "FlowDrive" -srcfolder "$STAGE" -ov -format UDZO "$OUT" >/dev/null
rm -rf "$STAGE"
echo "$OUT"
