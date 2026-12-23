#!/bin/bash
# Runs the package tests on this Mac with either Xcode or only the Command Line Tools.
#
# The Command Line Tools for Swift 6.4 ship the macOS 27 SDK without the SwiftUI macro plugin, so
# `@State` does not compile against it. The macOS 26 SDK beside it works.
# The environment is kept small because SwiftPM prints all of it when a tool fails.
set -euo pipefail
cd "$(dirname "$0")/../AnamnesisKit"
command="${1:-test}"; [[ $# -gt 0 ]] && shift
settings=(HOME="$HOME" PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="${TMPDIR:-/tmp}" LANG=en_US.UTF-8 NO_COLOR=1)
options=()
[[ -n "${DEVELOPER_DIR:-}" ]] && settings+=(DEVELOPER_DIR="$DEVELOPER_DIR")
tools="${DEVELOPER_DIR:-$(xcode-select -p)}"
if [[ "$tools" == */CommandLineTools ]]; then
  sdk="$(ls -d "$tools"/SDKs/MacOSX26.*.sdk 2>/dev/null | tail -1)"
  [[ -n "$sdk" ]] && settings+=(SDKROOT="$sdk")
  options+=(-Xswiftc -plugin-path -Xswiftc "$tools/usr/lib/swift/host/plugins/testing")
fi
exec env -i "${settings[@]}" swift "$command" -j 2 ${options[@]+"${options[@]}"} "$@"
