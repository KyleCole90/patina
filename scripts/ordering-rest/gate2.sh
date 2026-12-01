#!/usr/bin/env bash
# Gate 2: check-suite ids of each spec file, external then rust, slot SLOT.
# Run from the shared checkout (it uses the checkout you run it in): SLOT=2 CANVAS_RUST_BIN=rust/target/<dir>/canvas-server gate2.sh spec/a_spec.rb ...
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
for f in "$@"; do
  ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -n $ids ]] || { echo "no check-suite ids for $f"; continue; }
  rust/scripts/both-modes.sh --only "${MODES:-external rust}" "$f[$ids]" </dev/null
done
