#!/usr/bin/env bash
# Snapshot, restore, or print the rows `pages` writes touch, in slot SLOT's DB.
set -euo pipefail
db=canvas_test_${SLOT:-6}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS pages_snap CASCADE; CREATE SCHEMA pages_snap;
CREATE TABLE pages_snap.wikis AS SELECT * FROM public.wikis;
CREATE TABLE pages_snap.wiki_pages AS SELECT * FROM public.wiki_pages;
CREATE TABLE pages_snap.wiki_page_lookups AS SELECT * FROM public.wiki_page_lookups;
CREATE TABLE pages_snap.versions AS SELECT * FROM public.versions;
CREATE TABLE pages_snap.block_editors AS SELECT * FROM public.block_editors;
CREATE TABLE pages_snap.a11y_scans AS SELECT * FROM public.accessibility_resource_scans;
CREATE TABLE pages_snap.a11y_issues AS SELECT * FROM public.accessibility_issues;
CREATE TABLE pages_snap.page_comments AS SELECT * FROM public.page_comments;
CREATE TABLE pages_snap.courses_dv AS SELECT id, default_view, wiki_id FROM public.courses;
CREATE TABLE pages_snap.groups_dv AS SELECT id, wiki_id FROM public.groups;
CREATE TABLE pages_snap.seqs AS
  SELECT 'wikis_id_seq'::text AS s, last_value, is_called FROM public.wikis_id_seq
  UNION ALL SELECT 'wiki_pages_id_seq', last_value, is_called FROM public.wiki_pages_id_seq
  UNION ALL SELECT 'wiki_page_lookups_id_seq', last_value, is_called FROM public.wiki_page_lookups_id_seq
  UNION ALL SELECT 'versions_id_seq', last_value, is_called FROM public.versions_id_seq
  UNION ALL SELECT 'block_editors_id_seq', last_value, is_called FROM public.block_editors_id_seq
  UNION ALL SELECT 'accessibility_resource_scans_id_seq', last_value, is_called FROM public.accessibility_resource_scans_id_seq
  UNION ALL SELECT 'accessibility_issues_id_seq', last_value, is_called FROM public.accessibility_issues_id_seq
  UNION ALL SELECT 'page_comments_id_seq', last_value, is_called FROM public.page_comments_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.page_comments;
DELETE FROM public.accessibility_issues;
DELETE FROM public.accessibility_resource_scans;
DELETE FROM public.block_editors;
DELETE FROM public.versions;
DELETE FROM public.wiki_page_lookups;
DELETE FROM public.wiki_pages;
DELETE FROM public.wikis;
INSERT INTO public.wikis SELECT * FROM pages_snap.wikis;
INSERT INTO public.wiki_pages SELECT * FROM pages_snap.wiki_pages;
INSERT INTO public.wiki_page_lookups SELECT * FROM pages_snap.wiki_page_lookups;
INSERT INTO public.versions SELECT * FROM pages_snap.versions;
INSERT INTO public.block_editors SELECT * FROM pages_snap.block_editors;
INSERT INTO public.accessibility_resource_scans SELECT * FROM pages_snap.a11y_scans;
INSERT INTO public.accessibility_issues SELECT * FROM pages_snap.a11y_issues;
INSERT INTO public.page_comments SELECT * FROM pages_snap.page_comments;
UPDATE public.courses c SET default_view = s.default_view, wiki_id = s.wiki_id FROM pages_snap.courses_dv s WHERE c.id = s.id;
UPDATE public.groups g SET wiki_id = s.wiki_id FROM pages_snap.groups_dv s WHERE g.id = s.id;
SELECT setval('public.' || s, last_value, is_called) FROM pages_snap.seqs \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'wiki', w.id, COALESCE(w.front_page_url, ''), COALESCE(w.has_no_front_page::text, '')
FROM public.wikis w ORDER BY w.id;
SELECT 'wp', p.id, p.wiki_id, COALESCE(p.title, ''), COALESCE(p.url, ''), COALESCE(p.body, ''),
  p.workflow_state, COALESCE(p.user_id::text, ''), COALESCE(p.editing_roles, ''),
  COALESCE(to_char(p.todo_date, 'YYYY-MM-DD"T"HH24:MI:SS'), '')
FROM public.wiki_pages p ORDER BY p.id;
SELECT 'ver', v.versionable_id, v.number
FROM public.versions v WHERE v.versionable_type = 'WikiPage' ORDER BY v.versionable_id, v.number;
SELECT 'scan', s.wiki_page_id, s.workflow_state, s.issue_count, COALESCE(s.error_message, '')
FROM public.accessibility_resource_scans s ORDER BY s.id;
SELECT 'issue', i.wiki_page_id, i.rule_type, COALESCE(i.node_path, ''), i.workflow_state
FROM public.accessibility_issues i ORDER BY i.id;
SELECT 'comment', c.id, c.page_id, COALESCE(c.user_id::text, ''), COALESCE(c.message, '')
FROM public.page_comments c ORDER BY c.id;
SQL
;;
esac
