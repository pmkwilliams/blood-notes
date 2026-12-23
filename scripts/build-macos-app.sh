#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.blood/bin:$PATH"

VERSION="${VERSION:-0.1.0}"
OUT_DIR="${OUT_DIR:-$ROOT/dist}"
mkdir -p "$OUT_DIR"

echo "==> Building Blood Core + CLI + Rune release binary for macOS..."
"$ROOT/scripts/build-all.sh"

APP_NAME="Blood Notes"
APP_BUNDLE="$OUT_DIR/${APP_NAME}.app"
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" "$APP_BUNDLE/Contents/Frameworks"

cp "$ROOT/app/target/release/blood-notes" "$APP_BUNDLE/Contents/MacOS/blood-notes"
cp "$ROOT/blood/ffi/libblood_notes_core.dylib" "$APP_BUNDLE/Contents/MacOS/libblood_notes_core.dylib"
chmod +x "$APP_BUNDLE/Contents/MacOS/blood-notes"

# Generate AppIcon.icns from assets/icon-1024.png using native macOS sips + iconutil
if [[ -f "$ROOT/assets/icon-1024.png" ]] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  ICONSET="$(mktemp -d)/AppIcon.iconset"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$ROOT/assets/icon-1024.png" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$ROOT/assets/icon-1024.png" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
  rm -rf "$(dirname "$ICONSET")"
fi

cat > "$APP_BUNDLE/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Blood Notes</string>
  <key>CFBundleExecutable</key>
  <string>blood-notes</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>dev.bloodnotes.app</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Blood Notes</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>14.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key>
      <string>Blood Notes Pairing</string>
      <key>CFBundleURLSchemes</key>
      <array>
        <string>bloodnotes</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
EOF

# Ad-hoc code sign the bundle so macOS Apple Silicon runs it cleanly
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$APP_BUNDLE"
fi

# Package drag-to-Applications DMG
DMG_STAGE="$(mktemp -d)"
cp -R "$APP_BUNDLE" "$DMG_STAGE/"
ln -s /Applications "$DMG_STAGE/Applications"
DMG_PATH="$OUT_DIR/Blood-Notes-macos-arm64.dmg"
rm -f "$DMG_PATH"
hdiutil create -volname "Blood Notes" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH"
rm -rf "$DMG_STAGE"

# Also package zipped .app and CLI tools (MCP + Sync server)
ZIP_PATH="$OUT_DIR/Blood-Notes-macos-arm64.app.zip"
rm -f "$ZIP_PATH"
(cd "$OUT_DIR" && ditto -c -k --sequesterRsrc --keepParent "${APP_NAME}.app" "$ZIP_PATH")

CLI_STAGE="$(mktemp -d)"
mkdir -p "$CLI_STAGE/blood-notes-cli"
cp "$ROOT/blood/mcp/blood-notes-mcp" "$CLI_STAGE/blood-notes-cli/"
cp "$ROOT/blood/server/blood-notes-server" "$CLI_STAGE/blood-notes-cli/"
cp "$ROOT/blood/ffi/libblood_notes_core.dylib" "$CLI_STAGE/blood-notes-cli/"
cp "$ROOT/blood/ffi/blood_notes.h" "$CLI_STAGE/blood-notes-cli/"
tar -czf "$OUT_DIR/blood-notes-macos-arm64-cli.tar.gz" -C "$CLI_STAGE" blood-notes-cli
rm -rf "$CLI_STAGE"

echo ""
echo "macOS release artifacts ready:"
ls -lh "$DMG_PATH" "$ZIP_PATH" "$OUT_DIR/blood-notes-macos-arm64-cli.tar.gz"
