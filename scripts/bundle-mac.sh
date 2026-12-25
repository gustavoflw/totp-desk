#!/bin/sh
# Builds "target/TOTP Desk.app". Set BIN to package an already-built binary instead.
set -e
cd "$(dirname "$0")/.."
if [ -z "$BIN" ]; then
  cargo build --release
  BIN=target/release/totp-desk
fi
app="target/TOTP Desk.app"
mkdir -p "$app/Contents/MacOS"
cp "$BIN" "$app/Contents/MacOS/totp-desk"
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
