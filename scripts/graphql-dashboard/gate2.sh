#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-3}"
BIN="${CANVAS_RUST_BIN:-tmp/canvas-server-graphql-dashboard}"
OUT="${OUT:-tmp/graphql-dashboard-gate2}"
MODES="${MODES:-external rust}"
mkdir -p "${OUT}"

SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "GATE2_SINCE=${SINCE}" > "${OUT}/since.txt"
echo "Gate 2 (${MODES}) starting at ${SINCE} with bin=${BIN} on slot=${SLOT}"

mapfile -t ARGS < <(rust/scripts/suite-args.sh \
  spec/selenium/widget_dashboard/student_experience/dashboard_course_work_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_observer_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_announcements_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_people_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_group_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_section_spec.rb \
  spec/selenium/widget_dashboard/student_experience/widget_customization_spec.rb \
  spec/selenium/conversations/conversations_message_sending_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_course_grade_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_enrollment_state_spec.rb \
  spec/selenium/conversations/conversations_spec.rb \
  spec/selenium/widget_dashboard/student_experience/course_tab_spec.rb \
  spec/selenium/conversations/conversations_replying_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_todo_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_toggle_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_recent_grades_spec.rb \
  spec/selenium/conversations/conversations_search_and_select_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_inbox_spec.rb \
  spec/selenium/widget_dashboard/educator_experience/educator_announcement_creation_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_progress_spec.rb \
  spec/selenium/educator_dashboard/dashboard_routing_spec.rb \
  spec/selenium/conversations/conversations_submission_comments_spec.rb \
  spec/selenium/widget_dashboard/educator_experience/educator_dashboard_spec.rb \
  spec/selenium/admin/new_user_search_spec.rb)

SLOT="${SLOT}" CANVAS_RUST_BIN="${BIN}" OUT="${OUT}" \
  rust/scripts/both-modes.sh --only "${MODES}" "${ARGS[@]}"

if [[ " ${MODES} " == *" rust "* ]]; then
  echo "=== Gate 3: Rust server served breakdown for /api/graphql since ${SINCE} ==="
  docker logs --since "${SINCE}" "canvas-rust-test-server-${SLOT}" > "${OUT}/rust-server.log" 2>&1
  sed -r 's/\x1b\[[0-9;]*m//g' "${OUT}/rust-server.log" \
    | grep -E 'served=.*path="/api/graphql"' \
    | awk '{
        served=""; op="";
        for (i=1; i<=NF; i++) {
          if ($i ~ /^served=/) served=$i;
          if ($i ~ /^operationName=/) op=$i;
        }
        print served, op;
      }' \
    | sort | uniq -c | sort -nr

  echo "=== Top fallback reasons on /api/graphql since ${SINCE} ==="
  sed -r 's/\x1b\[[0-9;]*m//g' "${OUT}/rust-server.log" \
    | grep -E 'fallback=.*path="/api/graphql"' \
    | sed -E 's/.*fallback="([^"]+)".*/\1/' \
    | sort | uniq -c | sort -nr | head -n 30 || true
fi
