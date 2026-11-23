#!/usr/bin/env bash
# Snapshot, restore, or print the rows eportfolios writes touch, in slot SLOT's DB.
set -euo pipefail
db=canvas_test_${SLOT:-8}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS ep_snap CASCADE; CREATE SCHEMA ep_snap;
CREATE TABLE ep_snap.ep AS SELECT * FROM public.eportfolios;
CREATE TABLE ep_snap.cat AS SELECT * FROM public.eportfolio_categories;
CREATE TABLE ep_snap.ent AS SELECT * FROM public.eportfolio_entries;
CREATE TABLE ep_snap.seqs AS
  SELECT 'eportfolios_id_seq'::text AS s, last_value, is_called FROM public.eportfolios_id_seq
  UNION ALL SELECT 'eportfolio_categories_id_seq', last_value, is_called FROM public.eportfolio_categories_id_seq
  UNION ALL SELECT 'eportfolio_entries_id_seq', last_value, is_called FROM public.eportfolio_entries_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.eportfolio_entries;
DELETE FROM public.eportfolio_categories;
DELETE FROM public.eportfolios;
INSERT INTO public.eportfolios SELECT * FROM ep_snap.ep;
INSERT INTO public.eportfolio_categories SELECT * FROM ep_snap.cat;
INSERT INTO public.eportfolio_entries SELECT * FROM ep_snap.ent;
SELECT setval('public.' || s, last_value, is_called) FROM ep_snap.seqs \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'ep', e.id, e.user_id, e.name, e.public, e.workflow_state, e.spam_status,
  (e.deleted_at IS NOT NULL), (e.uuid IS NOT NULL AND length(e.uuid) > 0)
FROM public.eportfolios e ORDER BY e.id;
SELECT 'cat', c.id, c.eportfolio_id, c.name, c.position, c.slug
FROM public.eportfolio_categories c ORDER BY c.id;
SELECT 'ent', n.id, n.eportfolio_id, n.eportfolio_category_id, n.position, n.name,
  n.allow_comments, n.show_comments, n.slug, n.content
FROM public.eportfolio_entries n ORDER BY n.id;
SQL
;;
esac
