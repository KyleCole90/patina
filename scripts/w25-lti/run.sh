#!/usr/bin/env bash
# Gate 1 for w25 lti (slot 14): run.sh CASESET [SEED]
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
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w25-lti/x86_64-unknown-linux-musl/gate/canvas-server}
# this slot alone configures the live events subscription service: fake_les.py
# in its own container on the compose network (the host doesn't take
# connections from containers)
les="canvas-les-$SLOT"
ds_yml=/scratch/wave25/lti/dynamic_settings.yml
{ cat config/dynamic_settings.yml
  printf 'test:\n  config:\n    canvas:\n      live-events-subscription-service:\n        app-host: "http://%s:8080"\n' "$les"
} >"$ds_yml"
CANVAS_TEST_SERVER_ARGS+=" -v $ds_yml:/usr/src/app/config/dynamic_settings.yml:ro"
CANVAS_RUST_SERVER_ARGS+=" -v $ds_yml:/usr/src/app/config/dynamic_settings.yml:ro"
if [[ $1 == ds ]]; then
  docker rm -f "$les" >/dev/null 2>&1 || true
  docker run -d --rm --name "$les" --network canvas-lms_default -v "$d/fake_les.py:/fake_les.py:ro" \
    python:3-alpine python -B /fake_les.py 0.0.0.0 8080 >/dev/null
  trap 'docker rm -f "$les" >/dev/null 2>&1' EXIT
fi
extra="-e CASESET=$1"
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh >/dev/null
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="docker exec -i $extra -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/${2:-seed.rb}'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
