#!/usr/bin/env bash
# Gate 1 for w23 groups: run.sh CASESET
# Starts slot SLOT's Rails and Rust servers (Rails only if RAILS_ONLY=1),
# seeds groups-a's seed_conf.rb + w20-groups's seed_extra.rb + w21 + w22 + w23 seed_extra.rb,
# and diffs HTTP + DB rows.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-14}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w23-groups/x86_64-unknown-linux-musl/gate/canvas-server}
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh >/dev/null
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="{ sed -e 's/^puts({ conf:/\$seed = ({ conf:/' -e 's/^}.to_json)\$/})/' '$d/../groups-a/seed_conf.rb'; sed -e 's/^puts(\$seed\.merge(/\$seed = \$seed.merge(/' -e 's/)\.to_json)\$/)/' '$d/../w20-groups/seed_extra.rb'; sed -e 's/^puts(\$seed\.merge(/\$seed = \$seed.merge(/' -e 's/)\.to_json)\$/)/' '$d/../w21-groups/seed_extra.rb'; sed -e 's/^puts(\$seed\.merge(/\$seed = \$seed.merge(/' -e 's/)\.to_json)\$/)/' '$d/../w22-groups/seed_extra.rb'; cat '$d/seed_extra.rb'; } | docker exec -i -e DISABLE_SPRING=1 -e W22_SET=$1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - 2>>'${SEED_LOG:-/dev/null}'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
PYTHONPATH="$d" python3 -B -c 'import cases, runpy, sys; runpy.run_path(sys.argv.pop(1))' "$d/../w22-groups/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
