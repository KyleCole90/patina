#!/usr/bin/env bash
# Gate 2: check-suite ids of each spec file, in the modes given.
# Usage: OUT=dir gate2.sh "external rust" spec/a_spec.rb ...
# (slot 4, binary rust/target/w17-rows-locale/canvas-server)
set -uo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.."
modes=$1; shift
args=()
for f in "$@"; do
  ids=$(grep -F "$f[" rust/oracle/check-suite.txt | sed -E 's/^.*\[(.*)\]$/\1/' | paste -sd, -)
  if [[ -n $ids ]]; then args+=("$f[$ids]"); else args+=("$f"); fi
done
SLOT=4 CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w17-rows-locale/canvas-server} \
  rust/scripts/both-modes.sh --only "$modes" "${args[@]}" </dev/null
