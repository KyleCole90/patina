#!/usr/bin/env bash
# Gate the provider callbacks or administrator downloads against slot-local
# endpoints. Invoke from the worker checkout with SLOT and CANVAS_RUST_BIN.
set -euo pipefail
d=$(cd "$(dirname "$0")" && pwd)
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
: "${SLOT:?Set SLOT to your own worker slot}"
export SLOTS="$SLOT" AUTH_NET="w26-providers-$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
case "$1" in
  metadata) export EXTRA_SEED=metadata.rb ;;
  oauth_providers) export EXTRA_SEED=oauth.rb ;;
  *) echo 'expected metadata or oauth_providers' >&2; exit 2 ;;
esac
# CanvasHttp rejects RFC1918 networks. Keep the test range internal.
prefix="198.19.$SLOT"
docker network create --internal --subnet="$prefix.0/24" "$AUTH_NET" >/dev/null
tmp=$(mktemp -d)
cleanup() {
  rust/scripts/rails-test-server.sh --stop
  if [[ ${RAILS_ONLY:-0} != 1 ]]; then rust/scripts/rust-test-server.sh --stop; fi
  docker rm -f "$AUTH_NET-meta" "$AUTH_NET-oauth" >/dev/null 2>&1 || true
  docker network rm "$AUTH_NET" >/dev/null
  rm -rf "$tmp"
}
trap cleanup EXIT
rust/scripts/rails-test-server.sh --stop
docker run -d --name "$AUTH_NET-meta" --network "$AUTH_NET" --network-alias w26-metadata --ip "$prefix.11" \
  -v "$d/metadata.py:/metadata.py:ro" python:3-alpine python /metadata.py >/dev/null
# The shared seed also downloads Google keys. Keep all provider names
# inside the slot and trust a short-lived test CA only in its containers.
export PYTHONPATH="$d"
names=$(python3 -B -c 'from oauth_fake import HOSTS;print(",".join("DNS:"+v for v in HOSTS))')
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$tmp/ca.key" -out "$tmp/ca.pem" -subj /CN=auth-test-ca -days 1 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -keyout "$tmp/key.pem" -out "$tmp/leaf.csr" -subj /CN=oauth-fixture 2>/dev/null
openssl x509 -req -CA "$tmp/ca.pem" -CAkey "$tmp/ca.key" -CAcreateserial -in "$tmp/leaf.csr" -out "$tmp/cert.pem" -days 1 \
  -extfile <(printf 'subjectAltName=%s\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' "$names")
python3 -B - "$tmp" "$prefix" <<'PY' >"$tmp/oauth.yml"
import sys
from oauth_fake import HOSTS
print("services:\n  web:\n    environment:\n      SSL_CERT_FILE: /tmp/oauth-ca.pem\n    volumes:")
print(f'      - "{sys.argv[1]}/ca.pem:/tmp/oauth-ca.pem:ro"\n    extra_hosts:')
for host in HOSTS:
    print(f'      - "{host}:{sys.argv[2]}.12"')
PY
docker run -d --name "$AUTH_NET-oauth" --network "$AUTH_NET" --ip "$prefix.12" \
  -v "$d/oauth_fake.py:/fake.py:ro" -v "$tmp/cert.pem:/cert.pem:ro" -v "$tmp/key.pem:/key.pem:ro" python:3-alpine python /fake.py >/dev/null
export COMPOSE_FILE="${COMPOSE_FILE:-$PWD/docker-compose.yml:$PWD/docker-compose.override.yml}:$tmp/oauth.yml"
bash "$d/run.sh" "$1"
