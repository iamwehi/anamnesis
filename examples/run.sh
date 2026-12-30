#!/bin/bash
# Builds the example of a language and runs it against a real server on this computer: `run.sh rust|swift|kotlin`.
# The user's side is `hl`, which connects the example with its link and then sees what it wrote.
set -euo pipefail
language="${1:-}"
here="$(cd "$(dirname "$0")" && pwd)"; cd "$here/.."
case "$(uname)" in Darwin) library=libhl_sdk.dylib ;; *) library=libhl_sdk.so ;; esac
target="${CARGO_TARGET_DIR:-$PWD/target}/debug"
work="$(mktemp -d)"; server=""; example=""
cleanup() {
  [[ -z "$example" ]] || kill "$example" 2>/dev/null || true
  [[ -z "$server" ]] || kill "$server" 2>/dev/null || true
  rm -r "$work"
}
trap cleanup EXIT

cargo gc build --locked -p hl-sim -p hl-cli --bins
bindings() { # language, folder
  cargo gc build --locked -p hl-sdk
  # Without UniFFI's own call to a formatter, which may not be installed.
  cargo gc run --locked -p hl-sdk --features bindgen --bin sdk-bindgen -- generate --library "$target/$library" --language "$1" --no-format --out-dir "$2"
}
case "$language" in
  rust)
    cargo gc build --locked -p hl-sdk --example first_entry
    command=("$target/examples/first_entry") ;;
  swift)
    bindings swift "$work/swift"
    mv "$work/swift/hl_sdkFFI.modulemap" "$work/swift/module.modulemap"
    # `-L` would prefer the dynamic library, so the static one is named.
    extra=(); [[ "$(uname)" != Darwin ]] || extra=(-Xlinker -w -framework Security -framework SystemConfiguration -framework CoreFoundation -lc++)
    swiftc -swift-version 6 -I "$work/swift" "$here/swift/main.swift" "$work/swift/hl_sdk.swift" "$target/libhl_sdk.a" ${extra[@]+"${extra[@]}"} -o "$work/first-entry"
    command=("$work/first-entry") ;;
  kotlin)
    generated="$here/kotlin/build/sdk"
    [[ ! -d "$generated" ]] || rm -r "$generated"
    bindings kotlin "$generated"
    cp "$target/$library" "$generated/"
    apps/android/gradlew --console=plain -q -p "$here/kotlin" installDist
    command=("$here/kotlin/build/install/first-entry/bin/first-entry") ;;
  *) sed -n '2,3p' "$0"; exit 2 ;;
esac

wait_for() { # pattern, file
  for _ in $(seq 100); do ! grep -q "$1" "$2" || return 0; sleep 0.2; done
  echo "nothing like $1 in:" >&2; cat "$2" >&2; return 1
}
"$target/hl-testserver" > "$work/server.log" 2>&1 & server=$!
wait_for '^ready' "$work/server.log"
address="$(sed -n 's/^ready //p' "$work/server.log")"
hl() { "$target/hl" --data-dir "$work/user" --key-file "$work/user.key" "$@"; }
hl init Ann
hl sync --server "$address"
"${command[@]}" "$work/app" "$address" Europe/Berlin > "$work/out" 2>&1 & example=$!
wait_for '^anamnesis://connect/' "$work/out"
hl app connect "$(grep '^anamnesis://connect/' "$work/out")" --write --until tomorrow --yes
wait "$example" || { cat "$work/out" >&2; exit 1; }
example=""
sed 1d "$work/out"
grep -q 'sent 1, waiting 0, problems \[\]' "$work/out"
hl sync
hl timeline | grep Headache
echo "✓ $language"
