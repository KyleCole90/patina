#!/usr/bin/env bash
# Wave 11 Target 3 Gate 1: accounts#settings (announcements, alerts, custom ToS),
# AlertsController, and web AccountNotificationsController parity diff.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$slot"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$slot:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-tmp/w11ua/canvas-server}
rails_url=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_url#CANVAS_EXTERNAL_SERVER=}
rust_url=$(rust/scripts/rust-test-server.sh | tail -1); rust_url=${rust_url#CANVAS_EXTERNAL_SERVER=}
setup=/tmp/w11ua-t3-setup-$slot.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/users-accounts/w12_acct_tz_setup.rb" 2>&1 | grep '^{' | tail -1 >"$setup"
docker exec -i canvas-lms-web-1 python3 /usr/src/app/rust/scripts/users-accounts/w12_acct_tz_diff.py "$rails_url" "$rust_url" - <"$setup"
