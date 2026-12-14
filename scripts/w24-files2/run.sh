#!/usr/bin/env bash
# Gate 1 for wave 24 files round 2 on slot 13: CASES picks the case file.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
export SLOT=${SLOT:-13} SLOTS=${SLOT:-13}
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w24-files2/x86_64-unknown-linux-musl/gate/canvas-server}
export FILES_DIR=${FILES_DIR:-/usr/src/app/tmp/files/test$((SLOT + 1))}
export CASES=../w24-files2/${CASES:-show.py} SEED=../w24-files2/${SEED:-seed.rb} REQUIRE_RUST=${REQUIRE_RUST:-1}
exec "$d/../w22-files/run.sh"
