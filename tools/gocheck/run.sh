#!/bin/bash
# Go opens what Rust sealed, and Rust opens what Go sealed. Both make new keys each time.
set -euo pipefail
cd "$(dirname "$0")"
work="$(mktemp -d)"; trap 'rm -r "$work"' EXIT
rust() { cargo gc run --quiet --locked -p hl-core --example gocheck -- "$1"; }
go vet ./... && go test ./...
rust seal > "$work/rust.json" && go run . open < "$work/rust.json"
go run . seal > "$work/go.json" && rust open < "$work/go.json"
