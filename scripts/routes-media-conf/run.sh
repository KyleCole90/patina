#!/usr/bin/env bash
# Gate 1 (HTTP parity), wave 16 routes-media-conf on slot 4: run.sh <setup.rb> <diff.py>
set -euo pipefail
SCRIPT_DIR=${SCRIPT_DIR:-$(cd "$(dirname "$0")" && pwd)}
cd "${REPO_ROOT:-$SCRIPT_DIR/../../..}"
slot=4
SETUP=${1:?setup.rb}; DIFF=${2:?diff.py}
ip() { docker inspect -f '{{(index .NetworkSettings.Networks "canvas-lms_default").IPAddress}}' "$1"; }
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$slot
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts ${EXTRA_RAILS_ARGS:-}"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$slot
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$slot:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true ${EXTRA_RUST_ARGS:-}"
[[ -n ${NO_START:-} ]] || rust/scripts/rails-test-server.sh >/dev/null
[[ -n ${NO_START:-} ]] || CANVAS_RUST_BIN=${CANVAS_RUST_BIN:?} rust/scripts/rust-test-server.sh >/dev/null
mkdir -p tmp/routes-media-conf
setup=tmp/routes-media-conf/$SETUP.json
if [[ "$SETUP" != "none" ]]; then
  docker exec -i -e BBB_DOMAIN=${BBB_DOMAIN:-bbb.blah.com} -e NOTIFY=${NOTIFY:-0} -e VERICITE=${VERICITE:-0} -e CEDAR=${CEDAR:-0} -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "canvas-test-server-$slot" \
    bash -c "cd /usr/src/app && bin/rails runner -" < "$SCRIPT_DIR/$SETUP" 2>&1 | grep '^{' >"$setup"
else
  echo '{}' >"$setup"
fi
since=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
rc=0
python3 "$SCRIPT_DIR/$DIFF" "http://$(ip canvas-test-server-$slot):3000" "http://$(ip canvas-rust-test-server-$slot):3000" "$setup" || rc=$?
echo "=== Rust server log (since $since) ==="
docker logs --since "$since" "canvas-rust-test-server-$slot" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -E 'served=|fallback=' | grep -oE '(served|fallback)=("[^"]*"|\S+)|path=\S+' | paste - - | sort | uniq -c | sort -rn | head -30
exit $rc
