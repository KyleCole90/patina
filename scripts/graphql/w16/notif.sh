#!/usr/bin/env bash
# Gate 1: SLOT=1 rust/scripts/graphql/w16/notif.sh, then DB compare via notif_db.rb
set -euo pipefail
cd "$(dirname "$0")/../../../.."
SLOT="${SLOT:-1}"
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w16-np-setup-${SLOT}.json"
mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner rust/scripts/graphql/w16/notif_setup.rb | grep '^{' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w16np.json:ro" -v "${DOCS_DIR:-$PWD/rust/crates/web/src/routes/graphql/docs}:/tmp/w16docs:ro" web \
  rust/scripts/graphql/w16/notif_diff.py "http://canvas-test-server-${SLOT}:3000" "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w16np.json
docker compose run --rm --no-deps -T "${ENV[@]}" -e "NP_SETUP=$(cat "$OUT")" web bin/rails runner rust/scripts/graphql/w16/notif_db.rb
