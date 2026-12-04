#!/usr/bin/env bash
# Build the Rust server and run it as the out-of-process test server, in
# front of the Rails test server (rails-test-server.sh), which serves every
# route Rust doesn't. Safe to rerun: it restarts only when the binary
# or its secrets changed. Prints the value to export for spec runs. `--stop` removes it.
# CANVAS_RUST_SERVER_NAME and CANVAS_RUST_UPSTREAM override the defaults;
# CANVAS_RUST_SERVER_ARGS adds `docker compose run` args (a slot's DB env).
# CANVAS_RUST_BIN runs that prebuilt binary instead of building.
# CANVAS_BUILD_PROFILE picks the cargo profile: gate (default, incremental,
# minutes per edit) or release. Set CARGO_TARGET_DIR to one stable dir per
# worker so incremental builds reuse it.
set -euo pipefail
cd "$(dirname "$0")/../.."
name=${CANVAS_RUST_SERVER_NAME:-canvas-rust-test-server}
port=3000

if [[ "${1:-}" == "--stop" ]]; then
  # a bare --stop would remove the shared default server, and two cp11
  # fixers did that by forgetting their slot
  [[ -n ${CANVAS_RUST_SERVER_NAME:-} || ${2:-} == --default ]] ||
    { echo "--stop: set CANVAS_RUST_SERVER_NAME to your slot's server, or pass --stop --default" >&2; exit 1; }
  docker rm -f "$name" >/dev/null 2>&1 || true
  exit 0
fi

# static, so it runs in any image; zlib comes from source, since the host has
# no musl toolchain or static libz
target=x86_64-unknown-linux-musl
bin=${CANVAS_RUST_BIN:-}
if [[ -z $bin ]]; then
  profile=${CANVAS_BUILD_PROFILE:-gate}
  (cd rust && CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
    scripts/cargo-slot.sh nice mise exec rust@stable -- cargo build --quiet --profile "$profile" --target $target -p canvas-server)
  bin=$(cd rust && realpath "${CARGO_TARGET_DIR:-target}/$target/$profile/canvas-server")
fi
sha=$( (cat "$bin" rust/config/test-mode.env; echo "${CANVAS_RUST_SERVER_ARGS:-}") | sha256sum | cut -c1-16)

upstream=${CANVAS_RUST_UPSTREAM:-$(rust/scripts/rails-test-server.sh | tail -1 | cut -d= -f2)}

running=$(docker inspect -f '{{.State.Running}} {{index .Config.Labels "canvas.rust.sha"}} {{index .Config.Labels "canvas.rust.upstream"}}' "$name" 2>/dev/null || true)
if [[ "$running" != "true $sha $upstream" ]]; then
  docker rm -f "$name" >/dev/null 2>&1 || true
  # the web service's env and network: same DB password and compose network
  # as the Rails test server, and the same fixed secrets
  # shellcheck disable=SC2086
  docker compose run -d --rm --no-deps --name "$name" ${CANVAS_RUST_SERVER_ARGS:-} \
    --label "canvas.rust.sha=$sha" --label "canvas.rust.upstream=$upstream" \
    -v "$(realpath "$bin"):/usr/local/bin/canvas-server:ro" \
    -e CANVAS_TEST_SERVER_MODE=1 -e CANVAS_UPSTREAM="$upstream" -e PORT=$port \
    --env-from-file rust/config/test-mode.env \
    --entrypoint /usr/local/bin/canvas-server web >/dev/null
fi

for _ in $(seq 1 60); do
  if docker exec "$name" curl -fs -m 5 -o /dev/null "http://localhost:$port/health_check"; then
    echo "CANVAS_EXTERNAL_SERVER=http://$name:$port"
    exit 0
  fi
  sleep 1
done
docker logs --tail 50 "$name" >&2
exit 1
