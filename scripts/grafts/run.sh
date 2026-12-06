#!/usr/bin/env bash
# Gate 1 for w18 grafts: run.sh [CASESET]. pilot-format's server setup,
# seed (plus seed_extra.rb) and diff driver, with this directory's cases.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
pf="$d/../pilot-format"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-13}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w18-grafts/x86_64-unknown-linux-musl/gate/canvas-server}
if [[ "${NO_START:-0}" != "1" ]]; then
  rust/scripts/rails-test-server.sh >/dev/null
  rust/scripts/rust-test-server.sh >/dev/null
fi
seed="$(mktemp /tmp/grafts-seed.XXXXXX)"
awk -v extra="$d/seed_extra.rb" '/^puts\(\{ \*\*EXTRA,/ { while ((getline l < extra) > 0) print l } { print }' "$pf/seed.rb" > "$seed"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seedcmd="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$seed'"
python3 -B - "${1:-all}" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" \
  "$seedcmd" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME" <<PY
import sys, runpy
sys.path.insert(0, "$d")
import cases
sys.modules["cases"] = cases
sys.argv = ["diff.py"] + sys.argv[1:]
runpy.run_path("$pf/diff.py", run_name="__main__")
PY
