#!/usr/bin/env bash
# Gate 2/3, wave 12 groups-collab: check-suite ids of the given spec files, external then rust.
# Usage: SLOT=18 CANVAS_RUST_BIN=... rust/scripts/groups-collab/w12/gate2.sh spec/a_spec.rb ...
set -uo pipefail
cd "$(dirname "$0")/../../../.."
export SLOT=${SLOT:-18}
args=()
for f in "$@"; do
  ids=$(grep -F "$f[" rust/oracle/check-suite.txt | sed 's/.*\[\(.*\)\]/\1/' | paste -sd, -)
  [[ -n $ids ]] && args+=("$f[$ids]")
done
since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
for mode in external rust; do
  rust/scripts/both-modes.sh --only "$mode" "${args[@]}"
done
echo "=== served counts since $since ==="
docker logs --since "$since" "canvas-rust-test-server-$SLOT" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' >"/tmp/w12gc-gate3-$SLOT.log"
grep -oE 'served="[a-z]+" method=[A-Z]+ path="[^"]*"' "/tmp/w12gc-gate3-$SLOT.log" | sed -E 's#/[0-9]+#/:id#g' | sort | uniq -c | sort -rn | head -40
echo "=== fallbacks ==="
grep -oE 'fallback="[^"]*" method=[A-Z]+ path="[^"]*"' "/tmp/w12gc-gate3-$SLOT.log" | sed -E 's#/[0-9]+#/:id#g' | sort | uniq -c | sort -rn | head -30
