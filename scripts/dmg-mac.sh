#!/bin/sh
# Puts "target/Authizi.app" (see bundle-mac.sh) in target/authizi-macos-universal.dmg,
# next to a shortcut to Applications to drag it onto.
set -e
cd "$(dirname "$0")/.."
dir=target/dmg
rm -rf "$dir"
mkdir -p "$dir"
ditto target/Authizi.app "$dir/Authizi.app"
ln -s /Applications "$dir/Applications"
hdiutil create -volname Authizi -srcfolder "$dir" -format UDZO -ov target/authizi-macos-universal.dmg
