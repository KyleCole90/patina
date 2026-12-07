#!/usr/bin/env bash
# Fault gate: run.sh FAULT CASESET [SEED]
# Restarts slot SLOT's Rails and Rust servers with one fault injected into
# both, then timeparse/diff.py seeds the DB and diffs CASESET (cases.py) on
# HTTP plus every DB row. FAULT is one of:
#   none   both servers as usual
#   redis  Redis configured but refusing connections (port 6390): Rails
#          mounts redis-down.yml, Rust gets CANVAS_REDIS_PORT/REDIS_PORT
#   noperm Redis up, but its default user may not run SETEX, SET or DEL:
#          those commands raise Redis::PermissionError (NOPERM) mid-request.
#          Both servers use their own Redis, canvas-fault-redis-SLOT
#   jwt    config/security.yml without jwt_encryption_keys, in both
# `boot.sh` covers the missing encryption_key (both refuse to start).
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."
fault=$1
SLOT=${SLOT:-5}
tmp=${FAULT_TMP:-/tmp/fault-gate-$SLOT}
mkdir -p "$tmp"
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
rails_extra="" rust_extra=""
case $fault in
  none) ;;
  redis)
    rails_extra="-v $script_dir/redis-down.yml:/usr/src/app/config/redis.yml:ro"
    rust_extra="-e CANVAS_REDIS_PORT=6390 -e REDIS_PORT=6390" ;;
  noperm)
    fr=canvas-fault-redis-$SLOT
    docker rm -f "$fr" >/dev/null 2>&1 || true
    docker run -d --rm --name "$fr" --network canvas-lms_default redis:alpine redis-server --save '' \
      --user default on nopass '~*' '&*' +@all -setex -set -del >/dev/null
    printf 'test:\n  url: redis://%s/<%%= ENV.fetch("PARALLEL_INDEX", "1") %%>\n  connect_timeout: 0.5\n' "$fr" >"$tmp/redis-noperm.yml"
    rails_extra="-v $tmp/redis-noperm.yml:/usr/src/app/config/redis.yml:ro"
    rust_extra="-e CANVAS_REDIS_HOST=$fr -e REDIS_HOST=$fr" ;;
  jwt)
    python3 -I "$script_dir/strip_security.py" jwt_encryption_keys <config/security.yml >"$tmp/security.yml"
    rails_extra="-v $tmp/security.yml:/usr/src/app/config/security.yml:ro"
    rust_extra="$rails_extra" ;;
  *) echo "unknown fault $fault" >&2; exit 2 ;;
esac
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log $rails_extra"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $rust_extra"
: "${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN to a repo-relative canvas-server}"
# a fault is a boot-time setting: always start fresh
docker rm -f "$CANVAS_TEST_SERVER_NAME" "$CANVAS_RUST_SERVER_NAME" >/dev/null 2>&1 || true
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < $script_dir/${3:-seed.rb}"
CASES_DIR="$script_dir" python3 "$script_dir/../timeparse/diff.py" "$2" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
