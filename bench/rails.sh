#!/usr/bin/env bash
# Run Canvas as the production Rails bench target: RAILS_ENV=production,
# YJIT, Puma per config/puma.rb, Redis cache_store, production assets, log
# level warn, against canvas_bench on the bench Postgres. Pinned to the server
# cores, on the bench network, as container $BENCH_SERVER at
# http://bench-server:3000.
#
#   rails.sh             (re)create the server container and wait until healthy
#   rails.sh exec CMD..  run CMD once in the same environment (rake, runner)
#   rails.sh --stop      remove the server container
#
# The app's config/ is the repo's tracked config/ plus rust/bench/config/*.yml,
# assembled under $BENCH_STATE/app-config, so the developer's untracked
# config/*.yml never leaks in and the repo tree is not written.
set -euo pipefail
source "$(dirname "$0")/lib.sh"
cd "$REPO_DIR"

if [[ "${1:-}" == "--stop" ]]; then
  docker rm -f "$BENCH_SERVER" >/dev/null 2>&1 || true
  exit 0
fi

"$BENCH_DIR/infra.sh"

overlay=$BENCH_STATE/app-config
mkdir -p "$overlay"
rsync -a --delete --exclude /locales/generated \
  --exclude-from=<(git ls-files --others --ignored --exclude-standard config | sed 's|^config/|/|') \
  config/ "$overlay/"
cp "$BENCH_DIR"/config/*.yml "$overlay/"
# Rails credentials hold the services JWT secrets (canvas_security), which
# pages that embed the rich content editor sign tokens with.
cp -r "$BENCH_DIR/config/credentials" "$overlay/"

# Same volumes as the compose web service, except tmp and log, which the
# bench keeps to itself.
volumes=(-v "$REPO_DIR:/usr/src/app" -v "$overlay:/usr/src/app/config"
  -v canvas-bench-tmp:/usr/src/app/tmp -v canvas-bench-log:/usr/src/app/log)
for pair in bundler:/home/docker/.bundle canvas-docker-gems:/home/docker/.gem \
  node_modules:/usr/src/app/node_modules public_dist:/usr/src/app/public/dist \
  brandable_css_brands:/usr/src/app/app/stylesheets/brandable_css_brands \
  locales:/usr/src/app/config/locales/generated \
  translations:/usr/src/app/public/javascripts/translations \
  js-utils_es:/usr/src/app/packages/js-utils/es js-utils_lib:/usr/src/app/packages/js-utils/lib \
  js-utils_node_modules:/usr/src/app/packages/js-utils/node_modules \
  styleguide:/usr/src/app/app/views/info api_docs:/usr/src/app/public/doc/api; do
  volumes+=(-v "canvas-lms_$pair")
done
env=(-e RAILS_ENV=production -e RUBY_YJIT_ENABLE=1
  -e ENCRYPTION_KEY=facdd3a131ddd8988b14f6e4e01039c93cfa0160 -e POSTGRES_PASSWORD=sekret
  # Bench-only key for config/credentials/production.yml.enc; it guards nothing real.
  -e RAILS_MASTER_KEY=87c51579dcd82661282cb0e555e48b96
  -e PUMA_WORKERS="${PUMA_WORKERS:-24}"
  # Point at a scratch database and Redis db while developing the bench.
  -e BENCH_DB="${BENCH_DB:-canvas_bench}" -e BENCH_REDIS_URL="${BENCH_REDIS_URL:-redis://bench-redis/0}")
common=(--network "$BENCH_NET" --cpuset-cpus "$BENCH_SERVER_CPUS" "${volumes[@]}" "${env[@]}")

if [[ "${1:-}" == "exec" ]]; then
  shift
  exec docker run --rm -i --name "bench-exec-$$" "${common[@]}" -v "$BENCH_STATE:/bench-state" canvas-lms-web "$@"
fi

docker rm -f "$BENCH_SERVER" >/dev/null 2>&1 || true
docker run -d --name "$BENCH_SERVER" "${common[@]}" canvas-lms-web \
  bundle exec puma -C /usr/src/app/rust/bench/config/puma.rb >/dev/null

for _ in $(seq 1 300); do
  if docker exec "$BENCH_SERVER" curl -fs -m 5 -o /dev/null http://localhost:3000/health_check; then
    echo "BENCH_BASE_URL=http://$BENCH_SERVER:3000"
    exit 0
  fi
  sleep 1
done
docker logs --tail 50 "$BENCH_SERVER" >&2
exit 1
