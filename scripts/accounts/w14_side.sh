#!/usr/bin/env bash
# Shared runner for wave 14 fresh-setup-per-side parity gates.
# Usage: w14_side.sh <name>  (uses w14_<name>_setup.rb, _diff.py, _dump.rb)
# For each side: run setup, send the requests, dump DB rows; then diff.
set -euo pipefail
cd "$(dirname "$0")/../../.."
name=$1; slot=${SLOT:-9}; d=rust/scripts/accounts
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$slot"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$slot:3000"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w14-accounts/canvas-server}
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rails_url=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_url#CANVAS_EXTERNAL_SERVER=}
rust_url=$(rust/scripts/rust-test-server.sh | tail -1); rust_url=${rust_url#CANVAS_EXTERNAL_SERVER=}
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 | grep -E '^[[{]' | tail -1; }
tmp=/tmp/w14ac-$name-$slot; mkdir -p $tmp
for side in rails rust; do
  url=$rails_url; [[ $side == rust ]] && { url=$rust_url; since=$(date -u +%Y-%m-%dT%H:%M:%SZ); }
  runner $d/w14_${name}_setup.rb >$tmp/setup.json
  docker cp $tmp/setup.json canvas-lms-web-1:/tmp/w14ac-$name-setup.json
  docker exec canvas-lms-web-1 python3 /usr/src/app/$d/w14_${name}_diff.py "$url" /tmp/w14ac-$name-setup.json >$tmp/$side.json
  if [[ -f $d/w14_${name}_dump.rb ]]; then runner $d/w14_${name}_dump.rb >$tmp/$side.db.json; else echo null >$tmp/$side.db.json; fi
done
echo "rust fallbacks during the rust side:"
docker logs --since "$since" "$CANVAS_RUST_SERVER_NAME" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -o 'fallback="[^"]*" method=[A-Z]* path="[^"]*"' | sed -E 's/[0-9]{2,}/:id/g' | sort | uniq -c
python3 - "$tmp" <<'PY'
import json, sys
t = sys.argv[1]
a = json.load(open(f"{t}/rails.json")) + [["db", json.load(open(f"{t}/rails.db.json"))]]
b = json.load(open(f"{t}/rust.json")) + [["db", json.load(open(f"{t}/rust.db.json"))]]
ok = 0
for (n, x), (_, y) in zip(a, b):
    if x == y: ok += 1; print("SAME", n)
    else: print("DIFF", n, "\n rails:", json.dumps(x)[:2000], "\n rust: ", json.dumps(y)[:2000])
print(f"{ok}/{len(a)} identical")
PY
