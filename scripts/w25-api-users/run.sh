#!/usr/bin/env bash
# Gate 1 for w25-api-users: run.sh CASESET [SEED]
# Starts slot SLOT's Rails and Rust servers (or Rails only if RAILS_ONLY=1),
# seeds the DB, and compares HTTP + DB diffs for CASESET.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-13}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_TEST_SERVER_ARGS="$CANVAS_TEST_SERVER_ARGS ${SERVICE_ARGS:-}"
export CANVAS_RUST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS ${SERVICE_ARGS:-}"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w25-api-users/x86_64-unknown-linux-musl/gate/canvas-server}
seed_file=$(mktemp)
cleanup() {
  rm -f "$seed_file"
  if [[ -n "${captcha_config:-}" ]]; then
    rust/scripts/rails-test-server.sh --stop
    if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
      rust/scripts/rust-test-server.sh --stop
    fi
    rm -f "$captcha_config" "$captcha_hosts"
  fi
}
trap cleanup EXIT
if [[ "${AUTH_CAPTCHA:-0}" == "1" ]]; then
  # Bind only in this slot. Use the same synthetic public site key on both servers.
  captcha_config=$(mktemp)
  printf 'recaptcha_keys:\n  client_key: auth-site-key\n' > "$captcha_config"
  # Google's siteverify resolves to a private address on this slot's two
  # servers only, from boot: CanvasHttp refuses it, with no outside traffic.
  captcha_hosts=$(mktemp)
  printf '127.0.0.1 localhost\n::1 localhost\n10.255.255.1 www.google.com\nfd00::1 www.google.com\n' > "$captcha_hosts"
  chmod 644 "$captcha_config" "$captcha_hosts"
  export CANVAS_TEST_SERVER_ARGS="$CANVAS_TEST_SERVER_ARGS -v $captcha_config:/usr/src/app/config/credentials.test.yml:ro -v $captcha_hosts:/etc/hosts:ro"
  export CANVAS_RUST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS -v $captcha_config:/usr/src/app/config/credentials.test.yml:ro -v $captcha_hosts:/etc/hosts:ro"
  rust/scripts/rails-test-server.sh --stop
  rust/scripts/rust-test-server.sh --stop
fi
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh >/dev/null
fi
if [[ -n "${FAKE_HOST:-}" ]]; then
  for c in "$CANVAS_TEST_SERVER_NAME" $([[ "${RAILS_ONLY:-0}" != "1" ]] && echo "$CANVAS_RUST_SERVER_NAME"); do
    for fake_host in $FAKE_HOST; do
      docker exec "$c" ruby -rsocket -e '
        ips = Addrinfo.getaddrinfo(ARGV[0], 443).map(&:ip_address).uniq
        abort "unexpected fake address: #{ips}" unless ips.include?(ARGV[1]) && (ips - [ARGV[1], "fd00::1"]).empty?
      ' "$fake_host" "$FAKE_IP"
    done
  done
fi
if [[ -n "${captcha_config:-}" ]]; then
  for c in "$CANVAS_TEST_SERVER_NAME" $([[ "${RAILS_ONLY:-0}" != "1" ]] && echo "$CANVAS_RUST_SERVER_NAME"); do
    # both families: an IPv4-only entry lets the AAAA lookup reach DNS
    addrs=$(docker exec "$c" ruby -rsocket -e 'puts Addrinfo.getaddrinfo("www.google.com", 443).map(&:ip_address).uniq.sort')
    if [[ -z "$addrs" || -n "$(grep -vxE '10\.255\.255\.1|fd00::1' <<<"$addrs")" ]]; then
      echo "$c does not resolve www.google.com to the blocked addresses only" >&2
      exit 1
    fi
  done
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
if [[ -n "${EXTRA_SEED:-}" ]]; then
  sed "/^# EXTRA_SEED/r $d/$EXTRA_SEED" "$d/${2:-seed.rb}" > "$seed_file"
else
  cp "$d/${2:-seed.rb}" "$seed_file"
fi
seed="docker exec -i -e LDAP_HOST=w25-ldap-$SLOT -e AUTH_BRAND=${AUTH_BRAND:-0} -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$seed_file'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
