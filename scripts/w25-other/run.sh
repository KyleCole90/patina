#!/usr/bin/env bash
# Gate 1 for w25-other: run.sh CASESET (SLOT=16 by default)
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
source "$d/env.sh"
if [[ -n ${W25_SECURITY_CONFIG:-} ]]; then
  export CANVAS_TEST_SERVER_ARGS="$CANVAS_TEST_SERVER_ARGS -v $W25_SECURITY_CONFIG:/usr/src/app/config/security.yml:ro"
  export CANVAS_RUST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS -v $W25_SECURITY_CONFIG:/usr/src/app/config/security.yml:ro"
fi
docker ps --format '{{.Names}}' | grep -qx w25o-fakes || "$d/fakes.sh" up
/home/kyle/dev/canvas-lms/rust/scripts/rails-test-server.sh >/dev/null
[[ "${RAILS_ONLY:-0}" == "1" ]] || /home/kyle/dev/canvas-lms/rust/scripts/rust-test-server.sh >/dev/null
"$d/fakes.sh" attach "$CANVAS_TEST_SERVER_NAME" "$CANVAS_RUST_SERVER_NAME"
seed="docker exec -i -e DISABLE_SPRING=1 -e GATE_VARIANT=${VARIANT:-} $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/seed.rb'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
[[ "${RAILS_ONLY:-0}" == "1" ]] || rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
