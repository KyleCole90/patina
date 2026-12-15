#!/usr/bin/env bash
# Gate 1 for w25-auth-oidc: run.sh CASESET [SEED]
# Starts slot SLOT's Rails and Rust servers (or Rails only if RAILS_ONLY=1),
# seeds the DB, and compares HTTP + DB diffs for CASESET.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-4}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w25-auth-oidc/x86_64-unknown-linux-musl/gate/canvas-server}
seed_file=$(mktemp)
cleanup() {
  rm -f "$seed_file"
  if [[ -n "${captcha_config:-}" || "${AUTH_IAM:-0}" == "1" ]]; then
    rust/scripts/rails-test-server.sh --stop
    if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
      rust/scripts/rust-test-server.sh --stop
    fi
    rm -f "${captcha_config:-}"
  fi
}
trap cleanup EXIT
if [[ "${AUTH_IAM:-0}" == "1" ]]; then
  iam="-e VAULT_ADDR=http://w26-idp-9:8080 -e VAULT_IAM_AUTH_ENABLED=true -e VAULT_AWS_AUTH_ROLE=auth-fixture"
  iam+=" -e VAULT_AWS_AUTH_HEADER_VALUE=auth-test -e AWS_ACCESS_KEY_ID=fake-iam -e AWS_SECRET_ACCESS_KEY=fake-secret -e AWS_SESSION_TOKEN=fake-session"
  export CANVAS_TEST_SERVER_ARGS="$CANVAS_TEST_SERVER_ARGS $iam"
  export CANVAS_RUST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS $iam"
  rust/scripts/rails-test-server.sh --stop
fi
if [[ "${AUTH_CAPTCHA:-0}" == "1" ]]; then
  # Bind only in this slot. Use the same synthetic public site key on both servers.
  captcha_config=$(mktemp)
  printf 'recaptcha_keys:\n  client_key: auth-site-key\n' > "$captcha_config"
  chmod 644 "$captcha_config"
  export CANVAS_TEST_SERVER_ARGS="$CANVAS_TEST_SERVER_ARGS -v $captcha_config:/usr/src/app/config/credentials.test.yml:ro"
  export CANVAS_RUST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS -v $captcha_config:/usr/src/app/config/credentials.test.yml:ro"
  rust/scripts/rails-test-server.sh --stop
fi
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh >/dev/null
fi
if [[ -n "${AUTH_NET:-}" ]]; then
  for c in "$CANVAS_TEST_SERVER_NAME" "$CANVAS_RUST_SERVER_NAME"; do
    if [[ "$c" == "$CANVAS_RUST_SERVER_NAME" && "${RAILS_ONLY:-0}" == 1 ]]; then continue; fi
    docker network connect "$AUTH_NET" "$c" 2>/dev/null || docker network inspect "$AUTH_NET" --format '{{json .Containers}}' | grep -q "$c"
  done
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{println .IPAddress}}{{end}}' "$1" | grep -v '^198\.1[89]\.' | head -1; }
if [[ -n "${EXTRA_SEED:-}" ]]; then
  sed "/^# EXTRA_SEED/r $d/$EXTRA_SEED" "$d/${2:-seed.rb}" > "$seed_file"
else
  cp "$d/${2:-seed.rb}" "$seed_file"
fi
seed="docker exec -i -e AUTH_BRAND=${AUTH_BRAND:-0} -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$seed_file'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
