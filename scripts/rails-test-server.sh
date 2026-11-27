#!/usr/bin/env bash
# Start Rails as the out-of-process test server (RAILS_ENV=test, Puma, the
# canvas_test DB) and wait until it is healthy. Safe to rerun. Prints the
# value to export for spec runs. `--stop` removes it.
# CANVAS_TEST_SERVER_ARGS adds `docker compose run` args (env, mounts).
# CANVAS_TEST_SERVER_LOG appends Puma's request log to that repo path.
set -euo pipefail
cd "$(dirname "$0")/../.."
name=${CANVAS_TEST_SERVER_NAME:-canvas-test-server}
port=3000

if [[ "${1:-}" == "--stop" ]]; then
  # a bare --stop would remove the shared default server, and two cp11
  # fixers did that by forgetting their slot
  [[ -n ${CANVAS_TEST_SERVER_NAME:-} || ${2:-} == --default ]] ||
    { echo "--stop: set CANVAS_TEST_SERVER_NAME to your slot's server, or pass --stop --default" >&2; exit 1; }
  docker rm -f "$name" >/dev/null 2>&1 || true
  exit 0
fi

if ! docker ps --format '{{.Names}}' | grep -qx "$name"; then
  docker rm -f "$name" >/dev/null 2>&1 || true
  # one thread: the server applies each request's Timecop header process-wide
  puma="bundle exec puma -t 1:1 -b tcp://0.0.0.0:$port"
  if [[ -n "${CANVAS_TEST_SERVER_LOG:-}" ]]; then
    puma="exec $puma --log-requests >>'$CANVAS_TEST_SERVER_LOG' 2>&1"
  fi
  # shellcheck disable=SC2086
  docker compose run -d --rm --name "$name" \
    -e RAILS_ENV=test -e CANVAS_TEST_SERVER_MODE=1 -e TEST_CACHE_CLASSES=1 \
    --env-from-file rust/config/test-mode.env \
    ${CANVAS_TEST_SERVER_ARGS:-} web bash -c "$puma" >/dev/null
fi

for _ in $(seq 1 180); do
  if docker exec "$name" curl -fs -m 5 -o /dev/null "http://localhost:$port/health_check"; then
    echo "CANVAS_EXTERNAL_SERVER=http://$name:$port"
    exit 0
  fi
  sleep 1
done
docker logs --tail 50 "$name" >&2
exit 1
