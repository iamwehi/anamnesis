#!/bin/bash
# Says which jobs of CI a change concerns, as `job=true` or `job=false`.
#
#   changes.sh BASE HEAD    what changed between two commits
#   changes.sh -            the names of the changed files come from standard input
#
# When in doubt, everything runs: without a known BASE, and after a change of CI itself. For crates, the rules name
# those that a job does not need, so that a new crate concerns every job until someone says otherwise.
set -euo pipefail

all=false
if [[ "$1" == - ]]; then
  files="$(cat)"
elif git cat-file -e "$1^{commit}" 2>/dev/null && git merge-base --is-ancestor "$1" "$2"; then
  # Without renames, so that the old place of a file counts too.
  files="$(git -c core.quotePath=off diff --name-only --no-renames "$1" "$2")"
else
  all=true files=""
fi
if grep -qE '^\.github/' <<< "$files"; then all=true; fi

# job, pattern of its own files, crates it does not need
job() {
  local rust='^(Cargo\.(toml|lock)$|\.cargo/config|rust-toolchain)' crates run=false
  crates="$(grep -E '^crates/' <<< "$files" | grep -vE "^crates/($3)/" || true)"
  if $all || [[ -n "$crates" ]] || grep -qE "$rust|$2" <<< "$files"; then run=true; fi
  echo "$1=$run"
}
none='-'
job lint      '^(examples/pain-diary/|tests-data/|(rustfmt|clippy)\.toml$)' "$none"
job test      '^(examples/pain-diary/|tests-data/|FORMAT\.md$)' "$none"
job simulator "^$none" 'cli|desktop|mcp|mobile|sdk'
job ios       '^apps/ios/' 'cli|desktop|mcp|sdk|server|sim'
job android   '^(apps/android/|tests-data/)' 'cli|desktop|mcp|sdk|server|sim'
job formats   '^(tools/gocheck/|tests-data/)' 'chat|cli|desktop|mcp|mobile|sdk|server|sim|tools'
# The one in Kotlin is built with the Gradle of the Android app.
job sdk       '^(examples/(run\.sh$|kotlin/|swift/)|apps/android/(gradlew$|gradle/))' 'desktop'
job fuzz      '^fuzz/' 'cli|desktop|mobile|sdk'

# Only what is depended on matters here, not the code.
if $all || grep -qE '(^|/)Cargo\.(toml|lock)$|^\.cargo/' <<< "$(grep -vE '^(legacy|fuzz)/' <<< "$files")"; then echo audit=true; else echo audit=false; fi
