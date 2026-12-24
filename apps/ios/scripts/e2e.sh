#!/bin/bash
# The real app against a real server on this Mac, with invented data: signing in, syncing, reminders, signing out everywhere else.
# Build the host first: CARGO_TARGET_DIR=target-ios cargo gc build --manifest-path apps/ios/e2e/Cargo.toml (from the repository).
# HOST names another copy of it. Makes a simulator named anamnesis-test-real and deletes it at the end.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"; cd "$here"
host="${HOST:-$here/../../target-ios/debug/anamnesis-ios-e2e}"
[[ -x "$host" ]] || { echo "Build the host first, see the top of this script." >&2; exit 1; }
work="$(mktemp -d)"; data="${DERIVED_DATA:-$work/data}"; simulator=""; server=""
cleanup() {
  # Its database is a child that outlives it.
  [[ -z "$server" ]] || { pkill -INT -P "$server"; sleep 2; kill "$server"; } 2>/dev/null || true
  [[ -z "$simulator" ]] || { xcrun simctl shutdown "$simulator" 2>/dev/null || true; xcrun simctl delete "$simulator"; }
  rm -r "$work"
}
trap cleanup EXIT
xcodebuild build-for-testing -quiet -project Anamnesis.xcodeproj -scheme Anamnesis -destination "generic/platform=iOS Simulator" -derivedDataPath "$data" ARCHS=arm64
"$host" > "$work/host.log" 2>&1 & server=$!
for _ in $(seq 120); do grep -q '^ready' "$work/host.log" && break; kill -0 "$server" || { cat "$work/host.log"; exit 1; }; sleep 1; done
read -r runtime type < <(xcrun simctl list runtimes -j | python3 -c '
import json, re, sys
r = [x for x in json.load(sys.stdin)["runtimes"] if x["isAvailable"] and x["platform"] == "iOS"][-1]
t = max((x for x in r["supportedDeviceTypes"] if re.fullmatch(r"iPhone \d+", x["name"])), key=lambda x: int(x["name"].split()[1]))
print(r["identifier"], t["identifier"])')
simulator="$(xcrun simctl create anamnesis-test-real "$type" "$runtime")"
xcrun simctl bootstatus "$simulator" -b >/dev/null
mkdir -p screens/real
status=0
TEST_RUNNER_E2E_HOST="$(sed -n 's/^ready //p' "$work/host.log")" TEST_RUNNER_SCREENS="$here/screens/real" \
  xcodebuild test-without-building -quiet -project Anamnesis.xcodeproj -scheme Anamnesis -destination "id=$simulator" -derivedDataPath "$data" || status=$?
cat "$work/host.log"
exit $status
