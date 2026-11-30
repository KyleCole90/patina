#!/usr/bin/env bash
# Gate 2: check-suite ids of the given spec files, external then rust mode, on SLOT.
# Usage: SLOT=7 CANVAS_RUST_BIN=... OUT=dir gate2.sh spec/a_spec.rb ...
set -uo pipefail
cd "$(dirname "$0")/../../../.."
args=()
for f in "$@"; do
  ids=$(grep -F "$f[" rust/oracle/check-suite.txt | sed 's/.*\[\(.*\)\]/\1/' | paste -sd,)
  [[ -n "$ids" ]] && args+=("$f[$ids]")
done
rust/scripts/both-modes.sh --only "external rust" "${args[@]}" </dev/null
