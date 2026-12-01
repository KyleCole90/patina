#!/usr/bin/env bash
# Gate 2 (w16 media-services, slot 4): check-suite ids of each spec file, external then rust.
# Usage: gate2.sh spec/a_spec.rb ...   (a file not in the check suite runs whole)
set -uo pipefail
cd "$(dirname "$0")/../../.."
args=()
for f in "$@"; do
  ids=$(grep -F "$f[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  if [[ -n $ids ]]; then args+=("$f[$ids]"); else args+=("$f"); fi
done
SLOT=4 OUT=${OUT:-tmp/media-services/g2} CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w16-media-services/canvas-server} \
  rust/scripts/both-modes.sh --only "${MODES:-external rust}" "${args[@]}" </dev/null
