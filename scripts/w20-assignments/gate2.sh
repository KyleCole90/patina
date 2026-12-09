#!/usr/bin/env bash
# Gate 2 for w20 assignments: the check-suite examples (rust/oracle/check-suite.txt)
# of the spec files that hit the routes this wave touched, in `external` and `rust`
# modes on SLOT, one spec process at a time. Run from the shared checkout with
# a relative CANVAS_RUST_BIN. FILES=... overrides the list.
set -uo pipefail
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."

SLOT=${SLOT:-6}
OUT=${OUT:-tmp/gate2-w20-assignments}
mkdir -p "$OUT"

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

chrome="canvas-selenium-$SLOT"
if ! docker ps --format '{{.Names}}' | grep -qx "$chrome"; then
  network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
  docker run -d --rm --init --name "$chrome" --network "$network" --shm-size 2g \
    selenium/standalone-chromium:145.0 >/dev/null || exit 1
fi
server=$(rust/scripts/rails-test-server.sh | tail -1) || exit 1
rust_server=$(rust/scripts/rust-test-server.sh | tail -1) || exit 1
# shellcheck disable=SC2206
slot_args=($slot_env $mounts -e "SELENIUM_URL=http://$chrome:4444/wd/hub"
  -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro")

# shellcheck disable=SC2206
FILES=(${FILES:-
  spec/apis/v1/assignment_overrides_spec.rb
  spec/selenium/syllabus/syllabus_teacher_spec.rb
  spec/selenium/syllabus/syllabus_features_spec.rb
  spec/selenium/assignments/assignments_spec.rb
  spec/selenium/assignments/assignment_edit_spec.rb
  spec/selenium/assignments/assignments_show_assign_to_spec.rb
  spec/selenium/assignments/assignments_student_spec.rb
  spec/selenium/assignments/assignments_submissions_student_spec.rb
  spec/selenium/assignments/assignments_create_edit_no_tray_assign_to_spec.rb
  spec/selenium/assignments/assignments_peer_review_override_dates_spec.rb
  spec/selenium/assignments/assignments_grading_type_spec.rb
  spec/selenium/quizzes/quizzes_show_assign_to_spec.rb
  spec/selenium/context_modules/selective_release/module_selective_release_item_assign_to_spec.rb
})

MODES=${MODES:-"external rust"}

for f in "${FILES[@]}"; do
  mapfile -t examples < <(grep "^${f}\[" rust/oracle/check-suite.txt)
  [[ ${#examples[@]} -eq 0 ]] && examples=("$f")
  base=$(echo "$f" | tr '/' '_')
  for mode in $MODES; do
    env_args=(-e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true "${slot_args[@]}")
    [[ $mode == external ]] && env_args+=(-e "$server" --env-from-file rust/config/test-mode.env)
    [[ $mode == rust ]] && env_args+=(-e "$rust_server" --env-from-file rust/config/test-mode.env)
    log="$OUT/$mode-$base.log"
    start=$(date +%s)
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "${examples[@]}" </dev/null >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
