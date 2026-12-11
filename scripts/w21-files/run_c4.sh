#!/usr/bin/env bash
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
cd "$root"
SLOT=${SLOT:-13}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $root/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $root/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w21-files/x86_64-unknown-linux-musl/gate/canvas-server}
rust/scripts/rails-test-server.sh >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/seed_c4.rb'"
if [[ "${1:-}" == rails-only ]]; then
  rust_url=-
else
  rust/scripts/rust-test-server.sh >/dev/null
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
PYTHONPATH="$d:$root/rust/scripts/respondus:$root/rust/scripts" python3 -B -c "
import sys, cases_c4
sys.modules['cases'] = cases_c4
p = '$root/rust/scripts/respondus/flows.py'
sys.argv = [p, 'http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000', '$rust_url', \"\"\"$seed\"\"\", 'canvas_test_$SLOT']
exec(open(p).read(), {'__file__': p, '__name__': '__main__'})
"
