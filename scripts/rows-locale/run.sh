#!/usr/bin/env bash
# Gate 1 for w17 rows-locale: run.sh CASESET (rows|locale)
# shared-errors' harness (Rails twice, Rust once, full DB diff on write
# cases) with this directory's seed and cases.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
export SLOT=${SLOT:-4}
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN to a repo-relative binary}
export GATE_CASES="$d/cases.py"
exec "$d/../shared-errors/run.sh" "$1" "../rows-locale/seed.rb"
