#!/bin/sh
# Builds "target/Authizi.app". Set BIN to package an already-built binary instead.
set -e
cd "$(dirname "$0")/.."
if [ -z "$BIN" ]; then
  cargo build --release
  BIN=target/release/authizi
fi
app="target/Authizi.app"
mkdir -p "$app/Contents/MacOS"
cp "$BIN" "$app/Contents/MacOS/authizi"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Authizi</string>
  <key>CFBundleIdentifier</key><string>local.authizi</string>
  <key>CFBundleExecutable</key><string>authizi</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSCameraUsageDescription</key><string>Authizi uses the camera only to read QR codes you show it.</string>
</dict></plist>
PLIST
codesign --force --sign - "$app"
echo "Built $app"
