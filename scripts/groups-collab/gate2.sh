#!/usr/bin/env bash
# Gate 2 + Gate 3 for groups-collab on slot 10.
# Runs check-suite examples in both external (Rails-only) and rust modes,
# one spec process at a time, and summarizes served="rust" vs fallbacks.
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-10}
OUT=${OUT:-tmp/groups-collab/both-modes}
mkdir -p "$OUT"
START_UTC=$(date -u +%Y-%m-%dT%H:%M:%SZ)
echo "GATE2_START=$START_UTC"
if [[ $# -eq 0 ]]; then
  FILES=(
    spec/apis/v1/groups_api_spec.rb
    spec/apis/v1/group_categories_api_spec.rb
    spec/apis/v1/collaborations_api_spec.rb
    spec/apis/v1/conferences_api_spec.rb
    spec/selenium/groups/groups_admin_spec.rb
    spec/selenium/groups/groups_student_as_teacher_spec.rb
    spec/selenium/groups/groups_student_spec.rb
    spec/selenium/groups/groups_teacher_spec.rb
    spec/selenium/groups/manage_new_groups_spec.rb
    spec/selenium/collaborations/collaborations_form_student_spec.rb
    spec/selenium/collaborations/collaborations_form_teacher_spec.rb
    spec/selenium/collaborations/collaborations_student_spec.rb
    spec/selenium/collaborations/collaborations_teacher_spec.rb
    spec/selenium/conferences/big_blue_button_conference_spec.rb
    spec/selenium/conferences/conference_spec.rb
    spec/selenium/people/differentiation_tag_management_spec.rb
  )
else
  FILES=("$@")
fi

mapfile -t ARGS < <(rust/scripts/suite-args.sh "${FILES[@]}")
CANVAS_RUST_BIN=tmp/groups-collab/canvas-server SLOT="$SLOT" OUT="$OUT" \
  rust/scripts/both-modes.sh --only "external rust" "${ARGS[@]}"
echo "GATE2_END=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "=== GATE 3 (docker logs since $START_UTC) ==="
docker logs --since "$START_UTC" "canvas-rust-test-server-$SLOT" 2>&1 \
  | sed 's/\x1b\[[0-9;]*m//g' \
  | tee "$OUT/rust-server.log" \
  | grep -oE 'served="(rust|proxy)"' | sort | uniq -c
echo "=== FALLBACKS ==="
grep -oE 'fallback="[^"]+"' "$OUT/rust-server.log" | sort | uniq -c | sort -rn
