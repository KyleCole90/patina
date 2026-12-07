#!/usr/bin/env bash
# Gate 2 for w19 time-c: the check-suite examples (rust/oracle/check-suite.txt)
# of the spec files that reach the time zone work, in `external` and `rust`
# modes on SLOT, one spec process at a time. Run from the shared checkout with
# a relative CANVAS_RUST_BIN. FILES=... overrides the list.
set -uo pipefail
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."

SLOT=${SLOT:-10}
OUT=${OUT:-tmp/gate2-time-c}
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
  spec/apis/v1/authentication_audit_api_spec.rb
  spec/apis/v1/course_audit_api_spec.rb
  spec/apis/v1/grade_change_audit_api_spec.rb
  spec/apis/v1/wiki_pages_api_spec.rb
  spec/apis/v1/pages_api_spec.rb
  spec/apis/v1/accounts_api_spec.rb
  spec/apis/v1/users_api_spec.rb
  spec/apis/v1/user_profiles_api_spec.rb
  spec/apis/v1/announcements_api_spec.rb
  spec/apis/v1/discussion_topics_api_spec.rb
  spec/apis/v1/calendar_events_api_spec.rb
  spec/apis/v1/appointment_groups_api_spec.rb
  spec/apis/v1/conferences_api_spec.rb
  spec/apis/v1/assignment_groups_api_spec.rb
  spec/selenium/admin/admin_tools_spec.rb
  spec/selenium/admin/account_admin_settings_spec.rb
  spec/selenium/wiki/wiki_pages_spec.rb
  spec/selenium/groups/groups_pages_student_spec.rb
  spec/selenium/profile/profile_spec.rb
  spec/selenium/a11y_and_i18n/localized-timezone-lists_spec.rb
  spec/selenium/announcements/announcements_student_spec.rb
  spec/selenium/calendar/calendar2_scheduler_student_spec.rb
  spec/selenium/assignments/assignments_student_spec.rb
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
