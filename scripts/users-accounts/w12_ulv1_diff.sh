#!/usr/bin/env bash
# Wave 12 Gate 1: UserList v1 and add_account_user parity. Fresh setup per side.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
slot_env="-e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$slot"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$slot"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$slot:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rails_url=$(rust/scripts/rails-test-server.sh | tail -1); rails_url=${rails_url#CANVAS_EXTERNAL_SERVER=}
rust_url=$(rust/scripts/rust-test-server.sh | tail -1); rust_url=${rust_url#CANVAS_EXTERNAL_SERVER=}
d=rust/scripts/users-accounts
for side in rails rust; do
  url=rails_url; [[ $side == rust ]] && url=rust_url
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$slot" \
    canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/w12_ulv1_setup.rb" 2>&1 | grep '^{' | tail -1 >/tmp/w12ua-ulv1-setup.json
  docker exec -i canvas-lms-web-1 bash -c "cat >/tmp/w12ua-ulv1-setup.json && python3 /usr/src/app/$d/w12_ulv1_diff.py ${!url} /tmp/w12ua-ulv1-setup.json" </tmp/w12ua-ulv1-setup.json >/tmp/w12ua-ulv1-$side.json
  docker exec canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$slot" -Atc "SELECT u.name, u.sortable_name, u.short_name, u.workflow_state, length(u.uuid), length(u.lti_id), u.lti_context_id, u.stuck_sis_fields, cardinality(u.root_account_ids), cc.path, cc.path_type, cc.position, cc.workflow_state, length(cc.confirmation_code), (SELECT count(*) FROM user_account_associations x WHERE x.user_id = u.id), (SELECT string_agg(a.name || ':' || au.workflow_state, ',') FROM account_users au JOIN accounts a ON a.id = au.account_id WHERE au.user_id = u.id) FROM users u LEFT JOIN communication_channels cc ON cc.user_id = u.id ORDER BY u.name, cc.path" >/tmp/w12ua-ulv1-$side-db.txt
done
python3 - <<'PY'
import json
a, b = json.load(open("/tmp/w12ua-ulv1-rails.json")), json.load(open("/tmp/w12ua-ulv1-rust.json"))
same = 0
for x, y in zip(a, b):
    ok = x == y; same += ok
    print(("SAME " if ok else "DIFF ") + f"{x['case']}: {x['status']}" + ("" if ok else f"\n  rails={x}\n  rust ={y}"))
da, db = open("/tmp/w12ua-ulv1-rails-db.txt").read(), open("/tmp/w12ua-ulv1-rust-db.txt").read()
print("DB rows " + ("SAME" if da == db else "DIFF\n--- rails\n" + da + "--- rust\n" + db))
print(f"{same}/{len(a)} identical")
PY
