#!/usr/bin/env bash
# Wave 12 Gate 1: users#update avatar and event. Fresh setup per side.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$slot"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$slot:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rails_url=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_url#CANVAS_EXTERNAL_SERVER=}
rust_url=$(rust/scripts/rust-test-server.sh | tail -1); rust_url=${rust_url#CANVAS_EXTERNAL_SERVER=}
d=rust/scripts/users-accounts
for side in rails rust; do
  url=rails_url; [[ $side == rust ]] && url=rust_url
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" \
    canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/w12_userupd_setup.rb" 2>&1 | grep '^{' | tail -1 >/tmp/w12ua-uu-setup.json
  docker exec -i canvas-lms-web-1 bash -c "cat >/tmp/w12ua-uu-setup.json && python3 /usr/src/app/$d/w12_userupd_diff.py ${!url} /tmp/w12ua-uu-setup.json" </tmp/w12ua-uu-setup.json >/tmp/w12ua-uu-$side.json
done
python3 - <<'PY'
import json
a, b = json.load(open("/tmp/w12ua-uu-rails.json")), json.load(open("/tmp/w12ua-uu-rust.json"))
same = 0
for x, y in zip(a, b):
    ok = x == y; same += ok
    print(("SAME " if ok else "DIFF ") + f"{x['case']}: {x['result'][0]}" + ("" if ok else f"\n  rails={x}\n  rust ={y}"))
print(f"{same}/{len(a)} identical")
PY
