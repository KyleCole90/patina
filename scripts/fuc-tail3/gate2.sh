#!/usr/bin/env bash
# Gate 2 for fuc-tail3: check-suite examples of each spec file, external then
# rust, on slot SLOT. gate2.sh OUT_DIR spec/a_spec.rb ...
set -uo pipefail
out=$1; shift
cd /home/kyle/dev/canvas-lms
mkdir -p "$out"
for f in "$@"; do
  ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -z $ids ]] && { echo "no check-suite ids for $f"; continue; }
  OUT=$out SLOT=${SLOT:-8} rust/scripts/both-modes.sh --only "external rust" "$f[$ids]"
done
python3 -B /scratch/wt/w16-fuc-tail3/rust/scripts/fuc-tail3/compare_gate2.py "$out"
