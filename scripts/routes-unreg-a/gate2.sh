#!/usr/bin/env bash
# Gate 2 for routes-unreg-a: check-suite examples of each spec file, external then
# rust, on slot SLOT. gate2.sh OUT_DIR spec/a_spec.rb ...
set -uo pipefail
out=$1; shift
here=$(cd "$(dirname "$0")" && pwd)
cd /home/kyle/dev/canvas-lms
mkdir -p "$out"
for f in "$@"; do
  ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -z $ids ]] && { echo "no check-suite ids for $f"; continue; }
  OUT=$out SLOT=${SLOT:-1} rust/scripts/both-modes.sh --only "external rust" "$f[$ids]"
done
python3 -B "$here/../groups-a/compare_gate2.py" "$out"
