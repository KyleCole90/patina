#!/usr/bin/env bash
# Gate 2 for student-view: check-suite examples of each spec file, external then
# rust, on slot SLOT. gate2.sh OUT_DIR spec/a_spec.rb ...
set -uo pipefail
out=$1; shift
cd /home/kyle/dev/canvas-lms
mkdir -p "$out"
for f in "$@"; do
  ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -z $ids ]] && { echo "no check-suite ids for $f"; continue; }
  OUT=$out SLOT=${SLOT:-2} rust/scripts/both-modes.sh --only "external rust" "$f[$ids]"
done
python3 -B $(dirname "$0")/compare_gate2.py "$out"
