#!/usr/bin/env bash
# graphql-d gate 1: SLOT=11 rust/scripts/graphql/w17d/run.sh <case> (servers running)
# Runs <case>_setup.rb (prints one JSON line), <case>_diff.py against both
# servers, then <case>_db.rb (row compare) when it exists.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-11}
C=$1
W=$HERE
D=${DOCS_DIR:-$HERE/../../../crates/web/src/routes/graphql/docs}
OUT=tmp/w17d_${C}_${SLOT}.json
mkdir -p tmp
ENV=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_${SLOT}" -e DISABLE_SPRING=1)
docker compose run --rm --no-deps -T "${ENV[@]}" -v "$W:/tmp/w17d:ro" web bin/rails runner "/tmp/w17d/${C}_setup.rb" 2>/dev/null | grep '^{' | tail -1 > "$OUT"
[[ -s $OUT ]] || { echo "setup failed"; exit 1; }
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$1" | awk '{print $1}'; }
CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-${SLOT} W17D_DOCS=$D \
  python3 "$W/${C}_diff.py" "http://$(ip canvas-test-server-${SLOT}):3000" "http://$(ip canvas-rust-test-server-${SLOT}):3000" "$OUT" "${@:2}"
rc=$?
if [[ -f $W/${C}_db.rb ]]; then
  docker compose run --rm --no-deps -T "${ENV[@]}" -v "$W:/tmp/w17d:ro" -e "W17D_SETUP=$(cat "$OUT")" web bin/rails runner "/tmp/w17d/${C}_db.rb" 2>/dev/null | grep -v 'DEPRECATION\|level=warning'
fi
exit $rc
