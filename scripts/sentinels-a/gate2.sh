#!/usr/bin/env bash
# Gate 2 for sentinels-a: both-modes (rust, external) on the check-suite
# examples of spec files that hit the touched actions (list in the doc).
# Usage: gate2.sh            (the default list)  or  gate2.sh spec/a_spec.rb ...
set -uo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
cd "$root"
files=("$@")
if [[ ${#files[@]} -eq 0 ]]; then
  files=(
    spec/apis/auth_spec.rb
    spec/apis/v1/account_notifications_api_spec.rb
    spec/apis/v1/account_reports_api_spec.rb
    spec/apis/v1/accounts_api_spec.rb
    spec/apis/v1/admins_api_spec.rb
    spec/apis/v1/announcements_api_spec.rb
    spec/apis/v1/assignment_groups_api_spec.rb
    spec/apis/v1/authentication_providers_api_spec.rb
    spec/apis/v1/calendar_events_api_spec.rb
    spec/apis/v1/communication_channels_api_spec.rb
    spec/apis/v1/courses_api_spec.rb
    spec/apis/v1/custom_gradebook_columns_api_spec.rb
    spec/apis/v1/custom_gradebook_column_data_api_spec.rb
    spec/apis/v1/discussion_topics_api_spec.rb
    spec/apis/v1/enrollments_api_spec.rb
    spec/apis/v1/eportfolios_api_spec.rb
    spec/apis/v1/feature_flags_api_spec.rb
    spec/apis/v1/files_controller_api_spec.rb
    spec/apis/v1/gradebook_filters_api_controller_spec.rb
    spec/apis/v1/pseudonyms_api_spec.rb
    spec/apis/v1/sections_api_spec.rb
    spec/apis/v1/shared_brand_configs_api_spec.rb
    spec/apis/v1/tabs_api_spec.rb
    spec/apis/v1/terms_api_spec.rb
    spec/apis/v1/tokens_api_spec.rb
    spec/selenium/admin/admin_authentication_providers_spec.rb
    spec/selenium/admin/account_admin_terms_spec.rb
    spec/selenium/miscellaneous/notifications_spec.rb
    spec/selenium/miscellaneous/login_logout_spec.rb
    spec/selenium/miscellaneous/theme_editor_spec.rb
    spec/selenium/announcements/announcements_teacher_spec.rb
    spec/selenium/assignments/assignments_index_peer_review_spec.rb
    spec/selenium/calendar/calendar2_general_spec.rb
    spec/selenium/content_migrations/course_copy_spec.rb
    spec/selenium/conversations/conversations_replying_spec.rb
    spec/selenium/courses/course_sections_spec.rb
    spec/selenium/dashboard/recent_activity/dashboard_spec.rb
    spec/selenium/dashboard/planner/teacher_planner_spec.rb
    spec/selenium/discussions/discussion_topic_show_spec.rb
    spec/selenium/enrollment/self_enrollment_spec.rb
    spec/selenium/grades/gradebook/gradebook_custom_column_spec.rb
    spec/selenium/grades/gradebook/gradebook_late_policy_spec.rb
    spec/selenium/rcs/eportfolios_spec.rb
  )
fi
args=()
for f in "${files[@]}"; do
  ids=$(git show HEAD:rust/oracle/check-suite.txt | grep -F "$f[" | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -n $ids ]] && args+=("$f[$ids]")
done
SLOT=${SLOT:-11} CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w18-sentinels-a/x86_64-unknown-linux-musl/gate/canvas-server} \
  OUT=${OUT:-tmp/both-modes-sentinels-a} rust/scripts/both-modes.sh --only "rust external" "${args[@]}"
