#!/usr/bin/env bash
# Run with SLOT=12 CANVAS_RUST_BIN=... ./diigo.sh
set -euo pipefail
cd "$(dirname "$0")"
slot=${SLOT:?set SLOT}
[[ $slot =~ ^[1-9][0-9]*$ && $slot != 8 ]]
fake=canvas-diigo-fake-$slot
dir=$(mktemp -d)
cleanup() {
  docker rm -f "$fake" "canvas-test-server-$slot" "canvas-rust-test-server-$slot" >/dev/null 2>&1 || true
  rm -rf "$dir"
}
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=www.diigo.com -addext 'subjectAltName=DNS:www.diigo.com' -addext 'basicConstraints=critical,CA:FALSE' \
  -keyout "$dir/key.pem" -out "$dir/cert.pem" 2>/dev/null
docker run --rm -d --name "$fake" --network canvas-lms_default -v "$dir:/fake:ro" -v "$PWD/diigo.py:/stub.py:ro" python:3-alpine python /stub.py >/dev/null
trap cleanup EXIT
docker rm -f "canvas-test-server-$slot" "canvas-rust-test-server-$slot" >/dev/null 2>&1 || true
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$fake")
printf '127.0.0.1 localhost\n%s www.diigo.com\nfd00::1 www.diigo.com\n' "$ip" >"$dir/hosts"
export FAKE_HOST=www.diigo.com FAKE_IP=$ip
export SERVICE_ARGS="-v $dir/hosts:/etc/hosts:ro -v $dir/cert.pem:/tmp/diigo.pem:ro -e SSL_CERT_FILE=/tmp/diigo.pem"
EXTRA_SEED=diigo.rb bash run.sh bookmarks
docker logs "$fake"
