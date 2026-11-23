#!/usr/bin/env bash
# Gate 2 (check suite) for route group `users` on slot SLOT (default 14).
# Usage: SLOT=14 CANVAS_RUST_BIN=tmp/users/canvas-server rust/scripts/users/gate2.sh [spec_files...]
set -euo pipefail
cd "$(dirname "$0")/../../.."
export SLOT=${SLOT:-14}
export OUT=${OUT:-tmp/users/gate2}
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-tmp/users/canvas-server}

if [[ $# -eq 0 ]]; then
  files=(
    spec/apis/v1/comm_messages_api_spec.rb
    spec/apis/v1/notification_preferences_api_spec.rb
    spec/apis/v1/observer_alert_thresholds_api_controller_spec.rb
    spec/apis/v1/observer_alerts_api_controller_spec.rb
    spec/apis/v1/observer_pairing_codes_api_controller_spec.rb
    spec/apis/v1/profiles_api_controller_spec.rb
    spec/apis/v1/user_observees_api_spec.rb
    spec/apis/v1/user_profiles_api_spec.rb
    spec/apis/v1/users_api_spec.rb
    spec/selenium/profile/profile_admin_spec.rb
    spec/selenium/profile/profile_student_spec.rb
    spec/selenium/profile/profile_teacher_spec.rb
    spec/selenium/profile/profile_spec.rb
    spec/selenium/people/users_spec.rb
    spec/selenium/past_global_announcements/past_global_announcements_spec.rb
    spec/selenium/miscellaneous/notifications_spec.rb
    spec/selenium/miscellaneous/interactions_report_student_spec.rb
    spec/selenium/dashboard/planner/tutorials_spec.rb
    spec/selenium/grades/student_grades_summary/global_grades_spec.rb
    spec/selenium/grades/integration/weights_on_global_grades_spec.rb
    spec/selenium/admin/new_user_search_spec.rb
    spec/selenium/assignments/assignments_direct_share_import_spec.rb
  )
else
  files=("$@")
fi

mapfile -t args < <(rust/scripts/suite-args.sh "${files[@]}")
rust/scripts/both-modes.sh --only "external rust" "${args[@]}"
