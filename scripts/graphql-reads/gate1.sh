#!/usr/bin/env bash
# Gate 1 runner: gate1.sh <name> <doc file under ops_reads/>; runs
# <name>_setup.rb then <name>_diff.py on slot $SLOT (servers must be running).
set -euo pipefail
SLOT=${SLOT:-15}
name=$1 doc=$2
J=tmp/w12_gr_${name}_${SLOT}.json
docker compose run --rm --no-deps -T -e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_${SLOT} -e PARALLEL_INDEX=$((SLOT + 1)) \
  web bundle exec rails runner rust/scripts/graphql-reads/${name}_setup.rb "$J" 2>&1 | grep -v "DEPRECATION\|level=warning\|Spring" || true
docker compose run --rm --no-deps -T web python3 rust/scripts/graphql-reads/${name}_diff.py \
  http://canvas-test-server-${SLOT}:3000 http://canvas-rust-test-server-${SLOT}:3000 "$J" \
  rust/crates/web/src/routes/graphql/ops_reads/$doc 2>&1 | grep -v "level=warning"
