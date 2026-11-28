#!/usr/bin/env bash
# Wave 12 Gate 1: users#merge_into and users#split parity. Fresh setup per side.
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
    canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/w12_umerge_setup.rb" 2>&1 | grep '^{' | tail -1 >/tmp/w12ua-umerge-setup.json
  docker exec -i -e W12_UPTO="${W12_UPTO:-99}" canvas-lms-web-1 bash -c "cat >/tmp/w12ua-umerge-setup.json && python3 /usr/src/app/$d/w12_umerge_diff.py ${!url} /tmp/w12ua-umerge-setup.json" </tmp/w12ua-umerge-setup.json >/tmp/w12ua-umerge-$side.json
  cp /tmp/w12ua-umerge-setup.json /tmp/w12ua-umerge-setup-$side.json
  docker exec canvas-lms-postgres-1 psql -U postgres -d "canvas_test_$slot" -At -c "SELECT u.name, u.workflow_state, (SELECT m.name FROM users m WHERE m.id = u.merged_into_user_id), u.deleted_at IS NOT NULL, u.uuid, u.lti_id, u.lti_context_id, u.preferences FROM users u ORDER BY u.name" -c "SELECT 'ps', p.unique_id, u.name, p.position, p.workflow_state, p.sis_user_id, a.name FROM pseudonyms p JOIN users u ON u.id = p.user_id JOIN accounts a ON a.id = p.account_id ORDER BY p.unique_id" -c "SELECT 'cc', c.path, u.name, c.workflow_state, c.position, cardinality(c.root_account_ids) FROM communication_channels c JOIN users u ON u.id = c.user_id ORDER BY c.path, u.name" -c "SELECT 'uaa', u.name, a.name, x.depth FROM user_account_associations x JOIN users u ON u.id = x.user_id JOIN accounts a ON a.id = x.account_id ORDER BY u.name, a.name" -c "SELECT 'umd', (SELECT name FROM users WHERE id = d.user_id), (SELECT name FROM users WHERE id = d.from_user_id), d.workflow_state FROM user_merge_data d ORDER BY d.id" -c "SELECT 'item', i.item_type, (SELECT name FROM users WHERE id = i.user_id), i.item FROM user_merge_data_items i ORDER BY i.id" -c "SELECT 'rec', r.context_type, (SELECT name FROM users WHERE id = r.previous_user_id), r.previous_workflow_state FROM user_merge_data_records r ORDER BY r.id" -c "SELECT 'job', tag, count(*) FROM delayed_jobs GROUP BY tag ORDER BY tag" -c "SELECT 'past', count(*) FROM user_past_lti_ids" -c "SELECT 'upv', count(*) FROM user_preference_values" >/tmp/w12ua-umerge-$side-db.txt
done
python3 - <<'PY'
import json
a, b = json.load(open("/tmp/w12ua-umerge-rails.json")), json.load(open("/tmp/w12ua-umerge-rust.json"))
same = 0
for x, y in zip(a, b):
    ok = x == y; same += ok
    print(("SAME " if ok else "DIFF ") + f"{x['case']}: {x['status']}" + ("" if ok else f"\n  rails={x}\n  rust ={y}"))
def lab(t, side):
    L = json.load(open(f"/tmp/w12ua-umerge-setup-{side}.json"))["labels"]
    for k, v in sorted(L.items(), key=lambda kv: -len(kv[0])):
        t = t.replace(k, v)
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:[\d.]+ Z", "TIME", t)
    # a merged-away user's regenerated uuid and lti_id are random
    t = re.sub(r"\b[A-Za-z0-9]{40}\b", "NEW_UUID", t)
    t = re.sub(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "NEW_LTI", t)
    return re.sub(r"merger_id: \d+", "merger_id: N", t)
import re
da, db = lab(open("/tmp/w12ua-umerge-rails-db.txt").read(), "rails"), lab(open("/tmp/w12ua-umerge-rust-db.txt").read(), "rust")
print("DB rows " + ("SAME" if da == db else "DIFF\n--- rails\n" + da + "--- rust\n" + db))
print(f"{same}/{len(a)} identical")
PY
