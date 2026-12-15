#!/usr/bin/env bash
# Run once per slot, before starting either server. Pass stdout to both
# CANVAS_TEST_SERVER_ARGS and CANVAS_RUST_SERVER_ARGS. Stop with --stop.
set -euo pipefail
slot=${SLOT:?set SLOT}
[[ $slot =~ ^[1-9][0-9]*$ && $slot != 8 ]]
name=canvas-drive-fake-$slot
dir=/scratch/wave26/drive-fake-$slot
if [[ ${1:-} == --stop ]]; then
  docker rm -f "$name" >/dev/null
  rm -f "$dir"/{cert.pem,key.pem,hosts}
  rmdir "$dir"
  exit
fi
hosts=(oauth2.googleapis.com www.googleapis.com accounts.google.com)
mkdir -p -m 700 "$dir"
openssl req -x509 -newkey rsa:2048 -nodes -days 3 -subj /CN=*.googleapis.com \
  -addext "basicConstraints=critical,CA:FALSE" \
  -addext 'subjectAltName=DNS:*.googleapis.com,DNS:accounts.google.com' \
  -keyout "$dir/key.pem" -out "$dir/cert.pem" 2>/dev/null
docker run --rm -d --name "$name" --network canvas-lms_default -u 0 \
  -v "$dir:/fake:ro" -v "$(realpath "$(dirname "$0")/google_drive.py"):/drive.py:ro" \
  --entrypoint python3 canvas-lms-web /drive.py >/dev/null
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$name")
printf '127.0.0.1 localhost\n%s %s\n' "$ip" "${hosts[*]}" >"$dir/hosts"
echo "-v $dir/hosts:/etc/hosts:ro -v $dir/cert.pem:/tmp/drive.pem:ro -e SSL_CERT_FILE=/tmp/drive.pem"
