#!/usr/bin/env bash
# From the files-core worktree, with CANVAS_RUST_BIN pointing at the gate build.
# The w22 runner switches to the main checkout for the shared Compose project.
set -euo pipefail
cd "$(dirname "$0")"
export SLOT=6 SLOTS=6 REQUIRE_RUST=1
export CASES=../w26-files-core/cases.py SEED=../w26-files-core/seed.rb
: "${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN}"
network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
fake="fake-kaltura-6-$$"
docker run --rm -d --name "$fake" --network "$network" \
  -e PLAY_BASE=http://fake-kaltura-6:8080 --network-alias fake-kaltura-6 \
  -v "$PWD/../w25-files/fake_kaltura.py:/fake.py:ro" python:3-alpine python /fake.py >/dev/null
trap 'docker stop "$fake" >/dev/null' EXIT
if [[ -n ${LOCATION_GATE:-} ]]; then
  tmp=$(mktemp "$PWD/locations.XXXXXX")
  trap 'rm -f "$tmp"; docker stop "$fake" >/dev/null' EXIT
  { echo 'LOCATION_GATE = true'; cat seed.rb; } >"$tmp"
  export SEED="../w26-files-core/${tmp##*/}" ONLY='^location '
fi
../w22-files/run.sh
