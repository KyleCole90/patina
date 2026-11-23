#!/usr/bin/env bash
# Snapshot, restore, or print the rows grading-config writes touch, in the
# slot DB: `db.sh snap|restore|state`. The snapshot lives in schema
# gc_snap, which the spec harness never empties.
set -euo pipefail
db=canvas_test_${SLOT:-5}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS gc_snap CASCADE; CREATE SCHEMA gc_snap;
CREATE TABLE gc_snap.gs AS SELECT * FROM public.grading_standards;
CREATE TABLE gc_snap.acct AS SELECT id, grading_standard_id, updated_at FROM public.accounts;
CREATE TABLE gc_snap.seq AS SELECT last_value FROM public.grading_standards_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.grading_standards; INSERT INTO public.grading_standards SELECT * FROM gc_snap.gs;
UPDATE public.accounts a SET grading_standard_id = s.grading_standard_id, updated_at = s.updated_at
  FROM gc_snap.acct s WHERE a.id = s.id;
SELECT setval('public.grading_standards_id_seq', (SELECT last_value FROM gc_snap.seq)) IS NOT NULL AS ok \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'gs', g.id, g.title, g.data, g.context_id, g.context_type, g.user_id, g.usage_count, g.context_code,
  g.workflow_state, g.migration_id, g.version, g.root_account_id, g.points_based, g.scaling_factor,
  CASE WHEN s.id IS NULL THEN 'new:' || (g.created_at = g.updated_at)::text
       ELSE 'touched:' || (g.updated_at IS DISTINCT FROM s.updated_at)::text END
FROM public.grading_standards g LEFT JOIN gc_snap.gs s ON s.id = g.id ORDER BY g.id;
SELECT 'acct', a.id, a.grading_standard_id, (a.updated_at IS DISTINCT FROM s.updated_at)
FROM public.accounts a JOIN gc_snap.acct s ON s.id = a.id ORDER BY a.id;
SQL
;;
esac
