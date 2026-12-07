#!/usr/bin/env bash
# Rebuild canvas_policy_coursework from the canvas_test schema, build the seeded
# coursework world (world_coursework.rb), then record Rails' policy answers
# (record_coursework.rb) into it.
# Prints the env var the Rust differential test reads.
set -euo pipefail
cd "$(dirname "$0")/../../.."
pg=canvas-lms-postgres-1
db=canvas_policy_coursework
psql() { docker exec -i "$pg" psql -U postgres -v ON_ERROR_STOP=1 -q "$@"; }
psql -c "DROP DATABASE IF EXISTS $db" >/dev/null
psql -c "CREATE DATABASE $db" >/dev/null
docker exec "$pg" pg_dump -U postgres --schema-only canvas_test | psql -1 -d "$db" >/dev/null
# Compose runs from the shared checkout (its .env and project); the scripts
# go over stdin, so a worktree's copies are the ones that run.
shared=$(git rev-parse --path-format=absolute --git-common-dir)/..
rails() {
  cat rust/scripts/policy/frozen.rb "$1" | (cd "$shared" && docker compose run --rm -T -e RAILS_ENV=test \
    -e DISABLE_SPRING=1 -e CANVAS_DATABASE_TEST=$db ${POLICY_SEED:+-e POLICY_SEED=$POLICY_SEED} "${@:2}" \
    web bin/rails runner -) 2>&1 |
    grep -v -e '^ Container ' -e 'DEPRECATION WARNING' -e 'level=warning'
}
rails rust/scripts/policy/world_coursework.rb
psql -d "$db" <<'SQL'
CREATE TABLE public.policy_rights (model text NOT NULL, "right" text NOT NULL);
CREATE TABLE public.policy_answers (model text NOT NULL, object_id bigint NOT NULL, user_id bigint NOT NULL, granted text[] NOT NULL);
CREATE TABLE public.policy_single (model text NOT NULL, object_id bigint NOT NULL, user_id bigint NOT NULL, "right" text NOT NULL, granted boolean NOT NULL);
CREATE TABLE public.policy_features (account_id bigint NOT NULL, flag text NOT NULL, enabled boolean NOT NULL, allowed boolean NOT NULL, known boolean NOT NULL);
SQL
# one process per model, in parallel; any failure fails the run
pids=()
for model in Assignment Submission DiscussionTopic DiscussionEntry; do
  rails rust/scripts/policy/record_coursework.rb -e POLICY_MODEL=$model & pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid"; done
psql -d "$db" -Atc "SELECT 'recorded ' || count(*) || ' pairs' FROM public.policy_answers"
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$pg")
password=$(docker exec "$pg" printenv POSTGRES_PASSWORD)
echo "CANVAS_POLICY_COURSEWORK_DATABASE_URL=postgres://postgres:$password@$ip:5432/$db"
