#!/usr/bin/env bash
# Gate 2 for w25-courses-writes: check-suite examples of each spec file (all
# examples with ALL=1), external then rust, on slot SLOT (default 3).
# gate2.sh OUT_DIR spec/a_spec.rb ...
set -uo pipefail
out=$1; shift
d="$(cd "$(dirname "$0")" && pwd)"
cd /home/kyle/dev/canvas-lms
mkdir -p "$out"
for f in "$@"; do
  if [[ ${ALL:-0} == 1 ]]; then
    target=$f
  else
    ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
    [[ -z $ids ]] && { echo "no check-suite ids for $f"; continue; }
    target="$f[$ids]"
  fi
  OUT=$out SLOT=${SLOT:-3} CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w25-courses-writes/x86_64-unknown-linux-musl/gate/canvas-server} rust/scripts/both-modes.sh --only "external rust" "$target" </dev/null
done
python3 -B "$d/compare_gate2.py" "$out"
