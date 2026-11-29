#!/usr/bin/env bash
# Gate 1: get_diff.sh <name>: seeds with <name>_setup.rb, runs <name>_cases.py, slot SLOT (default 8).
set -euo pipefail
cd "$(dirname "$0")/../../.."
n=$1; SLOT=${SLOT:-8}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
dir=rust/scripts/grading-quizzes-smalls
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < $dir/${n}_setup.rb 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
python3 -u $dir/get_diff.py "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP" $dir/${n}_cases.py
