#!/usr/bin/env bash
set -uo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-10}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w12-discussions-pages/canvas-server}

rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

setup_json=/tmp/dp-module-prog-setup-$SLOT.json
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/discussions-pages/setup_module_prog.rb" \
  2>&1 | tee /tmp/dp-module-prog-setup-$SLOT.log | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | grep '^{' > "$setup_json"

set +e
docker exec -i -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" canvas-lms-web-1 python3 /usr/src/app/rust/scripts/discussions-pages/http_diff_module_prog.py "$rails_url" "$rust_url" - "$@" < "$setup_json"
status=$?
# DB state: student1's progressions (Rails) vs student2's (Rust), per module
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c \
  "SELECT context_module_id, workflow_state, requirements_met, incomplete_requirements, current, evaluated_at IS NOT NULL, completed_at, current_position, lock_version FROM context_module_progressions WHERE user_id = $1 ORDER BY context_module_id"; }
s1=$(python3 -c "import json;print(json.load(open('$setup_json'))['s1_id'])"); s2=$(python3 -c "import json;print(json.load(open('$setup_json'))['s2_id'])")
if diff <(q "$s1") <(q "$s2"); then echo "DB progressions identical ($(q "$s1" | wc -l) rows)"; else echo "DB progressions DIFF"; status=1; fi
exit $status
