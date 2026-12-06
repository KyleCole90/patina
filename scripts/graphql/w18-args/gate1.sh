#!/usr/bin/env bash
# w18 graphql-args gate 1: SLOT=4 rust/scripts/graphql/w18-args/gate1.sh [op filter] (servers running)
set -uo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"; mkdir -p tmp
SLOT=${SLOT:-4}
W=$PWD/rust/scripts/graphql/exec; A=$PWD/rust/scripts/graphql/w18-args
O=/scratch/wave18-leftovers/graphql-args; J=$O/gx_${SLOT}.json
ENV=(-e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_${SLOT} -e PARALLEL_INDEX=$((SLOT + 1)))
[[ -n ${SKIP_SETUP:-} ]] || docker compose run --rm --no-deps -T -v "$W:/tmp/gx:ro" -v "$O:/out" -e DISABLE_SPRING=1 "${ENV[@]}" web bin/rails runner /tmp/gx/setup.rb /out/gx_${SLOT}.json 2>&1 | grep -v "DEPRECATION\|level=warning" || true
python3 "$W/variants.py" "${GX_SRC:-rust/crates/web/src/routes/graphql}" > tmp/gx_variants_${SLOT}.jsonl
psql() { docker exec -i canvas-lms-postgres-1 psql -tAq -U postgres -d canvas_test_${SLOT} "$@"; }
rows() { psql -c "select relname, n_tup_ins + n_tup_upd + n_tup_del from pg_stat_user_tables where n_tup_ins + n_tup_upd + n_tup_del > 0 order by 1"; }
fixture_rows() {
  S=$(cat "$J")
  q() { python3 -c "import json,sys; print(json.loads(sys.argv[1])[sys.argv[2]])" "$S" "$1"; }
  psql -c "select 'context_module_progressions', count(*) from context_module_progressions where context_module_id = $(q module)
    union all select 'discussion_topic_participants', count(*) from discussion_topic_participants where discussion_topic_id = $(q topic)
    union all select 'learning_outcome_groups', count(*) from learning_outcome_groups where context_type = 'Course' and context_id = $(q course)
    union all select 'error_reports', count(*) from error_reports where user_id in ($(q teacher_id), $(q student_id))"
  psql -c "select to_jsonb(g) - 'id' - 'created_at' - 'updated_at' - 'context_id' from learning_outcome_groups g where context_type = 'Course' and context_id = $(q course)"
}
[[ -z ${ONLY:-} ]] || { echo "fixture rows before ($ONLY):"; fixture_rows; }
rows > tmp/gx_rows_before_${SLOT}.txt
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$1" | awk '{print $1}'; }
CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-${SLOT} \
  python3 "$A/cases.py" http://$(ip canvas-test-server-${SLOT}):3000 http://$(ip canvas-rust-test-server-${SLOT}):3000 "$J" tmp/gx_variants_${SLOT}.jsonl "${1:-}" 2>&1 | grep -v level=warning | tee tmp/gx_out_${SLOT}.txt | grep -v '^OK'
sleep 2; rows > tmp/gx_rows_after_${SLOT}.txt
[[ -z ${ONLY:-} ]] || { echo "fixture rows after ($ONLY):"; fixture_rows; }
echo "tables written during the run:"; diff tmp/gx_rows_before_${SLOT}.txt tmp/gx_rows_after_${SLOT}.txt | grep '^>' || echo "  none"
