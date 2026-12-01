#!/usr/bin/env bash
# Gate 1 driver: run.sh <case>. Runs <case>_setup.rb in the slot DB through
# rails runner, then <case>_diff.py against both slot servers.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-2}
c=$1
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
fx=$(mktemp)
docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" < "rust/scripts/ordering-rest/${c}_setup.rb" 2>&1 | grep '^FIXTURES=' | sed 's/^FIXTURES=//' > "$fx"
[[ -s $fx ]] || { echo "setup failed" >&2; exit 1; }
d=rust/scripts/ordering-rest/${c}_diff.py; [[ -f $d ]] || d=rust/scripts/ordering-rest/diff.py
python3 -u "$d" "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$fx"
