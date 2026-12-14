#!/usr/bin/env bash
# Gate 1 for w25-auth-ldap: run.sh CASESET
# Starts slot SLOT's Rails and Rust servers (Rails only if RAILS_ONLY=1)
# and the OpenLDAP fake, seeds the DB and diffs HTTP + DB for CASESET.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-5}
ldap="w25-ldap-$SLOT"
if ! docker ps --format '{{.Names}}' | grep -qx "$ldap"; then
  docker build -q -t w25-openldap "$d/ldap" >/dev/null
  docker rm -f "$ldap" >/dev/null 2>&1 || true
  docker run -d --name "$ldap" --network canvas-lms_default -e LDAP_HOSTNAME="$ldap" w25-openldap >/dev/null
  sleep 3
fi
# FAKES=1: the fake SNS and reCAPTCHA, with sns_creds and recaptcha_keys
# pointing at them (restart the servers when switching: credentials load
# at boot). reCAPTCHA answers as www.google.com from a non-private range,
# since CanvasHttp refuses private addresses.
pub="w25-pub-$SLOT"
pub_ip="198.18.$SLOT.10"
if [[ "${FAKES:-0}" == "1" ]]; then
  sns="w25-sns-$SLOT"
  if ! docker ps --format '{{.Names}}' | grep -qx "$sns"; then
    docker rm -f "$sns" >/dev/null 2>&1 || true
    docker run -d --name "$sns" --network canvas-lms_default -v "$d/sns/fake_sns.py:/fake_sns.py:ro" python:3-alpine python -u /fake_sns.py >/dev/null
  fi
  docker network inspect "$pub" >/dev/null 2>&1 || docker network create --subnet "198.18.$SLOT.0/24" "$pub" >/dev/null
  rc="w25-recaptcha-$SLOT"
  if ! docker ps --format '{{.Names}}' | grep -qx "$rc"; then
    docker rm -f "$rc" >/dev/null 2>&1 || true
    docker run -d --name "$rc" --network "$pub" --ip "$pub_ip" -v "$d/recaptcha/fake_recaptcha.py:/fake.py:ro" \
      -v /scratch/wave25/auth-ldap/rc:/certs:ro python:3-alpine python -u /fake.py >/dev/null
  fi
  creds="/scratch/wave25/auth-ldap/credentials.test.yml"
  { cat config/credentials.test.yml; echo
    printf 'sns_creds:\n  access_key_id: AKIDW25TEST\n  secret_access_key: w25secret\n  endpoint: http://%s:8000\n' "$sns"
    printf 'recaptcha_keys:\n  server_key: w25-server-key\n  client_key: w25-site-key\n'; } > "$creds"
  EXTRA_SERVER_ARGS="${EXTRA_SERVER_ARGS:-} -v $creds:/usr/src/app/config/credentials.test.yml:ro"
fi
# a listener that never answers, for the LDAP timeout
docker exec "$ldap" sh -c 'netstat -ltn 2>/dev/null | grep -q ":3899 "' || docker exec -d "$ldap" nc -lk -p 3899 -e sleep 600
ip() { docker inspect -f '{{(index .NetworkSettings.Networks "canvas-lms_default").IPAddress}}' "$1"; }
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log ${EXTRA_SERVER_ARGS:-}"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro ${EXTRA_SERVER_ARGS:-}"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w25-auth-ldap/x86_64-unknown-linux-musl/gate/canvas-server}
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh >/dev/null
fi
if [[ "${FAKES:-0}" == "1" ]]; then
  for c in "$CANVAS_TEST_SERVER_NAME" $([[ "${RAILS_ONLY:-0}" != "1" ]] && echo "$CANVAS_RUST_SERVER_NAME"); do
    docker network connect "$pub" "$c" 2>/dev/null || true
    docker exec -u root "$c" sh -c "grep -q www.google.com /etc/hosts || echo '$pub_ip www.google.com' >> /etc/hosts"
  done
  export AFTER_RESTART="docker exec -u root $CANVAS_TEST_SERVER_NAME sh -c \"grep -q www.google.com /etc/hosts || echo '$pub_ip www.google.com' >> /etc/hosts\""
fi
docker exec "$ldap" cat /etc/w25/certs/ca.crt | docker exec -i "$CANVAS_TEST_SERVER_NAME" sh -c 'cat > /tmp/w25ca.crt'
docker exec "$ldap" cat /etc/w25/certs/server.crt | docker exec -i "$CANVAS_TEST_SERVER_NAME" sh -c 'cat > /tmp/w25srv.crt'
seed_file=$(mktemp)
trap 'rm -f "$seed_file"' EXIT
if [[ -n "${EXTRA_SEED:-}" ]]; then
  sed "/^# EXTRA_SEED/r $d/$EXTRA_SEED" "$d/seed.rb" > "$seed_file"
else
  cp "$d/seed.rb" "$seed_file"
fi
seed="docker exec -i -e LDAP_HOST=$ldap -e LDAP_IP=$(ip "$ldap") -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$seed_file'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
