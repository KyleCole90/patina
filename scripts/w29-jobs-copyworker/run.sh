#!/usr/bin/env bash
set -euo pipefail
d=$(cd "$(dirname "$0")" && pwd)
root=/home/kyle/dev/canvas-lms
cd "$root"

SLOT=${SLOT:-3}
export SLOT SLOTS=$SLOT
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w29-jobs-copyworker/x86_64-unknown-linux-musl/gate/canvas-server}
export CANVAS_RUST_SERVER_ARGS="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT -e USE_OPTIMIZED_JS=true -v $root/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v $d/outgoing_mail.yml:/usr/src/app/config/outgoing_mail.yml:ro"
export CANVAS_TEST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS -v /usr/src/app/log"

NET=w29-copyworker-fakes-$SLOT
FAKE=w29-copyworker-http-$SLOT
SMTP=w29-copyworker-smtp-$SLOT
MAIL_DIR=${MAIL_DIR:-/scratch/wave29/tail-fixes/mail}

cleanup() {
  docker rm -f "$FAKE" "$SMTP" >/dev/null 2>&1 || true
  docker network disconnect "$NET" "$CANVAS_TEST_SERVER_NAME" >/dev/null 2>&1 || true
  docker network disconnect "$NET" "$CANVAS_RUST_SERVER_NAME" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
}
trap cleanup EXIT

# Isolated internal TEST-NET-3 network (no outbound internet, outside CanvasHttp blocked ranges)
docker network inspect "$NET" >/dev/null 2>&1 || \
  docker network create --internal --subnet 203.0.113.0/24 "$NET" >/dev/null
docker rm -f "$FAKE" >/dev/null 2>&1 || true
docker run -d --name "$FAKE" --network "$NET" --network-alias files.fake.test \
  -v "$d/fake_http.py:/fake_http.py:ro" python:3-alpine \
  python3 -u /fake_http.py 80 >/dev/null
mkdir -p "$MAIL_DIR" && chmod 777 "$MAIL_DIR"
docker rm -f "$SMTP" >/dev/null 2>&1 || true
docker run -d --name "$SMTP" --network "$NET" --network-alias smtp.fake.test \
  -v "$d/fake_smtp.py:/fake_smtp.py:ro" -v "$MAIL_DIR:/mail" python:3-alpine \
  python3 -u /fake_smtp.py 1025 /mail >/dev/null

git -C "$root" checkout rust-port -- rust/scripts
rust/scripts/rails-test-server.sh --stop
rust/scripts/rails-test-server.sh
rust/scripts/rust-test-server.sh

docker network connect "$NET" "$CANVAS_TEST_SERVER_NAME"
docker network connect "$NET" "$CANVAS_RUST_SERVER_NAME"

ip() { docker inspect -f '{{(index .NetworkSettings.Networks "canvas-lms_default").IPAddress}}' "$1"; }
RUST_IP=$(ip "$CANVAS_RUST_SERVER_NAME")

python3 -B "$d/gate1.py" canvas_test_$SLOT $((SLOT + 1)) "$CANVAS_TEST_SERVER_NAME" "http://${RUST_IP}:3000" "$root/tmp/files/test$((SLOT + 1))" "$MAIL_DIR"
