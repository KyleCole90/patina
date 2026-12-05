#!/usr/bin/env bash
# Gate 2 for pilot-format: the check-suite examples (rust/oracle/check-suite.txt)
# of spec files that reach the controllers whose format-suffix handling changed, in `external` and `rust`
# modes on SLOT, one spec process at a time. Run from the shared checkout with
# a relative CANVAS_RUST_BIN. FILES=... overrides the list.
set -uo pipefail
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."

SLOT=${SLOT:-10}
OUT=${OUT:-tmp/gate2-pilot-opus}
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
  spec/selenium/assignments/assignments_spec.rb
  spec/selenium/assignments/assignments_peer_reviews_spec.rb
  spec/selenium/assignments/assignments_rubrics_spec.rb
  spec/selenium/courses/course_sections_spec.rb
  spec/selenium/courses/course_statistics_spec.rb
  spec/selenium/courses/courses_spec.rb
  spec/selenium/discussions/discussion_topic_show_spec.rb
  spec/selenium/announcements/announcements_teacher_spec.rb
  spec/selenium/context_modules/context_modules_spec.rb
  spec/selenium/grades/gradebook/gradebook_uploads_spec.rb
  spec/selenium/grades/gradebook_history/gradebook_history_spec.rb
  spec/selenium/grades/student_grades_page/student_grades_page_spec.rb
  spec/selenium/groups/groups_pages_teacher_spec.rb
  spec/selenium/outcomes/user_outcome_results_spec.rb
  spec/selenium/outcomes/outcome_spec.rb
  spec/selenium/quizzes/quizzes_question_banks_spec.rb
  spec/selenium/quizzes/quizzes_student_spec.rb
  spec/selenium/quizzes/quizzes_stats_spec.rb
  spec/selenium/quizzes/quizzes_log_auditing_spec.rb
  spec/selenium/quizzes/quizzes_one_question_at_a_time_spec.rb
  spec/selenium/admin/account_admin_terms_spec.rb
  spec/selenium/course_wiki_pages/course_wiki_page_teacher_spec.rb
})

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
    docker compose run --rm -T "${env_args[@]}" web bin/rspec "${examples[@]}" </dev/null >"$log" 2>&1
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1)
    echo "$mode $f $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
