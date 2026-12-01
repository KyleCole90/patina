#!/usr/bin/env bash
# Gate 2: check-suite ids of each spec file, in the modes given (external, rust).
# Usage: OUT=dir w16_gate2.sh "external rust" spec/a_spec.rb ...  (slot 5; BIN overrides the binary)
set -uo pipefail
cd "$(dirname "$0")/../../.."
modes=$1; shift
args=()
for f in "$@"; do
  ids=$(grep -F "$f[" rust/oracle/check-suite.txt | sed -E 's/^.*\[(.*)\]$/\1/' | paste -sd, -)
  if [[ -n $ids ]]; then args+=("$f[$ids]"); else args+=("$f"); fi
done
SLOT=5 CANVAS_RUST_BIN=${BIN:-rust/target/w16-i18n-tail/canvas-server} rust/scripts/both-modes.sh --only "$modes" "${args[@]}" </dev/null
