#!/usr/bin/env bash
# Gate 1 for w22-grading: run.sh CASESET (SLOT=7 by default)
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
source "$d/env.sh"
/home/kyle/dev/canvas-lms/rust/scripts/rails-test-server.sh >/dev/null
[[ "${RAILS_ONLY:-0}" == "1" ]] || /home/kyle/dev/canvas-lms/rust/scripts/rust-test-server.sh >/dev/null
extra_env=
[[ "$1" != module_pages ]] || { SEED=seed_mod.rb; extra_env="-e W23_MODULES=1"; }
[[ "$1" != submission_validation ]] || { SEED=seed_mod.rb; extra_env="-e W23_STATUS=1"; }
[[ "$1" != submission_notices ]] || { SEED=seed_mod.rb; extra_env="-e W23_NOTICES=1"; }
[[ "$1" != outcome_callbacks ]] || { SEED=seed_or.rb; extra_env="-e W23_RUBRICS=1 -e W23_CALLBACKS=1"; }
[[ "$1" != rubric_edges ]] || { SEED=seed_or.rb; extra_env="-e W23_RUBRICS=1"; }
seed="docker exec -i $extra_env -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/${SEED:-seed_or.rb}'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
[[ "${RAILS_ONLY:-0}" == "1" ]] || rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
