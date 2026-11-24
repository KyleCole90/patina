#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-4}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

setup_json=/tmp/lti-diff-setup-$SLOT.json
docker compose exec -T redis redis-cli -n $((SLOT + 1)) FLUSHDB >/dev/null

docker compose run --rm -T $slot_env -e RAILS_ENV=test -e DISABLE_SPRING=1 --env-from-file rust/config/test-mode.env \
  web bundle exec rails runner rust/scripts/lti/setup.rb 2>/tmp/lti-setup-$SLOT.err | tail -1 > "$setup_json"

docker compose run --rm -T -v "$setup_json:$setup_json:ro" \
  --entrypoint python3 web rust/scripts/lti/http_diff.py "$rails_url" "$rust_url" "$setup_json"
docker compose run --rm -T -v "$setup_json:$setup_json:ro" \
  --entrypoint python3 web rust/scripts/lti/http_diff_writes.py "$rails_url" "$rust_url" "$setup_json"
