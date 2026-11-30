#!/usr/bin/env bash
# Gate 1, UpdateDiscussionTopic group overrides: SLOT=3 D=<scripts dir> run.sh
set -uo pipefail
cd /home/kyle/dev/canvas-lms
SLOT="${SLOT:-3}"; D=${D:-rust/scripts/assignments/w15}/grp_ov
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}")
OUT="tmp/w15-go-setup-${SLOT}.json"; mkdir -p tmp
docker compose run --rm --no-deps -T "${ENV[@]}" web bin/rails runner $D/setup.rb | awk '/^\{/{p=1} p' > "$OUT"
docker compose run --rm --no-deps -T --entrypoint python3 -v "$PWD/$OUT:/tmp/w15go.json:ro" web \
  $D/diff.py "http://canvas-test-server-${SLOT}:3000" "http://canvas-rust-test-server-${SLOT}:3000" /tmp/w15go.json
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$PWD/$OUT:/tmp/w15go.json:ro" web bin/rails runner $D/verify.rb /tmp/w15go.json
