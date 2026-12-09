#!/usr/bin/env bash
# w20 graphql-a gate 1 (slot 4, servers running):
#   rust/scripts/graphql/w20a/gate1.sh <user zone|utc> <root zone|keep> [op filter]
# Reseeds the exec fixtures (SKIP_SETUP=1 keeps them), zones them, then runs
# the exec harness (every known query variant, 4 users) on both servers.
set -uo pipefail
WT=$(cd "$(dirname "$0")/../../../.." && pwd)
cd /home/kyle/dev/canvas-lms; mkdir -p tmp
SLOT=4; O=/scratch/wave20/graphql-a/out; J=$O/gx_${SLOT}.json
ENV=(-e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_${SLOT} -e PARALLEL_INDEX=$((SLOT + 1)) -e DISABLE_SPRING=1)
run() { docker compose run --rm --no-deps -T -v "$WT/rust/scripts/graphql:/tmp/gx:ro" -v "$O:/out" "${ENV[@]}" web bin/rails runner "$@" 2>&1 | grep -v "DEPRECATION\|level=warning"; }
[[ -n ${SKIP_SETUP:-} ]] || run /tmp/gx/exec/setup.rb /out/gx_${SLOT}.json
run /tmp/gx/w20a/tz_seed.rb /out/gx_${SLOT}.json "$1" "$2"
python3 "$WT/rust/scripts/graphql/exec/variants.py" "$WT/rust/crates/web/src/routes/graphql" > tmp/gx_variants_${SLOT}.jsonl
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$1" | awk '{print $1}'; }
docker exec canvas-test-server-${SLOT} curl -fs -m 30 -o /dev/null -H 'X-Canvas-Test-Reset: 1' http://localhost:3000/health_check
CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-${SLOT} \
  python3 "$WT/rust/scripts/graphql/exec/diff.py" http://$(ip canvas-test-server-${SLOT}):3000 http://$(ip canvas-rust-test-server-${SLOT}):3000 "$J" tmp/gx_variants_${SLOT}.jsonl "${3:-}" 2>&1 | tee $O/exec_${1//\//_}_${2//\//_}.txt | grep -v '^OK'
