#!/usr/bin/env bash
# Start the bench Postgres and Redis containers on their own network, pinned
# to the server cores. Idempotent: a running container is left alone.
# `--stop` removes both (the Postgres data dir under $BENCH_STATE stays).
set -euo pipefail
source "$(dirname "$0")/lib.sh"

if [[ "${1:-}" == "--stop" ]]; then
  docker rm -f "$BENCH_PG" "$BENCH_REDIS" >/dev/null 2>&1 || true
  exit 0
fi

mkdir -p "$BENCH_STATE/pgdata"
docker network inspect "$BENCH_NET" >/dev/null 2>&1 || docker network create "$BENCH_NET" >/dev/null

running() { [[ "$(docker inspect -f '{{.State.Running}}' "$1" 2>/dev/null)" == true ]]; }

if ! running "$BENCH_PG"; then
  docker rm -f "$BENCH_PG" >/dev/null 2>&1 || true
  mapfile -t pg_flags < <(grep -Ev '^\s*(#|$)' "$BENCH_DIR/config/postgres.conf" | sed 's/^/-c\n/')
  docker run -d --name "$BENCH_PG" --network "$BENCH_NET" \
    --cpuset-cpus "$BENCH_SERVER_CPUS" --shm-size 9g \
    -e POSTGRES_PASSWORD=sekret \
    -v "$BENCH_STATE/pgdata:/var/lib/postgresql/data" \
    -v "$BENCH_STATE:/bench-state" \
    "$BENCH_PG_IMAGE" postgres "${pg_flags[@]}" >/dev/null
fi

if ! running "$BENCH_REDIS"; then
  docker rm -f "$BENCH_REDIS" >/dev/null 2>&1 || true
  docker run -d --name "$BENCH_REDIS" --network "$BENCH_NET" \
    --cpuset-cpus "$BENCH_SERVER_CPUS" \
    -v "$BENCH_DIR/config/redis.conf:/usr/local/etc/redis/redis.conf:ro" \
    "$BENCH_REDIS_IMAGE" redis-server /usr/local/etc/redis/redis.conf >/dev/null
fi

for _ in $(seq 1 60); do
  if docker exec "$BENCH_PG" pg_isready -U postgres -q && docker exec "$BENCH_REDIS" redis-cli ping >/dev/null 2>&1; then
    exit 0
  fi
  sleep 1
done
echo "bench Postgres or Redis did not come up" >&2
docker logs --tail 30 "$BENCH_PG" >&2
exit 1
