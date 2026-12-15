#!/bin/bash
set -euo pipefail
d=$(cd "$(dirname "$0")" && pwd)
root=$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/..
cd "$root"
export SLOT=5 SLOTS=5 REQUIRE_RUST=1
# Keep the shared slot database stable throughout the restore/diff cycle.
exec 9>/tmp/canvas-files-services-5.lock
flock 9
export CANVAS_TEST_SERVER_NAME=canvas-test-server-5 CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-5
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-5:3000
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w26-files-services/x86_64-unknown-linux-musl/gate/canvas-server}
creds="$d/credentials.yml"
if [[ -n ${LINKED:-} ]]; then
  creds=$(mktemp)
  trap 'rm -f "$creds"' EXIT
  sed 's/fake-instfs-5/instfs-service-5/g' "$d/credentials.yml" >"$creds"
  echo 'inst_access_signature:' >>"$creds"
  sed -nE 's/^ +((private_key|encryption_public_key): .*)/  \1/p' config/vault_contents.yml.example >>"$creds"
  chmod 644 "$creds"
fi
export CANVAS_RUST_SERVER_ARGS="-e PARALLEL_INDEX=6 -e CANVAS_DATABASE_TEST=canvas_test_5 -e USE_OPTIMIZED_JS=true -v $root/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v $creds:/usr/src/app/config/credentials.test.yml:ro -e AWS_ENDPOINT_URL_BEDROCK_RUNTIME=http://fake-bedrock-5:8080"
if [[ -n ${S3:-} ]]; then
  CANVAS_RUST_SERVER_ARGS="${CANVAS_RUST_SERVER_ARGS/$root\/rust\/config\/file_store.yml/$d\/store.yml} -v $d/s3.yml:/usr/src/app/config/amazon_s3.yml:ro"
fi
export CANVAS_TEST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS -v /usr/src/app/log"
rust/scripts/rails-test-server.sh --stop
rust/scripts/rails-test-server.sh
rust/scripts/rust-test-server.sh
if [[ -n ${LINKED:-} ]]; then
  # Metadata goes through CanvasHttp. Attach the two clients and the fake
  # to the isolated TEST-NET-2 fixture network for this case.
  docker network connect w26-instfs-5 "$CANVAS_TEST_SERVER_NAME"
  docker network connect w26-instfs-5 "$CANVAS_RUST_SERVER_NAME"
fi
ip() { docker inspect -f '{{(index .NetworkSettings.Networks "canvas-lms_default").IPAddress}}' "$1"; }
seed=/tmp/files-services-5.json
docker exec -i -e LINKED="${LINKED:-}" -e DISABLE_SPRING=1 "$CANVAS_TEST_SERVER_NAME" bundle exec rails runner - <"$d/seed.rb" | grep '^{' | tail -1 > "$seed"
export CASES="$d/cases.py"
python3 -B "$d/../w22-files/gate1.py" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" canvas_test_5 "$seed"
python3 -B "$d/claims.py" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" canvas_test_5 "$seed"
