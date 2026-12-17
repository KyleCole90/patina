#!/usr/bin/env bash
# Run each spec file in-process (stock), against the external Rails test
# server (external), and against the Rust server proxying to it (rust), one
# run at a time (all share canvas_test). Logs go to $OUT; one summary line
# per run: mode, file, wall seconds, rspec counts.
# Usage: rust/scripts/both-modes.sh [--only "stock external rust"] spec/a_spec.rb ...
# SLOT=n runs on slot n instead (parallel-specs.sh's layout): DB
# canvas_test_n, redis db n+1, servers canvas-test-server-n and
# canvas-rust-test-server-n, and its own Chrome, canvas-selenium-n, and canvas-rce-api-n.
set -uo pipefail
cd "$(dirname "$0")/../.."
OUT=${OUT:-tmp/both-modes}
modes="stock external"
if [[ "${1:-}" == "--only" ]]; then modes=$2; shift 2; fi
mkdir -p "$OUT"
# selenium needs the production build; the dev build's React warnings fail examples
export CANVAS_TEST_SERVER_ARGS=${CANVAS_TEST_SERVER_ARGS:--e USE_OPTIMIZED_JS=true}
slot_args=()
if [[ -n "${SLOT:-}" ]]; then
  slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
  mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
  export CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT
  export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
  export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT
  export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000
  export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
  chrome=canvas-selenium-$SLOT
  if ! docker ps --format '{{.Names}}' | grep -qx "$chrome"; then
    network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
    docker run -d --rm --init --name "$chrome" --network "$network" --shm-size 2g \
      selenium/standalone-chromium:145.0 >/dev/null || exit 1
  fi
  rust/scripts/rce-api.sh "canvas-rce-api-$SLOT" || exit 1
  # shellcheck disable=SC2206
  slot_args=($slot_env $mounts -e "SELENIUM_URL=http://$chrome:4444/wd/hub" -e "RCE_HOST=http://canvas-rce-api-$SLOT"
    -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro")
fi
[[ ${RUST_JOBS_ONLY:-0} == 1 ]] && export CANVAS_RUST_SERVER_ARGS="${CANVAS_RUST_SERVER_ARGS:-} -e CANVAS_RUST_JOBS_ONLY=1"
server=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
if [[ " $modes " == *" rust "* ]]; then
  rust_server=$(rust/scripts/rust-test-server.sh | tail -1) || exit 1
fi
for f in "$@"; do
  for mode in $modes; do
    env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
    [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
    [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
    [[ ${RUST_JOBS_ONLY:-0} == 1 ]] && env_args+=(-e CANVAS_RUST_JOBS_ONLY=1)
    log="$OUT/$mode-$(basename "${f%%[*}" .rb).log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "$f" >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
# The specs leave the Rails server caching special accounts (site admin, the
# default account) by id. A gate-1 seed that recreates them under other ids
# then made every request without X-Canvas-Test-Reset a 500 until a restart
# (wave 18). One reset request empties those caches; health_check loads no
# account, so they refill from the seeded rows.
docker exec "${CANVAS_TEST_SERVER_NAME:-canvas-test-server}" curl -fs -m 30 -o /dev/null \
  -H 'X-Canvas-Test-Reset: 1' http://localhost:3000/health_check ||
  echo "both-modes: could not reset the Rails server's caches; restart it before gate 1" >&2
