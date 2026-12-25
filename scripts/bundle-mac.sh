#!/bin/sh
# Builds "target/TOTP Desk.app".
set -e
cd "$(dirname "$0")/.."
cargo build --release
app="target/TOTP Desk.app"
mkdir -p "$app/Contents/MacOS"
cp target/release/totp-desk "$app/Contents/MacOS/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>TOTP Desk</string>
  <key>CFBundleIdentifier</key><string>local.totp-desk</string>
  <key>CFBundleExecutable</key><string>totp-desk</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$app"
echo "Built $app"
