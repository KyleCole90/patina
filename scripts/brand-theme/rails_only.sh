#!/usr/bin/env bash
# Rails-only probe of one gate: side.sh's rails half, raw output kept.
set -euo pipefail
cd "$(dirname "$0")/../../.."
name=$1; slot=${SLOT:-3}; d=rust/scripts/brand-theme
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
url=$(rust/scripts/rails-test-server.sh | tail -1); url=${url#CANVAS_EXTERNAL_SERVER=}
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" ${RUNNER_ENV:-} \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 | grep -E '^[[{]' | tail -1; }
tmp=/tmp/w14bt-$name-$slot; mkdir -p $tmp
runner $d/${name}_setup.rb >$tmp/setup.json
docker cp $tmp/setup.json canvas-lms-web-1:/tmp/w14bt-$name-setup.json
docker exec canvas-lms-web-1 python3 /usr/src/app/$d/${name}_diff.py "$url" /tmp/w14bt-$name-setup.json >$tmp/rails.json
[[ -f $d/${name}_dump.rb ]] && runner $d/${name}_dump.rb >$tmp/rails.db.json
echo $tmp
