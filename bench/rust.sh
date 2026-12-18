#!/usr/bin/env bash
# Run the Rust Canvas server as the bench target, the way rails.sh runs
# Rails: container $BENCH_SERVER on $BENCH_NET at http://bench-server:3000,
# pinned to the server cores, against canvas_bench on the bench Postgres and
# Redis, with the same config overlay, volumes and image, log level warn.
# No job worker runs beside it (CANVAS_JOB_WORKER=0), as Rails' bench runs
# Puma without one.
#
#   rust.sh             (re)create the server container and wait until healthy
#   rust.sh exec CMD..  run CMD once in the same environment (canvas-jobs)
#   rust.sh --stop      remove the server container
#
# RUST_BIN       the release binary to run (default: the bench target dir's
#                musl release build); canvas-jobs is taken from beside it
# RUST_DB_POOL   Postgres pool size (default 24: Rails' 24 single-threaded
#                Puma workers hold at most 24 connections, so Postgres sees
#                the same peak concurrency from either target)
set -euo pipefail
source "$(dirname "$0")/lib.sh"
cd "$REPO_DIR"

if [[ "${1:-}" == "--stop" ]]; then
  docker rm -f "$BENCH_SERVER" >/dev/null 2>&1 || true
  exit 0
fi

bin=$(realpath "${RUST_BIN:-/scratch/cargo/bench-compare/x86_64-unknown-linux-musl/release/canvas-server}")
[[ -x "$bin" ]] || { echo "no Rust binary at $bin (build it with cargo build --release)" >&2; exit 1; }

"$BENCH_DIR/infra.sh"

# The same config overlay as rails.sh: tracked config/ plus the bench's
# yml and credentials (security.yml holds the services JWT keys Rust reads).
overlay=$BENCH_STATE/app-config
mkdir -p "$overlay"
rsync -a --delete --exclude /locales/generated \
  --exclude-from=<(git ls-files --others --ignored --exclude-standard config | sed 's|^config/|/|') \
  config/ "$overlay/"
cp "$BENCH_DIR"/config/*.yml "$overlay/"
cp -r "$BENCH_DIR/config/credentials" "$overlay/"

volumes=(-v "$REPO_DIR:/usr/src/app" -v "$overlay:/usr/src/app/config"
  -v "$bin:/usr/local/bin/canvas-server:ro"
  -v "$(dirname "$bin")/canvas-jobs:/usr/local/bin/canvas-jobs:ro")
for pair in public_dist:/usr/src/app/public/dist \
  brandable_css_brands:/usr/src/app/app/stylesheets/brandable_css_brands \
  locales:/usr/src/app/config/locales/generated \
  translations:/usr/src/app/public/javascripts/translations; do
  volumes+=(-v "canvas-lms_$pair")
done
env=(-e RAILS_ENV=production -e CANVAS_ROOT=/usr/src/app -e PORT=3000 -e RUST_LOG=warn
  -e ENCRYPTION_KEY=facdd3a131ddd8988b14f6e4e01039c93cfa0160
  -e DATABASE_URL="postgres://postgres:sekret@$BENCH_PG/${BENCH_DB}"
  -e CANVAS_REDIS_HOST="$BENCH_REDIS"
  -e CANVAS_DB_POOL="${RUST_DB_POOL:-24}" -e CANVAS_JOB_WORKER=0)
common=(--network "$BENCH_NET" --cpuset-cpus "$BENCH_SERVER_CPUS" -w /usr/src/app "${volumes[@]}" "${env[@]}")

if [[ "${1:-}" == "exec" ]]; then
  shift
  exec docker run --rm -i --name "bench-exec-$$" "${common[@]}" -v "$BENCH_STATE:/bench-state" \
    --entrypoint "$1" canvas-lms-web "${@:2}"
fi

docker rm -f "$BENCH_SERVER" >/dev/null 2>&1 || true
docker run -d --name "$BENCH_SERVER" "${common[@]}" --entrypoint /usr/local/bin/canvas-server canvas-lms-web >/dev/null

for _ in $(seq 1 120); do
  if docker exec "$BENCH_SERVER" curl -fs -m 5 -o /dev/null http://localhost:3000/health_check; then
    echo "BENCH_BASE_URL=http://$BENCH_SERVER:3000"
    exit 0
  fi
  sleep 1
done
docker logs --tail 50 "$BENCH_SERVER" >&2
exit 1
