# Shared by the lti-b gate 1 scripts: run a setup .rb in canvas_test_$SLOT,
# then a diff .py against slot $SLOT's Rails and Rust servers.
# Usage: common.sh NAME [SETUP]   (runs SETUP_setup.rb, default NAME's, if present, then NAME_diff.py)
set -euo pipefail
S=$(dirname "$(readlink -f "$0")"); cd "$S/../../.."
SLOT=${SLOT:-7}
export CANVAS_RUST_SERVER_NAME=${CANVAS_RUST_SERVER_NAME:-canvas-rust-test-server-$SLOT}
export CANVAS_DB=canvas_test_$SLOT
name=$1
setup=${2:-$1}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP='{}'
if [[ -f $S/${setup}_setup.rb ]]; then
  SETUP=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
    bash -c "cd /usr/src/app && bin/rails runner -" < $S/${setup}_setup.rb 2>&1 | grep '^{' | tail -1)
  [[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
fi
rc=0
REDIS_DB=$((SLOT + 1)) python3 -u $S/${name}_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$SETUP" "canvas_test_$SLOT" || rc=$?
if [[ -f $S/${name}_cleanup.rb ]]; then
  docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
    bash -c "cd /usr/src/app && bin/rails runner -" < $S/${name}_cleanup.rb >/dev/null 2>&1
fi
exit $rc
