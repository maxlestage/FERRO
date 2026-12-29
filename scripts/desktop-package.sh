#!/bin/sh
# Packages FERRO Desktop as `ferro desktop` installs it: on macOS an application,
# `FERRO.app`, signed for this machine alone (ad hoc: Apple Silicon runs nothing unsigned);
# on Linux the program and its picture. What is trusted is the signature that the CI makes
# of the archive, not that one.
#
#   scripts/desktop-package.sh <ferro-desktop> <archive.tar.gz>
set -eu

program=$1
archive=$2
root=$(cd "$(dirname "$0")/.." && pwd)
version=$("$program" --version | cut -d ' ' -f 2)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$root/LICENSE" "$root/desktop/art/FONTS.txt" "$work/"

if [ "$(uname -s)" = Darwin ]; then
  contents=$work/FERRO.app/Contents
  mkdir -p "$contents/MacOS" "$contents/Resources"
  install -m 755 "$program" "$contents/MacOS/ferro-desktop"
  cp "$root/desktop/art/ferro.icns" "$contents/Resources/ferro.icns"
  cat > "$contents/Info.plist" << PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>io.github.maxlestage.ferro.desktop</string>
  <key>CFBundleName</key><string>FERRO</string>
  <key>CFBundleDisplayName</key><string>FERRO</string>
  <key>CFBundleExecutable</key><string>ferro-desktop</string>
  <key>CFBundleIconFile</key><string>ferro</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleLocalizations</key>
  <array><string>en</string><string>fr</string><string>es</string></array>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>© Maxime Nathan Lestage</string>
</dict>
</plist>
PLIST
  plutil -lint "$contents/Info.plist"
  cp "$work/LICENSE" "$work/FONTS.txt" "$contents/Resources/"
  codesign --force --sign - "$work/FERRO.app"
  codesign --verify --strict --verbose=2 "$work/FERRO.app"
  # Nothing of the attributes of macOS, which would be files of their own in the archive.
  COPYFILE_DISABLE=1 tar -czf "$archive" -C "$work" FERRO.app LICENSE FONTS.txt
else
  install -m 755 "$program" "$work/ferro-desktop"
  cp "$root/desktop/art/ferro.png" "$work/ferro.png"
  tar -czf "$archive" -C "$work" ferro-desktop ferro.png LICENSE FONTS.txt
fi
