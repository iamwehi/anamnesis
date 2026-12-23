#!/bin/bash
# Collects every text the user can see into App/Localizable.xcstrings. Run it after changing texts.
#
# The catalog is in the app because the package's `Text("…")` looks in the main bundle. Xcode does not
# collect a package's texts into an app's catalog, so this asks the compiler for them instead.
# It compiles for the iPhone simulator, or for Mac Catalyst without Xcode; both include the iOS-only code. Translations and comments are kept.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"; kit="$here/AnamnesisKit"
tools="${DEVELOPER_DIR:-$(xcode-select -p)}"
if [[ "$tools" == */CommandLineTools ]]; then
  sdk="$(ls -d "$tools"/SDKs/MacOSX26.*.sdk | tail -1)"
  platform=(-target arm64-apple-ios18.0-macabi -Fsystem "$sdk/System/iOSSupport/System/Library/Frameworks" -I "$sdk/System/iOSSupport/usr/lib/swift")
else
  sdk="$(xcrun --sdk iphonesimulator --show-sdk-path)"
  platform=(-target arm64-apple-ios18.0-simulator)
fi
headers="$kit/Generated/AnamnesisFFI.xcframework/macos-arm64/Headers"
work="$(mktemp -d)"; trap 'rm -r "$work"' EXIT
mkdir "$work/strings"
compile() { # module, more flags. The sources of a widget are in folders of their own.
  local module="$1"; shift
  local folders=("$kit/Sources/$module")
  case "$module" in HomeWidgets) folders=("$here/Widgets" "$here/Intents") ;; LockWidget) folders=("$here/LockWidget") ;; esac
  find "${folders[@]}" -name '*.swift' -print0 | xargs -0 swiftc -swift-version 6 "${platform[@]}" -sdk "$sdk" -I "$work" \
    -Xcc -fmodule-map-file="$headers/anamnesis_coreFFI/module.modulemap" -Xcc -fmodule-map-file="$headers/anamnesis_ffiFFI/module.modulemap" \
    -package-name anamnesiskit -parse-as-library -wmo -Onone -suppress-warnings -module-name "$module" \
    -emit-module -emit-module-path "$work/$module.swiftmodule" "$@"
}
compile AnamnesisCore
for module in AnamnesisGlance AnamnesisKit HomeWidgets LockWidget; do
  mkdir "$work/strings/$module"
  (cd "$work" && compile "$module" -emit-object -o "$work/$module.o" -emit-localized-strings -emit-localized-strings-path "$work/strings/$module")
done
python3 - "$work/strings" "$here/App/Localizable.xcstrings" <<'PY'
import json, pathlib, sys
found = {}
for path in pathlib.Path(sys.argv[1]).rglob("*.stringsdata"):
    for table, entries in json.loads(path.read_text())["tables"].items():
        assert table == "Localizable", f"unexpected table {table}"
        for entry in entries:
            found.setdefault(entry["key"], entry.get("comment") or None)
target = pathlib.Path(sys.argv[2])
old = json.loads(target.read_text())["strings"] if target.exists() else {}
assert found, "no texts found"
strings = {}
for key in sorted(found):
    # "manual" stops Xcode from marking texts that it cannot see in the app target as unused.
    strings[key] = {**({"comment": found[key]} if found[key] else {}), **old.get(key, {}), "extractionState": "manual"}
target.write_text(json.dumps({"sourceLanguage": "en", "strings": strings, "version": "1.0"}, ensure_ascii=False, indent=2) + "\n")
print(f"{len(strings)} texts, {len(set(strings) - set(old))} new, {len(set(old) - set(strings))} removed")
for key in sorted(k for k in set(old) - set(strings) if old[k].get("localizations")): print("removed with its translations:", key)
PY
