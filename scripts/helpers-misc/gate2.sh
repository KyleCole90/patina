#!/usr/bin/env bash
# Gate 2 for helpers-misc: the check-suite examples of each spec file,
# external then rust, on slot SLOT. gate2.sh OUT_DIR [spec ...]
set -uo pipefail
out=$1; shift
specs=("$@")
if (( ${#specs[@]} == 0 )); then
  specs=(
    spec/apis/v1/context_module_items_api_spec.rb
    spec/apis/v1/context_modules_api_spec.rb
    spec/apis/v1/pages_api_spec.rb
    spec/apis/v1/wiki_pages_api_spec.rb
    spec/apis/v1/assignment_groups_api_spec.rb
    spec/apis/v1/feature_flags_api_spec.rb
    spec/apis/v1/outcome_results_api_spec.rb
    spec/apis/v1/eportfolios_api_spec.rb
    spec/apis/v1/sis_imports_api_spec.rb
    spec/apis/v1/discussion_topics_api_spec.rb
    spec/selenium/assignments/assignments_multiple_grading_periods_spec.rb
    spec/selenium/assignments/assignments_group_spec.rb
    spec/selenium/context_modules/context_modules_teacher_spec.rb
  )
fi
cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.."
mkdir -p "$out"
for f in "${specs[@]}"; do
  ids=$(grep "^$f\[" rust/oracle/check-suite.txt | sed -E 's/.*\[(.*)\]/\1/' | paste -sd, -)
  [[ -z $ids ]] && { echo "no check-suite ids for $f"; continue; }
  OUT=$out SLOT=${SLOT:-10} rust/scripts/both-modes.sh --only "external rust" "$f[$ids]"
done
