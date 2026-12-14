#!/usr/bin/env bash
# Gate 1 for wave 25 files on slot 7: CASES picks the case file, SEED the seed.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
export SLOT=${SLOT:-7} SLOTS=${SLOT:-7}
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w25-files/x86_64-unknown-linux-musl/gate/canvas-server}
export FILES_DIR=${FILES_DIR:-/usr/src/app/tmp/files/test$((SLOT + 1))}
export CASES=../w25-files/${CASES:-nocontext.py} SEED=../w25-files/${SEED:-seed.rb} REQUIRE_RUST=${REQUIRE_RUST:-1}
exec "$d/../w22-files/run.sh"
