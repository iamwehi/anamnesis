#!/bin/bash
# The real app against a real server on this Mac, with invented data and a passkey made in software.
# Makes a simulator named anamnesis-test-real and deletes it at the end. SIMULATOR=ID uses that one and keeps it.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"; cd "$here"
(cd ../.. && cargo gc build --locked -p hl-sim -p pain-diary --bin hl-testserver --bin pain-diary)
work="$(mktemp -d)"; data="${DERIVED_DATA:-$work/data}"; made=""; server=""
cleanup() {
  [[ -z "$server" ]] || kill "$server" 2>/dev/null || true
  [[ -z "$made" ]] || { xcrun simctl shutdown "$made" 2>/dev/null || true; xcrun simctl delete "$made"; }
  [[ -z "${KEEP_LOG:-}" ]] || cp "$work/server.log" "$KEEP_LOG"
  rm -r "$work"
}
trap cleanup EXIT
xcodebuild build-for-testing -quiet -project Anamnesis.xcodeproj -scheme Anamnesis -destination "generic/platform=iOS Simulator" -derivedDataPath "$data" ARCHS=arm64
../../target/debug/hl-testserver > "$work/server.log" 2>&1 & server=$!
for _ in $(seq 50); do grep -q '^ready' "$work/server.log" && break; sleep 0.2; done
if [[ -z "${SIMULATOR:-}" ]]; then
  read -r runtime type < <(xcrun simctl list runtimes -j | python3 -c '
import json, re, sys
r = [x for x in json.load(sys.stdin)["runtimes"] if x["isAvailable"] and x["platform"] == "iOS"][-1]
t = max((x for x in r["supportedDeviceTypes"] if re.fullmatch(r"iPhone \d+", x["name"])), key=lambda x: int(x["name"].split()[1]))
print(r["identifier"], t["identifier"])')
  made="$(xcrun simctl create anamnesis-test-real "$type" "$runtime")"; SIMULATOR="$made"
  xcrun simctl bootstatus "$SIMULATOR" -b >/dev/null
fi
# At the largest text size most of a page is below the screen, and this test does not look for it there.
xcrun simctl bootstatus "$SIMULATOR" -b >/dev/null
xcrun simctl ui "$SIMULATOR" content_size large
address="$(sed -n 's/^ready //p' "$work/server.log")"
# The sample of an app by somebody else, which the user connects in one of the tests.
diary() { ../../target/debug/pain-diary --data-dir "$work/diary" --server "$address" "$@"; }
TEST_RUNNER_E2E_SERVER="$address" TEST_RUNNER_E2E_APP_LINK="$(diary connect --link)" \
  xcodebuild test-without-building -project Anamnesis.xcodeproj -scheme Anamnesis -destination "id=$SIMULATOR" -derivedDataPath "$data" "-only-testing:AnamnesisUITests/ServerTest${ONLY:+/$ONLY}"
if [[ -z "${ONLY:-}" || "$ONLY" == *AnotherApp* ]]; then
  diary log 6 back
  diary show | grep back
fi
