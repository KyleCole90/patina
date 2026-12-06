#!/usr/bin/env bash
# Gate 2 for params-pages: both-modes (rust, external) on the check-suite
# examples of the spec files that hit the touched actions (see the doc).
# Usage: gate2.sh spec/a_spec.rb ...
set -uo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
cd "$root"
args=()
for f in "$@"; do
  ids=$(git show HEAD:rust/oracle/check-suite.txt | grep -F "$f[" | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -n $ids ]] && args+=("$f[$ids]")
done
SLOT=${SLOT:-9} CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w18-params-pages/x86_64-unknown-linux-musl/gate/canvas-server} \
  OUT=${OUT:-tmp/both-modes-params-pages} rust/scripts/both-modes.sh --only "rust external" "${args[@]}"
