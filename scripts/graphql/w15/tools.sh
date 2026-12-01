#!/usr/bin/env bash
# Gate 1, GetExternalToolsQuery with tools: SLOT=5 rust/scripts/graphql/w15/tools.sh
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-5}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w15-tl-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner \
  rust/scripts/graphql/w15/tools_setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w15tl.json:ro" web \
  rust/scripts/graphql/w15/tools_diff.py "http://canvas-test-server-${SLOT}:3000" \
  "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w15tl.json
