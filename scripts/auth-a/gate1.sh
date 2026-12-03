#!/usr/bin/env bash
# auth-a gate 1: SLOT=2 rust/scripts/auth-a/gate1.sh (servers running)
set -uo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-2}
W=${AUTHA_DIR:-$PWD/rust/scripts/auth-a}
J=tmp/autha_${SLOT}.json
ENV=(-e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_${SLOT} -e PARALLEL_INDEX=$((SLOT + 1)))
psql() { docker exec -i canvas-lms-postgres-1 psql -q -U postgres -d canvas_test_${SLOT} "$@"; }
docker compose run --rm --no-deps -T -v "$W:/tmp/autha:ro" "${ENV[@]}" web bin/rails runner /tmp/autha/setup.rb "$J" 2>&1 | grep -v "DEPRECATION\|level=warning" || true
py() { docker compose run --rm --no-deps -T -v "$W:/tmp/autha:ro" web python3 /tmp/autha/diff.py \
  http://canvas-test-server-${SLOT}:3000 http://canvas-rust-test-server-${SLOT}:3000 "$J" "$1" 2>&1 | grep -v level=warning | tee -a tmp/autha_out_${SLOT}.txt; }
: > tmp/autha_out_${SLOT}.txt
py plain
before=$(psql -tAc "select coalesce(max(id),0) from error_reports")
psql < "$W/forced.sql"
restart() { docker restart canvas-test-server-${SLOT} >/dev/null; for _ in $(seq 1 180); do docker exec canvas-test-server-${SLOT} curl -fs -m 5 -o /dev/null http://localhost:3000/health_check && break; sleep 2; done; }
restart
py forced
psql < "$W/unforce.sql"
restart
echo "error_reports written (rails, rust alternate per case):"
psql -c "select id, user_id, account_id, category, left(message,90) as message, url, request_method, http_env is not null as env, request_context_id is not null as rcid from error_reports where id > $before order by id"
ids=$(grep '^RID' tmp/autha_out_${SLOT}.txt | awk '{print $2}')
logs=$(docker logs canvas-rust-test-server-${SLOT} 2>&1 | sed 's/\x1b\[[0-9;]*m//g')
r=0; p=0; for id in $ids; do l=$(grep -F "$id" <<<"$logs" | grep -o 'served="\?[a-z]*' | head -1); [[ $l == *rust ]] && r=$((r+1)); [[ $l == *proxy ]] && p=$((p+1)); done
echo "served by rust: $r, proxied: $p, of $(wc -w <<<"$ids")"
