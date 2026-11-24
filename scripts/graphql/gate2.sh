#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-2}"
BIN="${CANVAS_RUST_BIN:-tmp/canvas-server-graphql-final}"
OUT="${OUT:-tmp/graphql-gate2}"
MODES="${MODES:-rust}"
mkdir -p "${OUT}"

# Record start timestamp for Gate 3 served="rust" log parsing
SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "GATE2_SINCE=${SINCE}" > "${OUT}/since.txt"
echo "Gate 2 (${MODES}) starting at ${SINCE} with bin=${BIN} on slot=${SLOT}"

# Check-suite spec files covering all 29 ported GraphQL operations across
# modules (teacher/student/actions/items/blueprint), discussions, gradebook, and speedgrader
mapfile -t ARGS < <(rust/scripts/suite-args.sh \
  spec/selenium/context_modules_v2/teachers/blueprint_modules_spec.rb \
  spec/selenium/context_modules_v2/teachers/course_modules2_add_module_items_spec.rb \
  spec/selenium/context_modules_v2/teachers/course_modules2_module_action_teacher_spec.rb \
  spec/selenium/context_modules_v2/teachers/course_modules2_items_teacher_spec.rb \
  spec/selenium/context_modules_v2/students/course_modules2_student_spec.rb \
  spec/selenium/discussions/discussions_new_page_spec.rb \
  spec/selenium/grades/enhanced_srgb/srgb_grading_spec.rb \
  spec/selenium/grades/speedgrader/speedgrader_discussion_submissions_spec.rb)

SLOT="${SLOT}" CANVAS_RUST_BIN="${BIN}" OUT="${OUT}" \
  rust/scripts/both-modes.sh --only "${MODES}" "${ARGS[@]}"

echo "=== Gate 3: Rust server served breakdown for /api/graphql since ${SINCE} ==="
docker logs --since "${SINCE}" "canvas-rust-test-server-${SLOT}" > "${OUT}/rust-server.log" 2>&1
python3 rust/scripts/graphql/parse_ops.py "${OUT}/rust-server.log" --since "${SINCE}"

echo "=== Top fallback reasons on /api/graphql since ${SINCE} ==="
sed -r 's/\x1b\[[0-9;]*m//g' "${OUT}/rust-server.log" \
  | grep -E 'fallback=' \
  | grep -E 'path="/api/graphql"' \
  | sed -E 's/.*fallback="([^"]+)".*/\1/' \
  | sort | uniq -c | sort -nr | head -n 30
