#!/usr/bin/env bash
# Gate 1 for respondus: run.sh [rails-only] (slot SLOT, default 3).
# CANVAS_RUST_BIN picks the Rust binary.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-3}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w19-respondus/x86_64-unknown-linux-musl/gate/canvas-server}
rust/scripts/rails-test-server.sh >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$1" | tr ' ' '\n' | grep -v '^198\.18\.' | head -1; }
seed="docker exec -i -e RESPONDUS_LDAP_HOST=${RESPONDUS_LDAP_HOST:-} -e DISABLE_SPRING=1 -e RESPONDUS_ACCOUNT_TESTS=${RESPONDUS_ACCOUNT_TESTS:-0} -e RESPONDUS_ENABLED=${RESPONDUS_ENABLED:-true} $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/seed.rb'"
if [[ "${1:-}" == rails-only ]]; then
  rust_url=-
else
  rust/scripts/rust-test-server.sh >/dev/null
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/flows.py" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "$rust_url" "$seed" "canvas_test_$SLOT"
