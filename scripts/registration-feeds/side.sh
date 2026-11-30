#!/usr/bin/env bash
# Shared runner for wave 14 registration-feeds fresh-setup-per-side parity gates.
# Usage: side.sh <name>  (uses <name>_setup.rb, _diff.py, _dump.rb)
# For each side: run setup, send the requests, dump DB rows; then diff.
set -euo pipefail
cd "$(dirname "$0")/../../.."
name=$1; slot=${SLOT:-13}; d=rust/scripts/registration-feeds
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$slot"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$slot:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rails_url=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_url#CANVAS_EXTERNAL_SERVER=}
rust_url=$(rust/scripts/rust-test-server.sh | tail -1); rust_url=${rust_url#CANVAS_EXTERNAL_SERVER=}
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 | grep -E '^[[{]' | tail -1; }
tmp=/tmp/w14rf-$name-$slot; mkdir -p $tmp
for side in rails rust; do
  url=$rails_url; [[ $side == rust ]] && url=$rust_url
  docker exec -e TERMS=${TERMS:-false} -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/${name}_setup.rb" 2>&1 | grep -E "^[[{]" | tail -1 >$tmp/setup.json
  docker cp $tmp/setup.json canvas-lms-web-1:/tmp/w14rf-$name-setup.json
  docker exec canvas-lms-web-1 python3 /usr/src/app/$d/${name}_diff.py "$url" /tmp/w14rf-$name-setup.json >$tmp/$side.json
  if [[ -f $d/${name}_dump.rb ]]; then runner $d/${name}_dump.rb >$tmp/$side.db.json; else echo null >$tmp/$side.db.json; fi
done
python3 - "$tmp" <<'PY'
import json, sys
t = sys.argv[1]
a = json.load(open(f"{t}/rails.json")) + [["db", json.load(open(f"{t}/rails.db.json"))]]
b = json.load(open(f"{t}/rust.json")) + [["db", json.load(open(f"{t}/rust.db.json"))]]
ok = 0
for (n, x), (_, y) in zip(a, b):
    if x == y: ok += 1; print("SAME", n)
    else:
        import difflib
        xs = json.dumps(x, indent=1).replace("\\n", "\n").splitlines(); ys = json.dumps(y, indent=1).replace("\\n", "\n").splitlines()
        print("DIFF", n); print("\n".join(list(difflib.unified_diff(xs, ys, "rails", "rust", n=1, lineterm=""))[:60]))
print(f"{ok}/{len(a)} identical")
PY
