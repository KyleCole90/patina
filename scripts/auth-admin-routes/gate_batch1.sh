#!/usr/bin/env bash
# Runs Gate 1 for InstAccess tokens + Consul DynamicSettings using isolated
# slot containers with read-only bind-mounted config/consul.yml and
# config/credentials.test.yml (zero edits to the shared checkout).
set -euo pipefail
SLOT=${SLOT:-12}
BIN=${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN to a relative binary path}
REPO=${CANVAS_REPO:-/home/kyle/dev/canvas-lms}
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)

CONSUL_CTR="canvas-consul-$SLOT"
RAILS_CTR="canvas-test-server-$SLOT-ci"
RUST_CTR="canvas-rust-test-server-$SLOT-ci"
CFG_DIR="/scratch/wave16-leftovers/auth-admin-routes/gate-cfg-$SLOT"
mkdir -p "$CFG_DIR"

BLOCKED_JTI="11111111-2222-3333-4444-555555555555"
cleanup() {
  docker rm -f "$RUST_CTR" "$RAILS_CTR" "$CONSUL_CTR" >/dev/null 2>&1 || true
  docker exec -e DISABLE_SPRING=1 "canvas-test-server-$SLOT" bundle exec rails runner \
    'Setting.remove("request_throttle.blocklist")' >/dev/null 2>&1 || true
}
trap cleanup EXIT
docker rm -f "$RUST_CTR" "$RAILS_CTR" "$CONSUL_CTR" >/dev/null 2>&1 || true

# Seed request_throttle.blocklist BEFORE Rails & Rust boot (Rails memoizes it).
docker exec -e DISABLE_SPRING=1 "canvas-test-server-$SLOT" bundle exec rails runner \
  "Setting.set('request_throttle.blocklist', '$BLOCKED_JTI')" >/dev/null

NETWORK=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
docker run -d --rm --name "$CONSUL_CTR" --network "$NETWORK" \
  hashicorp/consul:1.15 agent -dev -client=0.0.0.0 >/dev/null

for _ in $(seq 1 30); do
  if docker exec "$CONSUL_CTR" consul members >/dev/null 2>&1; then break; fi
  sleep 0.5
done

# Seed Consul-only private keys BEFORE Rails & Rust boot so both load them at
# initialization (`inst_access_service_keys.yml` and `request_throttle.yml` are
# memoized by Rails after first load).
docker exec "$CONSUL_CTR" consul kv put private/canvas/test/inst_access_service_keys.yml \
  $'consul-svc/1:\n  issuer: consul-svc.instructure.com\n  secret: consul-only-secret-32-bytes-long\n  key_type: oct\n' >/dev/null
docker exec "$CONSUL_CTR" consul kv put private/canvas/test/request_throttle.yml \
  $'up_front_cost_by_path_regex:\n  "/api/v1/courses/": 350\n' >/dev/null

# Generate credentials.test.yml with the example RSA key + oct + RSA JWK service keys
python3 - <<PY
import base64
from pathlib import Path

# Reuse the real 2048-bit dev RSA key from config/vault_contents.yml.example
vc = Path("$REPO/config/vault_contents.yml.example").read_text()
import re
priv = re.search(r"private_key:\s*(\S+)", vc).group(1)
enc = re.search(r"encryption_public_key:\s*(\S+)", vc).group(1)

# Derive RSA JWK n/e from private_key via ruby in canvas-test-server-$SLOT
import subprocess
jwk_json = subprocess.check_output([
    "docker", "exec", "canvas-test-server-$SLOT", "ruby", "-ropenssl", "-rbase64", "-rjson", "-e",
    f'k = OpenSSL::PKey::RSA.new(Base64.decode64("{priv}")); '
    'n = Base64.urlsafe_encode64(k.n.to_s(2), padding: false); '
    'e = Base64.urlsafe_encode64(k.e.to_s(2), padding: false); '
    'puts JSON.generate({n: n, e: e})'
], text=True).strip()
import json
jwk = json.loads(jwk_json)

creds = f"""release_notes_creds:
  aws_access_key_id: whatever
  aws_secret_access_key: secret123
inst_access_signature:
  private_key: {priv}
  encryption_public_key: {enc}
  service_keys:
    new-quizzes/main:
      issuer: "quiz-api.instructure.com"
      secret: astringthatisactually32byteslong
      key_type: oct
    svc-rsa/1:
      issuer: "rsa-svc.instructure.com"
      key_type: RSA
      n: "{jwk['n']}"
      e: "{jwk['e']}"
"""
Path("$CFG_DIR/credentials.test.yml").write_text(creds)

consul = """test:
  host: $CONSUL_CTR
  port: 8500
  ssl: false
  environment: test
  service: canvas
"""
Path("$CFG_DIR/consul.yml").write_text(consul)
PY

SLOT_ENV="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
MOUNTS="-v $CFG_DIR/consul.yml:/usr/src/app/config/consul.yml:ro -v $CFG_DIR/credentials.test.yml:/usr/src/app/config/credentials.test.yml:ro"

cd "$REPO"
CANVAS_TEST_SERVER_NAME="$RAILS_CTR" \
CANVAS_TEST_SERVER_ARGS="$SLOT_ENV -e USE_OPTIMIZED_JS=true $MOUNTS -v $REPO/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log" \
  rust/scripts/rails-test-server.sh

CANVAS_RUST_SERVER_NAME="$RUST_CTR" \
CANVAS_RUST_UPSTREAM="http://$RAILS_CTR:3000" \
CANVAS_RUST_SERVER_ARGS="$SLOT_ENV -e USE_OPTIMIZED_JS=true $MOUNTS" \
CANVAS_RUST_BIN="$BIN" \
  rust/scripts/rust-test-server.sh

export CANVAS_TEST_SERVER_NAME="$RAILS_CTR"
export CANVAS_RUST_SERVER_NAME="$RUST_CTR"
export CANVAS_CONSUL_NAME="$CONSUL_CTR"

rc=0
echo "=== Running InstAccess Gate 1 ==="
python3 "$SCRIPT_DIR/inst_access_diff.py" "$SLOT" || rc=1
echo "=== Running Consul Gate 1 ==="
python3 "$SCRIPT_DIR/consul_diff.py" "$SLOT" || rc=1
exit "$rc"
