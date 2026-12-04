#!/usr/bin/env bash
# Gate 1 for shard-lookups: run.sh CASESET. courses-a's servers and driver,
# on courses-a's seed plus SIS/LTI ids (extra_seed.rb).
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-4}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/shard-lookups/canvas-server}
[[ "${NO_RESTART:-0}" == 1 ]] || rust/scripts/rails-test-server.sh >/dev/null
[[ "${NO_RESTART:-0}" == 1 ]] || rust/scripts/rust-test-server.sh >/dev/null
seedf=/tmp/shard-lookups-seed.rb
sed 's/^puts({$/$seed = ({/' "$d/../courses-a/seed_tail3.rb" > "$seedf"
cat "$d/extra_seed.rb" >> "$seedf"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < $seedf"
python3 -B "$d/diff.py" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
