#!/usr/bin/env bash
# Snapshot, restore, or print the rows dashboard writes touch, in slot SLOT's DB.
set -euo pipefail
db=canvas_test_${SLOT:-11}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS dash_snap CASCADE; CREATE SCHEMA dash_snap;
CREATE TABLE dash_snap.planner_notes AS SELECT * FROM public.planner_notes;
CREATE TABLE dash_snap.planner_overrides AS SELECT * FROM public.planner_overrides;
CREATE TABLE dash_snap.favorites AS SELECT * FROM public.favorites;
CREATE TABLE dash_snap.user_preference_values AS SELECT * FROM public.user_preference_values;
CREATE TABLE dash_snap.users_prefs AS SELECT id, preferences FROM public.users;
CREATE TABLE dash_snap.stream_item_instances AS SELECT * FROM public.stream_item_instances;
CREATE TABLE dash_snap.ignores AS SELECT * FROM public.ignores;
CREATE TABLE dash_snap.seqs AS
  SELECT 'planner_notes_id_seq'::text AS s, last_value, is_called FROM public.planner_notes_id_seq
  UNION ALL SELECT 'planner_overrides_id_seq', last_value, is_called FROM public.planner_overrides_id_seq
  UNION ALL SELECT 'favorites_id_seq', last_value, is_called FROM public.favorites_id_seq
  UNION ALL SELECT 'user_preference_values_id_seq', last_value, is_called FROM public.user_preference_values_id_seq
  UNION ALL SELECT 'ignores_id_seq', last_value, is_called FROM public.ignores_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.planner_notes;
DELETE FROM public.planner_overrides;
DELETE FROM public.favorites;
DELETE FROM public.user_preference_values;
DELETE FROM public.stream_item_instances;
DELETE FROM public.ignores;
INSERT INTO public.planner_notes SELECT * FROM dash_snap.planner_notes;
INSERT INTO public.planner_overrides SELECT * FROM dash_snap.planner_overrides;
INSERT INTO public.favorites SELECT * FROM dash_snap.favorites;
INSERT INTO public.user_preference_values SELECT * FROM dash_snap.user_preference_values;
INSERT INTO public.stream_item_instances SELECT * FROM dash_snap.stream_item_instances;
INSERT INTO public.ignores SELECT * FROM dash_snap.ignores;
UPDATE public.users u SET preferences = s.preferences FROM dash_snap.users_prefs s WHERE u.id = s.id;
SELECT setval('public.' || s, last_value, is_called) FROM dash_snap.seqs \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'pn', id, user_id, course_id, title, details, workflow_state, to_char(todo_date, 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
FROM public.planner_notes ORDER BY id;
SELECT 'po', id, user_id, plannable_type, plannable_id, workflow_state, marked_complete, dismissed
FROM public.planner_overrides ORDER BY id;
SELECT 'fav', user_id, context_type, context_id, root_account_id
FROM public.favorites ORDER BY user_id, context_type, context_id;
SELECT 'upv', user_id, key, sub_key, value
FROM public.user_preference_values ORDER BY user_id, key, sub_key;
SELECT 'sii', id, user_id, stream_item_id, hidden
FROM public.stream_item_instances ORDER BY id;
SELECT 'ign', user_id, asset_type, asset_id, purpose, permanent
FROM public.ignores ORDER BY user_id, asset_type, asset_id, purpose;
SQL
;;
esac
