#!/usr/bin/env bash
# Gate 2: run the 11 primary `discussions` check-suite files (380 examples from
# rust/oracle/check-suite.txt) in `external` and `rust` modes on SLOT (default 10),
# 1 spec process at a time.
set -uo pipefail
cd "$(dirname "$0")/../../.."

SLOT=${SLOT:-10}
OUT=${OUT:-tmp/gate2-discussions}
mkdir -p "$OUT"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

server=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
rust_server=$(rust/scripts/rust-test-server.sh | tail -1) || exit 1

chrome="canvas-selenium-$SLOT"
# shellcheck disable=SC2206
slot_args=($slot_env $mounts -e "SELENIUM_URL=http://$chrome:4444/wd/hub"
  -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro")

FILES=(
  spec/apis/v1/announcements_api_spec.rb
  spec/apis/v1/external_feeds_api_spec.rb
  spec/apis/v1/discussion_topic_users_controller_spec.rb
  spec/apis/v1/discussion_topics_api_spec.rb
  spec/selenium/a11y_and_i18n/high_contrast_spec.rb
  spec/selenium/admin/duplications/discussion_duplications_spec.rb
  spec/selenium/announcements/announcement_permission_spec.rb
  spec/selenium/announcements/announcements_index_v2_spec.rb
  spec/selenium/discussions/discussion_index_menu_tools_spec.rb
  spec/selenium/discussions/discussions_index_page_student_v2_spec.rb
  spec/selenium/discussions/discussions_index_page_teacher_v2_spec.rb
)

MODES=${MODES:-"external rust"}

for f in "${FILES[@]}"; do
  mapfile -t examples < <(grep "^${f}\[" rust/oracle/check-suite.txt)
  base=$(basename "$f" .rb)
  for mode in $MODES; do
    env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
    [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
    [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
    log="$OUT/$mode-$base.log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "${examples[@]}" >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
