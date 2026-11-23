#!/usr/bin/env bash
# Runs Gate 1 HTTP parity for route group `audit` on slot $SLOT (default 2).
# Seeds canvas_test_$SLOT via setup.rb, starts Rails & Rust test servers,
# runs http_diff.py, and prints the Rust server log breakdown.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-2}
OUT=${OUT:-tmp/audit-gate1}
mkdir -p "$OUT"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

rails_url=$(rust/scripts/rails-test-server.sh | tail -1 | cut -d= -f2)
rust_url=$(rust/scripts/rust-test-server.sh | tail -1 | cut -d= -f2)

# Clean slot DB audit tables & seed a fresh world using rails runner inside the test server container
docker exec -e DISABLE_SPRING=1 "$CANVAS_TEST_SERVER_NAME" \
  bundle exec rails runner rust/scripts/audit/setup.rb \
  | tail -n 1 > "$OUT/setup.json"

python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print("seeded:", list(d["ids"].keys()))' "$OUT/setup.json"

# Run http_diff.py from inside a container on the compose network so both servers resolve
docker run --rm --network "$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')" \
  -v "$PWD:/work:ro" -w /work python:3-slim \
  python3 rust/scripts/audit/http_diff.py "$rails_url" "$rust_url" "$OUT/setup.json"
