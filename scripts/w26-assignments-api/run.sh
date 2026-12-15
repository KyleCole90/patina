#!/usr/bin/env bash
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."
export PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
SLOT=${SLOT:-1}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
: "${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN}"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ip() { docker inspect -f '{{with index .NetworkSettings.Networks "canvas-lms_default"}}{{.IPAddress}}{{end}}' "$1"; }
if [[ "$1" == all || "$1" == reports || "$1" == copies ]]; then
  # The report service is local to this slot. CanvasHttp blocks private LAN
  # addresses, so use a documentation subnet on a network with no uplink.
  network="w26-reports-$SLOT"
  docker network create --internal --subnet 198.51.100.16/28 "$network" >/dev/null
  cleanup_reports() {
    docker network disconnect "$network" "$CANVAS_TEST_SERVER_NAME" || true
    docker network disconnect "$network" "$CANVAS_RUST_SERVER_NAME" || true
    if [[ -n ${fake:-} ]]; then docker logs "$fake" >&2; docker rm -f "$fake" >/dev/null; fi
    if [[ -n ${docs:-} ]]; then docker logs "$docs" >&2; docker rm -f "$docs" >/dev/null; fi
    docker network rm "$network" >/dev/null
  }
  trap cleanup_reports EXIT
  if [[ "$1" == copies ]]; then
    docs=$(docker run --rm -d --network "$network" --network-alias fake-canvadocs-1 -e CANVADOCS_KEY=gate1 \
        -v "$script_dir/../fakes/file_services.py:/fake.py:ro" python:3.12-slim python -u /fake.py canvadocs)
    fake=$(docker run --rm -d --network "$network" --network-alias clone.fake.test \
        -v "$script_dir/../w26-assignments-pages/clone_fake.py:/fake.py:ro" python:3.12-slim python -u /fake.py)
  else
    fake=$(docker run --rm -d --network "$network" --network-alias migrated-reports-1 \
           -v "$script_dir/reports.py:/fake.py:ro" python:3.12-slim python /fake.py)
  fi
  docker network connect "$network" "$CANVAS_TEST_SERVER_NAME"
  docker network connect "$network" "$CANVAS_RUST_SERVER_NAME"
fi
python3 -c 'import sys; sys.path.insert(0,"rust/scripts"); import gate_db; gate_db.restore(sys.argv[1], "", sys.argv[2])' "canvas_test_$SLOT" "$((SLOT + 1))"
if [[ "$1" == notify || "$1" == copies ]]; then export RESET_USER_HEAP=1; fi
seed="docker exec -i -e ASG_NOTIFY=$1 -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < $script_dir/seed.rb 2>${SEED_LOG:-/dev/stderr}"
CASES_DIR="$script_dir" python3 "$script_dir/../timeparse/diff.py" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
