#!/usr/bin/env bash
# Page parity: seed a world on a slot's database, then fetch every case in
# parity.py from that slot's Rails and Rust test servers and diff them.
# Starts both servers if needed (rails-test-server.sh, rust-test-server.sh).
# Usage: rust/scripts/page-parity/run.sh [--seed]   SLOT=3 (default)
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-3}
rails=canvas-test-server-$slot
rust=canvas-rust-test-server-$slot
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
CANVAS_TEST_SERVER_NAME=$rails \
  CANVAS_TEST_SERVER_ARGS="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true $mounts" \
  rust/scripts/rails-test-server.sh >/dev/null
CANVAS_RUST_SERVER_NAME=$rust CANVAS_RUST_UPSTREAM=http://$rails:3000 \
  CANVAS_RUST_SERVER_ARGS="-e CANVAS_DATABASE_TEST=canvas_test_$slot -e USE_OPTIMIZED_JS=true" \
  rust/scripts/rust-test-server.sh >/dev/null
setup=$(mktemp)
docker exec -e DISABLE_SPRING=1 "$rails" bin/rails runner rust/scripts/page-parity/setup.rb 2>/dev/null | tail -1 >"$setup"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 -I rust/scripts/page-parity/parity.py "http://$(ip "$rails"):3000" "http://$(ip "$rust"):3000" "$setup" "$@"
