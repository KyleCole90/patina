#!/usr/bin/env bash
# Snapshot, restore, or print the rows feature-flag writes touch, in slot
# SLOT's DB: `write_db.sh snap|restore|state`. The snapshot lives in schema
# ff_snap. Audit ids, uuids and request ids are random or sequential, so
# state leaves them out.
set -euo pipefail
db=canvas_test_${SLOT:-3}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS ff_snap CASCADE; CREATE SCHEMA ff_snap;
CREATE TABLE ff_snap.ff AS SELECT * FROM public.feature_flags;
CREATE TABLE ff_snap.acct AS SELECT id, settings, updated_at FROM public.accounts;
CREATE TABLE ff_snap.course AS SELECT id, updated_at FROM public.courses;
CREATE TABLE ff_snap.usr AS SELECT id, updated_at FROM public.users;
CREATE TABLE ff_snap.seq AS SELECT last_value FROM public.feature_flags_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.auditor_feature_flag_records;
DELETE FROM public.feature_flags; INSERT INTO public.feature_flags SELECT * FROM ff_snap.ff;
UPDATE public.accounts a SET settings = s.settings, updated_at = s.updated_at FROM ff_snap.acct s WHERE a.id = s.id;
UPDATE public.courses a SET updated_at = s.updated_at FROM ff_snap.course s WHERE a.id = s.id;
UPDATE public.users a SET updated_at = s.updated_at FROM ff_snap.usr s WHERE a.id = s.id;
SELECT setval('public.feature_flags_id_seq', (SELECT last_value FROM ff_snap.seq)) IS NOT NULL AS ok \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'ff', f.id, f.context_type, f.context_id, f.feature, f.state, f.root_account_ids,
  CASE WHEN s.id IS NULL THEN 'new:' || (f.created_at = f.updated_at)::text
       ELSE 'touched:' || (f.updated_at IS DISTINCT FROM s.updated_at)::text END
FROM public.feature_flags f LEFT JOIN ff_snap.ff s ON s.id = f.id ORDER BY f.id;
SELECT 'audit', r.feature_flag_id, r.root_account_id, r.context_type, r.context_id, r.feature_name, r.event_type,
  r.state_before, r.state_after, r.user_id, r.created_at = date_trunc('second', r.created_at),
  length(r.uuid), length(r.request_id), tableoid::regclass
FROM public.auditor_feature_flag_records r ORDER BY r.feature_flag_id, r.state_before, r.state_after;
SELECT 'acct', a.id, a.settings, a.updated_at IS DISTINCT FROM s.updated_at FROM public.accounts a JOIN ff_snap.acct s ON s.id = a.id
  WHERE a.settings IS DISTINCT FROM s.settings OR a.updated_at IS DISTINCT FROM s.updated_at ORDER BY a.id;
SELECT 'course', a.id FROM public.courses a JOIN ff_snap.course s ON s.id = a.id WHERE a.updated_at IS DISTINCT FROM s.updated_at;
SELECT 'user', a.id FROM public.users a JOIN ff_snap.usr s ON s.id = a.id WHERE a.updated_at IS DISTINCT FROM s.updated_at;
SQL
;;
esac
