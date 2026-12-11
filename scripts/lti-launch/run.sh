#!/usr/bin/env bash
# Gate 1 for wave 22 lti-launch: run.sh CASESET [SEED]
# Starts slot SLOT's Rails and Rust servers (or Rails only if RAILS_ONLY=1),
# seeds the DB, and compares HTTP + DB diffs for CASESET.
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
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w22-lti-launch/x86_64-unknown-linux-musl/gate/canvas-server}
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh >/dev/null
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
# SEED_EXTRA: a file appended to seed.rb (sees its locals)
seed="cat '$d/${2:-seed.rb}' ${SEED_EXTRA:+"'$d/$SEED_EXTRA'"} | docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner -"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
