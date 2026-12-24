#!/bin/bash
# Builds the Rust core and its Swift bindings for the app. The output is not checked in.
#
#   build-core.sh --macos     this Mac only: enough for `swift build` and `swift test`
#   build-core.sh --ios       iPhone and simulator, plus this Mac; needs full Xcode
#   add --debug for an unoptimised core
#
# Installs nothing. It says what is missing instead.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$here/../.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target-ios}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export IPHONEOS_DEPLOYMENT_TARGET=18.4
export MACOSX_DEPLOYMENT_TARGET=15.0

mode=""; profile=release
for argument in "$@"; do
  case "$argument" in
    --macos|--ios) mode="$argument" ;;
    --debug) profile=debug ;;
    *) echo "unknown option: $argument" >&2; exit 2 ;;
  esac
done
[[ -n "$mode" ]] || { sed -n '2,9p' "$0"; exit 2; }

cd "$repo"
# Xcode's own build settings (SDKROOT and others) would break the host build.
unset SDKROOT LIBRARY_PATH CPATH || true

flags=()
[[ $profile == release ]] && flags+=(--release)
build() { cargo gc build --locked -p anamnesis-ffi ${flags[@]+"${flags[@]}"} "$@"; }

if [[ $mode == --ios ]]; then
  if [[ -z "${DEVELOPER_DIR:-}" && -d /Applications/Xcode.app ]]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
  fi
  xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1 || {
    echo "No iPhone SDK found. Install Xcode, open it once, then run this again." >&2; exit 1; }
  # Ask the toolchain Cargo will use, which may not be rustup's default.
  for target in aarch64-apple-ios aarch64-apple-ios-sim; do
    [[ -d "$(rustc --print sysroot)/lib/rustlib/$target" ]] || {
      echo "Missing Rust target. Run: rustup target add aarch64-apple-ios aarch64-apple-ios-sim" >&2; exit 1; }
  done
fi

echo "== Core for this Mac"
build
host="$CARGO_TARGET_DIR/$profile"

echo "== Swift bindings"
work="$(mktemp -d)"
trap 'rm -r "$work"' EXIT
if [[ -n "${UNIFFI_BINDGEN:-}" ]]; then
  bindgen=("$UNIFFI_BINDGEN")
else
  bindgen=(cargo gc run --locked -p anamnesis-ffi ${flags[@]+"${flags[@]}"} --features bindgen --bin uniffi-bindgen --)
fi
cp "$host/libanamnesis_ffi.dylib" "$work/"
"${bindgen[@]}" generate --library "$work/libanamnesis_ffi.dylib" --language swift --no-format --out-dir "$work/swift"

headers="$work/Headers"
for module in anamnesis_coreFFI anamnesis_ffiFFI; do
  mkdir -p "$headers/$module"
  cp "$work/swift/$module.h" "$headers/$module/"
  cp "$work/swift/$module.modulemap" "$headers/$module/module.modulemap"
done

framework="$work/AnamnesisFFI.xcframework"
mkdir -p "$framework"
libraries=""
slice() { # identifier, library, platform, variant
  mkdir -p "$framework/$1"
  cp "$2" "$framework/$1/libanamnesis_ffi.a"
  cp -R "$headers" "$framework/$1/Headers"
  local variant=""
  [[ -n "$4" ]] && variant="<key>SupportedPlatformVariant</key><string>$4</string>"
  libraries+="<dict><key>LibraryIdentifier</key><string>$1</string><key>LibraryPath</key><string>libanamnesis_ffi.a</string><key>BinaryPath</key><string>libanamnesis_ffi.a</string><key>HeadersPath</key><string>Headers</string><key>SupportedArchitectures</key><array><string>arm64</string></array><key>SupportedPlatform</key><string>$3</string>$variant</dict>"
}
[[ "$(uname -m)" == arm64 ]] || { echo "This script expects an Apple silicon Mac." >&2; exit 1; }
slice macos-arm64 "$host/libanamnesis_ffi.a" macos ""

if [[ $mode == --ios ]]; then
  echo "== Core for iPhone and simulator"
  build --target aarch64-apple-ios
  build --target aarch64-apple-ios-sim
  slice ios-arm64 "$CARGO_TARGET_DIR/aarch64-apple-ios/$profile/libanamnesis_ffi.a" ios ""
  slice ios-arm64-simulator "$CARGO_TARGET_DIR/aarch64-apple-ios-sim/$profile/libanamnesis_ffi.a" ios simulator
fi

cat > "$framework/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>AvailableLibraries</key><array>$libraries</array><key>CFBundlePackageType</key><string>XFWK</string><key>XCFrameworkFormatVersion</key><string>1.0</string></dict></plist>
PLIST
plutil -lint -s "$framework/Info.plist"

# Everything worked: replace the old output.
kit="$here/AnamnesisKit"
mkdir -p "$kit/Generated" "$kit/Sources/AnamnesisCore/Generated"
[[ -d "$kit/Generated/AnamnesisFFI.xcframework" ]] && rm -r "$kit/Generated/AnamnesisFFI.xcframework"
mv "$framework" "$kit/Generated/"
cp "$work/swift/"*.swift "$kit/Sources/AnamnesisCore/Generated/"
echo "Done: $kit/Generated/AnamnesisFFI.xcframework"
