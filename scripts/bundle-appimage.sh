#!/bin/sh
# Builds target/authizi-linux-x86_64.AppImage. Needs `appimagetool`, or set APPIMAGETOOL.
# Set RUNTIME to a type2 runtime file to stop appimagetool downloading one.
set -e
cd "$(dirname "$0")/.."
cargo build --release --locked
dir=target/AppDir
rm -rf "$dir"
mkdir -p "$dir/usr/bin"
cp target/release/authizi "$dir/usr/bin/"
cp packaging/authizi.desktop packaging/authizi.svg "$dir/"
ln -s usr/bin/authizi "$dir/AppRun"
ARCH=x86_64 "${APPIMAGETOOL:-appimagetool}" ${RUNTIME:+--runtime-file "$RUNTIME"} \
  "$dir" target/authizi-linux-x86_64.AppImage
