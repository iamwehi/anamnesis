#!/bin/bash
# Runs the screen tour on one iPhone and one iPad size and saves the pictures in screens/.
# It makes its own simulators, named anamnesis-test*, and deletes them at the end.
# `screens.sh phone` or `screens.sh pad` runs only one of them.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"; cd "$here"
data="${DERIVED_DATA:-$(mktemp -d)}"
runtime="$(xcrun simctl list runtimes -j | python3 -c 'import json,sys; r=[x["identifier"] for x in json.load(sys.stdin)["runtimes"] if x["isAvailable"] and x["platform"]=="iOS"]; print(r[-1] if r else "")')"
[[ -n "$runtime" ]] || { echo "No iOS simulator runtime. Install one in Xcode, Settings, Components." >&2; exit 1; }
type() { xcrun simctl list runtimes -j | python3 -c 'import json,sys,re; r=[x for x in json.load(sys.stdin)["runtimes"] if x["identifier"]==sys.argv[2]][0]; t=[x for x in r["supportedDeviceTypes"] if re.fullmatch(sys.argv[1], x["name"])]; print(max(t, key=lambda x: [int(n) for n in re.findall(r"\d+", x["name"])])["identifier"])' "$1" "$runtime"; }
made=()
cleanup() { for id in ${made[@]+"${made[@]}"}; do xcrun simctl shutdown "$id" 2>/dev/null || true; xcrun simctl delete "$id"; done; [[ -n "${DERIVED_DATA:-}" ]] || rm -r "$data"; }
trap cleanup EXIT
xcodebuild build-for-testing -quiet -project Anamnesis.xcodeproj -scheme "Anamnesis Demo" -destination "generic/platform=iOS Simulator" -derivedDataPath "$data" ARCHS=arm64
failed=0
mkdir -p screens/widgets
tour() { # simulator, folder, appearance, text size, more xcodebuild flags
  local folder="$here/screens/$2"; mkdir -p "$folder"
  xcrun simctl ui "$1" appearance "$3"; xcrun simctl ui "$1" content_size "$4"
  shift 1; local flags=("${@:4}")
  echo "== $1"
  TEST_RUNNER_SCREENS="$folder" TEST_RUNNER_WIDGET_PICTURES="$here/screens/widgets" xcodebuild test-without-building -quiet -project Anamnesis.xcodeproj -scheme "Anamnesis Demo" -destination "id=$current" -derivedDataPath "$data" ${flags[@]+"${flags[@]}"} || failed=1
}
for kind in ${1:-phone pad}; do
  if [[ $kind == phone ]]; then name=anamnesis-test; model='iPhone \d+'; else name=anamnesis-test-pad; model='iPad Air 11-inch.*'; fi
  current="$(xcrun simctl create "$name" "$(type "$model")" "$runtime")"; made+=("$current")
  xcrun simctl bootstatus "$current" -b >/dev/null
  tour "$current" "$kind-light" light large
  tour "$current" "$kind-dark" dark large -only-testing:AnamnesisUITests/ScreenTour/testMainScreens -only-testing:AnamnesisUITests/ScreenTour/testSettings -only-testing:AnamnesisUITests/ScreenTour/testChat -only-testing:AnamnesisUITests/ScreenTour/testFirstScan -only-testing:AnamnesisUITests/ScreenTour/testWaysBackIn -only-testing:AnamnesisUITests/ScreenTour/testSymptoms -only-testing:AnamnesisUITests/ScreenTour/testAdd
  tour "$current" "$kind-largest" light accessibility-extra-extra-extra-large -skip-testing:AnamnesisUITests/ScreenTour/testWidgets
done
exit $failed
