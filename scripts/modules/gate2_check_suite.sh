#!/usr/bin/env bash
# Gate 2: run the 14 primary `modules` check-suite files (372 examples from
# rust/oracle/check-suite.txt) in `external` and `rust` modes on SLOT (default 12),
# 1 spec process at a time.
set -uo pipefail
cd "$(dirname "$0")/../../.."

SLOT=${SLOT:-12}
OUT=${OUT:-tmp/gate2-modules}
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
  spec/apis/v1/context_modules_api_spec.rb
  spec/apis/v1/context_module_items_api_spec.rb
  spec/apis/v1/conditional_release/rules_api_spec.rb
  spec/apis/v1/conditional_release/stats_api_spec.rb
  spec/selenium/context_modules/context_modules_spec.rb
  spec/selenium/context_modules/context_modules_progressions_spec.rb
  spec/selenium/context_modules/context_modules_estimated_duration_spec.rb
  spec/selenium/context_modules/context_modules_observer_spec.rb
  spec/selenium/context_modules/context_modules_teacher_regressions_spec.rb
  spec/selenium/context_modules/context_modules_teacher_edit_dialog_spec.rb
  spec/selenium/master_courses/blueprint_modules_spec.rb
  spec/selenium/differentiated_assignments/da_modules_spec.rb
  spec/selenium/context_modules/performance_update/context_modules_spec.rb
  spec/selenium/context_modules/selective_release/module_selective_release_student_spec.rb
)

MODES=${MODES:-"external rust"}

for f in "${FILES[@]}"; do
  mapfile -t examples < <(grep "^${f}\[" rust/oracle/check-suite.txt)
  base=$(echo "$f" | tr '/' '_')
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
