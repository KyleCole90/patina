#!/usr/bin/env bash
# Gate 1 for w17 rows-locale: run.sh CASESET (rows|locale|user_writes|localized)
# shared-errors' harness (Rails twice, Rust once, full DB diff on write
# cases) with this directory's seed and cases.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
export SLOT=${SLOT:-4}
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN to a repo-relative binary}
if [[ $1 == localized ]]; then export REQUIRE_RUST=1; fi
export GATE_SEED_ARG="$1"
export GATE_CASES="$d/cases.py"
exec "$d/../shared-errors/run.sh" "$1" "../rows-locale/seed.rb"
