#!/usr/bin/env bash
# cp12 real-failure parity: SLOT=n rust/scripts/cp12-real/http_diff.sh
set -euo pipefail
SLOT=${SLOT:-1}
run() { docker compose run --rm --no-deps -T -e RAILS_ENV=test -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  -e PARALLEL_INDEX="$((SLOT + 1))" ${T1_GRADER:+-e T1_GRADER=1} web bundle exec rails runner "$@" 2>/dev/null; }
run rust/scripts/cp12-real/mod_setup.rb tmp/cp12_mod_rails_$SLOT.json
run rust/scripts/cp12-real/mod_setup.rb tmp/cp12_mod_rust_$SLOT.json
run rust/scripts/cp12-real/csp_setup.rb tmp/cp12_csp_$SLOT.json
docker compose run --rm --no-deps -T web python3 rust/scripts/cp12-real/http_diff.py \
  "http://canvas-test-server-$SLOT:3000" "http://canvas-rust-test-server-$SLOT:3000" \
  tmp/cp12_mod_rails_$SLOT.json tmp/cp12_mod_rust_$SLOT.json tmp/cp12_csp_$SLOT.json
