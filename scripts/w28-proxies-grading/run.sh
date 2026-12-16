#!/usr/bin/env bash
set -euo pipefail
d=$(cd "$(dirname "$0")" && pwd)
cd /home/kyle/dev/canvas-lms
SLOT=${SLOT:-4}
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w28-proxies-grading/x86_64-unknown-linux-musl/gate/canvas-server}
source rust/scripts/w24-grading/env.sh
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
seed="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/seed.rb'"
python3 -B "$d/diff.py" grading "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" \
    "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
