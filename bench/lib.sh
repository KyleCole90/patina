# shellcheck shell=bash
# Shared constants for the benchmark scripts. Source it; do not run it.
#
# Placement: the host has 16 cores (32 threads; core N is CPUs N and N+16).
# k6 gets cores 12-15. The server under test, Postgres and Redis share
# cores 0-11. Every target uses these same sets.
BENCH_K6_CPUS="12-15,28-31"
BENCH_SERVER_CPUS="0-11,16-27"

BENCH_NET=canvas-bench
BENCH_PG=bench-postgres
BENCH_REDIS=bench-redis
# The server under test always runs in this container, whatever the target.
BENCH_SERVER=${BENCH_SERVER:-bench-server}
BENCH_DB=${BENCH_DB:-canvas_bench}

BENCH_STATE=${BENCH_STATE:-/scratch/canvas-bench}
BENCH_DUMP=${BENCH_DUMP:-$BENCH_STATE/canvas_bench.dump}
BENCH_FIXTURES=${BENCH_FIXTURES:-$BENCH_STATE/fixtures.json}

# Pinned images, so a run weeks later uses the same Postgres, Redis and k6.
# Tagged from canvas-lms-postgres (docker-compose/postgres, PG 14) on 2026-11-22;
# rebuild with: docker build -t canvas-bench/postgres:14 docker-compose/postgres
BENCH_PG_IMAGE=canvas-bench/postgres:14
BENCH_REDIS_IMAGE=redis@sha256:7958cfbb9d152f87dadfbc89f1b0b15938f0b81ff8982feb327476f4911935c3
BENCH_K6_IMAGE=grafana/k6@sha256:3d8e5c7f1d53ec59408c2ffbd9943602a0985ffcbd4a2430ec00f3ffca89796e

BENCH_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_DIR=$(cd "$BENCH_DIR/../.." && pwd)

bench_psql() { docker exec -i "$BENCH_PG" psql -U postgres -v ON_ERROR_STOP=1 -Atq "$@"; }
