#!/bin/sh
# Builds "target/Authizi.app". Set BIN to package an already-built binary instead.
set -e
cd "$(dirname "$0")/.."
if [ -z "$BIN" ]; then
  cargo build --release
  BIN=target/release/authizi
fi
app="target/Authizi.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# Made from packaging/authizi.svg with a margin around it, as macOS icons have.
cp packaging/authizi.icns "$app/Contents/Resources/"
cp "$BIN" "$app/Contents/MacOS/authizi"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Authizi</string>
  <key>CFBundleIdentifier</key><string>local.authizi</string>
  <key>CFBundleExecutable</key><string>authizi</string>
  <key>CFBundleIconFile</key><string>authizi</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSCameraUsageDescription</key><string>Authizi uses the camera only to read QR codes you show it.</string>
</dict></plist>
PLIST
# The hardened runtime stops other programs injecting code into the app. It then needs
# to be told that using the camera is intended.
codesign --force --sign - --options runtime --entitlements packaging/authizi.entitlements "$app"
echo "Built $app"
