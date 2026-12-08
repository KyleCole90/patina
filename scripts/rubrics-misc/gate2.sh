#!/usr/bin/env bash
# Gate 2 (slot 18): each spec file's check-suite examples, external then
# rust, then the examples that fail only under rust.
# gate2.sh OUT_DIR spec/a_spec.rb ...
set -uo pipefail
out=$1; shift
cd /home/kyle/dev/canvas-lms
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w20-rubrics-misc/x86_64-unknown-linux-musl/gate/canvas-server}
mkdir -p "$out"
for f in "$@"; do
  ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -z $ids ]] && { echo "no check-suite ids for $f"; continue; }
  OUT=$out SLOT=18 rust/scripts/both-modes.sh --only "external rust" "$f[$ids]" </dev/null
done
for ext in "$out"/external-*.log; do
  base=${ext#"$out"/external-}
  rust="$out/rust-$base"
  [[ -f $rust ]] || continue
  only=$(comm -13 <(grep -o '^rspec [^ ]*' "$ext" | sort -u) <(grep -o '^rspec [^ ]*' "$rust" | sort -u))
  echo "== $base: external [$(grep -E '^[0-9]+ examples?' "$ext" | tail -1)] rust [$(grep -E '^[0-9]+ examples?' "$rust" | tail -1)]"
  [[ -n $only ]] && echo "$only" | sed 's/^/  rust-only failure: /'
done
