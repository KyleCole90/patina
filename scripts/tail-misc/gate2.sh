#!/usr/bin/env bash
# Gate 2 for tail-misc: the check-suite examples of the files that reach
# module/item destroy and quiz completion and score updates, in `external` and
# `rust` modes on SLOT (default 6). ONLY_FILES="a b" overrides the list.
# Runs from the shared checkout; CANVAS_RUST_BIN is relative to it.
set -uo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."

SLOT=${SLOT:-6}
OUT=${OUT:-tmp/gate2-tail-misc}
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
  spec/selenium/context_modules/context_modules_spec.rb
  spec/selenium/master_courses/blueprint_modules_spec.rb
  spec/apis/v1/quizzes/quiz_submissions_api_spec.rb
  spec/apis/v1/quizzes/outstanding_quiz_submissions_spec.rb
  spec/selenium/quizzes/quizzes_student_spec.rb
  spec/selenium/quizzes/quizzes_grading_teacher_spec.rb
  spec/selenium/grades/speedgrader/speedgrader_quiz_submissions_spec.rb
  spec/selenium/context_modules/context_modules_progressions_spec.rb
)

MODES=${MODES:-"external rust"}

[[ -n ${ONLY_FILES:-} ]] && read -ra FILES <<<"$ONLY_FILES"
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
