#!/usr/bin/env bash
# Wave 12 Gate 1: users#new redirects, with the identity flag on and off.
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
for combo in "1 all" "0 all" "1 none"; do
  set -- $combo
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" -e W12_IDENTITY=$1 -e W12_SELF_REG=$2 \
    canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/users-accounts/w12_register_setup.rb" 2>&1 | grep '^{' | tail -1 \
    | python3 -c "import json,sys; d=json.load(sys.stdin); d['label']='identity=$1 self_reg=$2'; print(json.dumps(d))" >/tmp/w12ua-reg-setup.json
  docker exec -i canvas-lms-web-1 python3 /usr/src/app/rust/scripts/users-accounts/w12_register_diff.py "$rails_url" "$rust_url" - </tmp/w12ua-reg-setup.json
done
