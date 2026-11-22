#!/usr/bin/env bash
# Start Rails as the out-of-process test server (RAILS_ENV=test, Puma, the
# canvas_test DB) and wait until it is healthy. Safe to rerun. Prints the
# value to export for spec runs. `--stop` removes it.
set -euo pipefail
cd "$(dirname "$0")/../.."
name=${CANVAS_TEST_SERVER_NAME:-canvas-test-server}
port=3000

if [[ "${1:-}" == "--stop" ]]; then
  docker rm -f "$name" >/dev/null 2>&1 || true
  exit 0
fi

if ! docker ps --format '{{.Names}}' | grep -qx "$name"; then
  docker rm -f "$name" >/dev/null 2>&1 || true
  # one thread: the server applies each request's Timecop header process-wide
  docker compose run -d --rm --name "$name" \
    -e RAILS_ENV=test -e CANVAS_TEST_SERVER_MODE=1 -e TEST_CACHE_CLASSES=1 \
    web bundle exec puma -t 1:1 -b "tcp://0.0.0.0:$port" >/dev/null
fi

for _ in $(seq 1 180); do
  if docker exec "$name" curl -fs -o /dev/null "http://localhost:$port/health_check"; then
    echo "CANVAS_EXTERNAL_SERVER=http://$name:$port"
    exit 0
  fi
  sleep 1
done
docker logs --tail 50 "$name" >&2
exit 1
