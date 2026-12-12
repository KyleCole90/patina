#!/usr/bin/env bash
set -euo pipefail
export SLOT=${SLOT:-13} SLOTS=${SLOT:-13}
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w23-files/x86_64-unknown-linux-musl/gate/canvas-server}
export CASES=../w23-files/media.py REQUIRE_RUST=1
exec "$(dirname "$0")/../w22-files/run.sh"
