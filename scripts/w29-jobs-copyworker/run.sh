#!/usr/bin/env bash
set -euo pipefail
d=$(cd "$(dirname "$0")" && pwd)
root=/home/kyle/dev/canvas-lms
cd "$root"

export SLOT=3 SLOTS=3
export CANVAS_TEST_SERVER_NAME=canvas-test-server-3
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-3
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-3:3000
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w29-jobs-copyworker/x86_64-unknown-linux-musl/gate/canvas-server}
export CANVAS_RUST_SERVER_ARGS="-e PARALLEL_INDEX=4 -e CANVAS_DATABASE_TEST=canvas_test_3 -e USE_OPTIMIZED_JS=true -v $root/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_TEST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS -v /usr/src/app/log"

NET=w29-copyworker-fakes-3
FAKE=w29-copyworker-http-3

cleanup() {
  docker rm -f "$FAKE" >/dev/null 2>&1 || true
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

git -C "$root" checkout rust-port -- rust/scripts
rust/scripts/rails-test-server.sh --stop
rust/scripts/rails-test-server.sh
rust/scripts/rust-test-server.sh

docker network connect "$NET" "$CANVAS_TEST_SERVER_NAME"
docker network connect "$NET" "$CANVAS_RUST_SERVER_NAME"

ip() { docker inspect -f '{{(index .NetworkSettings.Networks "canvas-lms_default").IPAddress}}' "$1"; }
RUST_IP=$(ip "$CANVAS_RUST_SERVER_NAME")

python3 -B "$d/gate1.py" canvas_test_3 4 "$CANVAS_TEST_SERVER_NAME" "http://${RUST_IP}:3000" "$root/tmp/files/test4"
