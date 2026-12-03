#!/usr/bin/env bash
# Gate 2 for grading-a: check-suite examples of each spec file, external then
# rust, on slot SLOT (default 13). gate2.sh OUT_DIR spec/a_spec.rb ...
# CANVAS_RUST_BIN defaults to rust/target/w16-grading-a/canvas-server.
set -uo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
out=$1; shift
cd /home/kyle/dev/canvas-lms
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w16-grading-a/canvas-server}
mkdir -p "$out"
for f in "$@"; do
  ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -z $ids ]] && { echo "no check-suite ids for $f"; continue; }
  OUT=$out SLOT=${SLOT:-13} rust/scripts/both-modes.sh --only "external rust" "$f[$ids]" </dev/null
done
python3 -B "$d/../courses-a/compare_gate2.py" "$out"
