#!/usr/bin/env bash
# Snapshot, restore, or print the rows polls-ai writes touch, in slot SLOT's DB.
set -euo pipefail
db=canvas_test_${SLOT:-4}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS polls_ai_snap CASCADE; CREATE SCHEMA polls_ai_snap;
CREATE TABLE polls_ai_snap.polls AS SELECT * FROM public.polling_polls;
CREATE TABLE polls_ai_snap.choices AS SELECT * FROM public.polling_poll_choices;
CREATE TABLE polls_ai_snap.sessions AS SELECT * FROM public.polling_poll_sessions;
CREATE TABLE polls_ai_snap.subs AS SELECT * FROM public.polling_poll_submissions;
CREATE TABLE polls_ai_snap.ai_exp AS SELECT * FROM public.ai_experiences;
CREATE TABLE polls_ai_snap.ai_conv AS SELECT * FROM public.ai_conversations;
CREATE TABLE polls_ai_snap.seqs AS
  SELECT 'polling_polls_id_seq'::text AS s, last_value, is_called FROM public.polling_polls_id_seq
  UNION ALL SELECT 'polling_poll_choices_id_seq', last_value, is_called FROM public.polling_poll_choices_id_seq
  UNION ALL SELECT 'polling_poll_sessions_id_seq', last_value, is_called FROM public.polling_poll_sessions_id_seq
  UNION ALL SELECT 'polling_poll_submissions_id_seq', last_value, is_called FROM public.polling_poll_submissions_id_seq
  UNION ALL SELECT 'ai_experiences_id_seq', last_value, is_called FROM public.ai_experiences_id_seq
  UNION ALL SELECT 'ai_conversations_id_seq', last_value, is_called FROM public.ai_conversations_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.polling_poll_submissions;
DELETE FROM public.polling_poll_sessions;
DELETE FROM public.polling_poll_choices;
DELETE FROM public.polling_polls;
DELETE FROM public.ai_conversations;
DELETE FROM public.ai_experiences;
INSERT INTO public.polling_polls SELECT * FROM polls_ai_snap.polls;
INSERT INTO public.polling_poll_choices SELECT * FROM polls_ai_snap.choices;
INSERT INTO public.polling_poll_sessions SELECT * FROM polls_ai_snap.sessions;
INSERT INTO public.polling_poll_submissions SELECT * FROM polls_ai_snap.subs;
INSERT INTO public.ai_experiences SELECT * FROM polls_ai_snap.ai_exp;
INSERT INTO public.ai_conversations SELECT * FROM polls_ai_snap.ai_conv;
SELECT setval('public.' || s, last_value, is_called) FROM polls_ai_snap.seqs \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'poll', id, user_id, question, description FROM public.polling_polls ORDER BY id;
SELECT 'choice', id, poll_id, text, is_correct, position FROM public.polling_poll_choices ORDER BY id;
SELECT 'session', id, poll_id, course_id, course_section_id, is_published, has_public_results FROM public.polling_poll_sessions ORDER BY id;
SELECT 'sub', id, poll_id, poll_session_id, poll_choice_id, user_id FROM public.polling_poll_submissions ORDER BY id;
SELECT 'ai_exp', id, course_id, root_account_id, account_id, title, description, facts, learning_objective, pedagogical_guidance, workflow_state, context_index_status FROM public.ai_experiences ORDER BY id;
SELECT 'ai_conv', id, course_id, user_id, ai_experience_id, llm_conversation_id, workflow_state FROM public.ai_conversations ORDER BY id;
SQL
;;
esac
