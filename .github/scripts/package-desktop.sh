#!/bin/bash
# Packs the desktop app and `hl`, which it needs beside it, into one file in dist/.
#
#   package-desktop.sh VERSION linux-x86_64|linux-arm64|windows-x86_64 FOLDER    the folder has the finished programs
#   package-desktop.sh VERSION macos-universal FOLDER FOLDER                     one folder for each processor
set -euo pipefail

version="$1" system="$2" programs="$3"
name="anamnesis-desktop-$version-$system"
icon=apps/ios/App/Assets.xcassets/AppIcon.appiconset/icon.png
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p dist

# What the program contains from others and must be named with it.
licences() {
  mkdir -p "$1"
  cp crates/desktop/assets/HankenGrotesk-OFL.txt crates/desktop/assets/lucide-LICENSE.txt "$1/"
  cp crates/desktop/models/README.md "$1/text-recognition-models.md"
}

case "$system" in
  linux-*)
    mkdir "$work/$name"
    install -m 0755 "$programs/hl-desktop" "$programs/hl" "$work/$name/"
    cp "$icon" "$work/$name/anamnesis.png"
    licences "$work/$name/licences"
    tar -C "$work" -czf "dist/$name.tar.gz" "$name"
    ;;
  windows-*)
    mkdir "$work/$name"
    cp "$programs/hl-desktop.exe" "$programs/hl.exe" "$work/$name/"
    licences "$work/$name/licences"
    out="$PWD/dist/$name.zip"
    rm -f "$out"
    (cd "$work" && 7z a -tzip "$(cygpath -w "$out")" "$name" > /dev/null)
    ;;
  macos-universal)
    contents="$work/Anamnesis.app/Contents"
    mkdir -p "$contents/MacOS" "$contents/Resources" "$work/icon.iconset"
    for program in hl-desktop hl; do
      lipo -create "$programs/$program" "$4/$program" -output "$contents/MacOS/$program"
    done
    for size in 16 32 128 256 512; do
      sips -z $size $size "$icon" --out "$work/icon.iconset/icon_${size}x$size.png" > /dev/null
      sips -z $((size * 2)) $((size * 2)) "$icon" --out "$work/icon.iconset/icon_${size}x$size@2x.png" > /dev/null
    done
    iconutil -c icns "$work/icon.iconset" -o "$contents/Resources/icon.icns"
    licences "$contents/Resources/licences"
    cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Anamnesis</string>
  <key>CFBundleDisplayName</key><string>Anamnesis</string>
  <key>CFBundleIdentifier</key><string>app.anamnesis.desktop</string>
  <key>CFBundleExecutable</key><string>hl-desktop</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>${MACOSX_DEPLOYMENT_TARGET:?}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.medical</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
    # Without an account at Apple there is only a signature without a name. Macs with Apple's processors need one.
    codesign --force --sign - "$contents/MacOS/hl"
    codesign --force --sign - "$work/Anamnesis.app"
    codesign --verify --strict --deep "$work/Anamnesis.app"
    rm -f "dist/$name.zip"
    ditto -c -k --keepParent "$work/Anamnesis.app" "dist/$name.zip"
    ;;
  *) echo "unknown system $system" >&2; exit 2 ;;
esac
ls -l dist
