#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-5}"
BIN="${CANVAS_RUST_BIN:-tmp/canvas-server-graphql-inbox-outcomes}"
OUT="${OUT:-tmp/gio-gate2}"
MODES="${MODES:-external rust}"
mkdir -p "${OUT}"

SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "GATE2_SINCE=${SINCE}" > "${OUT}/since.txt"
echo "Gate 2 (${MODES}) starting at ${SINCE} with bin=${BIN} on slot=${SLOT}"

mapfile -t ARGS < <(rust/scripts/suite-args.sh \
  spec/selenium/conversations/conversations_message_sending_spec.rb \
  spec/selenium/conversations/conversations_spec.rb \
  spec/selenium/conversations/conversations_replying_spec.rb \
  spec/selenium/conversations/conversations_search_and_select_spec.rb \
  spec/selenium/conversations/conversations_submission_comments_spec.rb \
  spec/selenium/outcomes/outcome_spec.rb \
  spec/selenium/outcomes/sub_account_outcomes_spec.rb \
  spec/selenium/outcomes/account_admin_state_outcomes_spec.rb \
  spec/selenium/outcomes/outcome_student_spec.rb \
  spec/selenium/grades/gradebook/improved_learning_mastery_gradebook_spec.rb \
  spec/selenium/rubrics/rubrics_form_spec.rb \
  spec/selenium/rubrics/rubrics_index_spec.rb \
  spec/selenium/rubrics/peer_review_rubrics_spec.rb \
  spec/selenium/widget_dashboard/student_experience/dashboard_inbox_spec.rb \
  spec/selenium/outcomes/account_admin_course_outcomes_spec.rb \
  spec/selenium/outcomes/outcome_teacher_spec.rb \
  spec/selenium/grades/rubric/rubrics_teacher_spec.rb)

SLOT="${SLOT}" CANVAS_RUST_BIN="${BIN}" OUT="${OUT}" \
  rust/scripts/both-modes.sh --only "${MODES}" "${ARGS[@]}"

if [[ " ${MODES} " == *" rust "* ]]; then
  echo "=== Gate 3: Rust server served breakdown for /api/graphql since ${SINCE} ==="
  docker logs --since "${SINCE}" "canvas-rust-test-server-${SLOT}" > "${OUT}/rust-server.log" 2>&1
  python3 rust/scripts/graphql/parse_ops.py "${OUT}/rust-server.log" --since "${SINCE}"

  echo "=== Top fallback reasons on /api/graphql since ${SINCE} ==="
  sed -r 's/\x1b\[[0-9;]*m//g' "${OUT}/rust-server.log" \
    | grep -E 'fallback=' \
    | grep -E 'path="/api/graphql"' \
    | sed -E 's/.*fallback="([^"]+)".*/\1/' \
    | sort | uniq -c | sort -nr | head -n 30 || true
fi
