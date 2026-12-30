#!/bin/bash
# Proves that an app has no debug passkey and no demo code: check-release.sh RELEASE.app DEBUG.app DEMO.app
# The other two must contain them, or this check would prove nothing.
set -euo pipefail
has() { # app, text
  # Debug builds keep the code in a library beside the program.
  # It counts to the end: `grep -q` would stop early, and the broken pipe would look like "not found".
  local count
  count="$(find "$1" -type f \( -perm -u+x -o -name '*.dylib' \) -print0 | xargs -0 cat | LC_ALL=C grep -ac "$2" || true)"
  [[ "$count" =~ ^[0-9]+$ ]] || { echo "Could not read $1" >&2; exit 2; }
  (( count > 0 ))
}
passkey="anamnesis-debug-passkey"; demo="anamnesis-demo-content"
has "$2" "$passkey" || { echo "The debug build has no debug passkey: the check does not work." >&2; exit 2; }
has "$3" "$demo" || { echo "The demo build has no demo data: the check does not work." >&2; exit 2; }
for text in "$passkey" "$demo"; do
  if has "$1" "$text"; then echo "The release build contains: $text" >&2; exit 1; fi
done
echo "The release build has no debug passkey and no demo data."
