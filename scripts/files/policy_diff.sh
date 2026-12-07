#!/usr/bin/env bash
# Differential gate for Folder and Attachment policy rules against Rails.
# Rebuilds canvas_policy_files from canvas_test schema, seeds world_policy.rb,
# records Rails answers for Folder and Attachment, and runs differential_files.
set -euo pipefail
cd "$(dirname "$0")/../../.."
pg=canvas-lms-postgres-1
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
db=canvas_policy_files
psql() { docker exec -i "$pg" psql -U postgres -v ON_ERROR_STOP=1 -q "$@"; }
psql -c "DROP DATABASE IF EXISTS $db" >/dev/null
psql -c "CREATE DATABASE $db" >/dev/null
docker exec "$pg" pg_dump -U postgres --schema-only canvas_test | psql -1 -d "$db" >/dev/null
rails() {
  cat rust/scripts/policy/frozen.rb "$1" | docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 \
    -e CANVAS_DATABASE_TEST=$db ${POLICY_SEED:+-e POLICY_SEED=$POLICY_SEED} "${@:2}" \
    "$web" bash -c "cd /usr/src/app && bin/rails runner -" 2>&1 |
    grep -v -e 'DEPRECATION WARNING' -e 'level=warning'
}
rails rust/scripts/files/world_policy.rb
psql -d "$db" <<'SQL'
CREATE TABLE public.policy_rights (model text NOT NULL, "right" text NOT NULL);
CREATE TABLE public.policy_answers (model text NOT NULL, object_id bigint NOT NULL, user_id bigint NOT NULL, granted text[] NOT NULL);
CREATE TABLE public.policy_single (model text NOT NULL, object_id bigint NOT NULL, user_id bigint NOT NULL, "right" text NOT NULL, granted boolean NOT NULL);
CREATE TABLE public.policy_features (account_id bigint NOT NULL, flag text NOT NULL, enabled boolean NOT NULL, allowed boolean NOT NULL, known boolean NOT NULL);
SQL
for model in Folder Attachment; do
  rails rust/scripts/files/record_policy.rb -e POLICY_MODEL=$model
done
psql -d "$db" -Atc "SELECT 'recorded ' || count(*) || ' pairs' FROM public.policy_answers"
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$pg")
password=$(docker exec canvas-lms-postgres-1 printenv POSTGRES_PASSWORD)
export CANVAS_POLICY_FILES_DATABASE_URL="postgres://postgres:$password@$ip:5432/$db"
cd rust
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/scratch/cargo/files} mise exec rust@stable -- \
  cargo test -p canvas-policy --test differential_files -- --nocapture --test-threads=1
