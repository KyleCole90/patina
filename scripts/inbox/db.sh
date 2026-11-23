#!/usr/bin/env bash
# Snapshot, restore, or print the rows inbox writes touch, in slot SLOT's DB.
set -euo pipefail
db=canvas_test_${SLOT:-5}
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d "$db" -v ON_ERROR_STOP=1 -qAt "$@"; }
case $1 in
snap) psql <<'SQL'
DROP SCHEMA IF EXISTS inbox_snap CASCADE; CREATE SCHEMA inbox_snap;
CREATE TABLE inbox_snap.convs AS SELECT * FROM public.conversations;
CREATE TABLE inbox_snap.parts AS SELECT * FROM public.conversation_participants;
CREATE TABLE inbox_snap.msgs AS SELECT * FROM public.conversation_messages;
CREATE TABLE inbox_snap.mparts AS SELECT * FROM public.conversation_message_participants;
CREATE TABLE inbox_snap.batches AS SELECT * FROM public.conversation_batches;
CREATE TABLE inbox_snap.folders AS SELECT * FROM public.folders;
CREATE TABLE inbox_snap.attachments AS SELECT * FROM public.attachments;
CREATE TABLE inbox_snap.att_assocs AS SELECT * FROM public.attachment_associations;
CREATE TABLE inbox_snap.media_objs AS SELECT * FROM public.media_objects;
CREATE TABLE inbox_snap.users AS SELECT id, unread_conversations_count, preferences FROM public.users;
CREATE TABLE inbox_snap.seqs AS
  SELECT 'conversations_id_seq'::text AS s, last_value, is_called FROM public.conversations_id_seq
  UNION ALL SELECT 'conversation_participants_id_seq', last_value, is_called FROM public.conversation_participants_id_seq
  UNION ALL SELECT 'conversation_messages_id_seq', last_value, is_called FROM public.conversation_messages_id_seq
  UNION ALL SELECT 'conversation_message_participants_id_seq', last_value, is_called FROM public.conversation_message_participants_id_seq
  UNION ALL SELECT 'conversation_batches_id_seq', last_value, is_called FROM public.conversation_batches_id_seq
  UNION ALL SELECT 'folders_id_seq', last_value, is_called FROM public.folders_id_seq
  UNION ALL SELECT 'attachments_id_seq', last_value, is_called FROM public.attachments_id_seq
  UNION ALL SELECT 'attachment_associations_id_seq', last_value, is_called FROM public.attachment_associations_id_seq
  UNION ALL SELECT 'media_objects_id_seq', last_value, is_called FROM public.media_objects_id_seq;
SQL
;;
restore) psql <<'SQL'
BEGIN; SET LOCAL session_replication_role = replica;
DELETE FROM public.conversation_message_participants;
DELETE FROM public.conversation_messages;
DELETE FROM public.conversation_participants;
DELETE FROM public.conversations;
DELETE FROM public.conversation_batches;
DELETE FROM public.attachment_associations;
DELETE FROM public.attachments;
DELETE FROM public.media_objects;
DELETE FROM public.folders;
INSERT INTO public.conversations SELECT * FROM inbox_snap.convs;
INSERT INTO public.conversation_participants SELECT * FROM inbox_snap.parts;
INSERT INTO public.conversation_messages SELECT * FROM inbox_snap.msgs;
INSERT INTO public.conversation_message_participants SELECT * FROM inbox_snap.mparts;
INSERT INTO public.conversation_batches SELECT * FROM inbox_snap.batches;
INSERT INTO public.folders SELECT * FROM inbox_snap.folders;
INSERT INTO public.attachments SELECT * FROM inbox_snap.attachments;
INSERT INTO public.attachment_associations SELECT * FROM inbox_snap.att_assocs;
INSERT INTO public.media_objects SELECT * FROM inbox_snap.media_objs;
UPDATE public.users u
  SET unread_conversations_count = s.unread_conversations_count,
      preferences = s.preferences
  FROM inbox_snap.users s WHERE u.id = s.id;
SELECT setval('public.' || s, last_value, is_called) FROM inbox_snap.seqs \g /dev/null
COMMIT;
SQL
;;
state) psql <<'SQL'
SELECT 'conv', c.id, COALESCE(c.subject, ''), COALESCE(c.context_type, ''), COALESCE(c.context_id, 0), COALESCE(c.private_hash, ''), COALESCE(c.root_account_ids, '')
FROM public.conversations c ORDER BY c.id;
SELECT 'part', p.conversation_id, p.user_id, p.workflow_state, p.subscribed,
  COALESCE(p.tags, ''), p.message_count,
  (p.last_message_at IS NOT NULL), (p.last_authored_at IS NOT NULL),
  p.has_attachments, p.has_media_objects,
  COALESCE(p.label, ''), COALESCE(p.root_account_ids, ''), COALESCE(p.private_hash, '')
FROM public.conversation_participants p ORDER BY p.conversation_id, p.user_id;
SELECT 'msg', m.id, COALESCE(m.conversation_id, 0), COALESCE(m.author_id, 0), m.generated,
  m.body, COALESCE(m.has_attachments, false), COALESCE(m.has_media_objects, false),
  COALESCE(m.forwarded_message_ids, ''), COALESCE(m.context_type, ''), COALESCE(m.context_id, 0)
FROM public.conversation_messages m ORDER BY m.id;
SELECT 'mpart', mp.conversation_message_id, mp.conversation_participant_id, mp.user_id, mp.workflow_state,
  (mp.deleted_at IS NOT NULL)
FROM public.conversation_message_participants mp ORDER BY mp.conversation_message_id, mp.user_id;
SELECT 'folder', f.context_type, f.context_id, f.name, f.full_name, f.workflow_state
FROM public.folders f WHERE f.name = 'conversation attachments' ORDER BY f.context_type, f.context_id;
SELECT 'att_assoc', aa.context_type, aa.context_id, aa.attachment_id
FROM public.attachment_associations aa WHERE aa.context_type = 'ConversationMessage'
ORDER BY aa.context_id, aa.attachment_id;
SELECT 'media_obj', mo.media_id, COALESCE(mo.media_type, ''), COALESCE(mo.title, ''), COALESCE(mo.user_id, 0)
FROM public.media_objects mo ORDER BY mo.media_id;
SELECT 'uunread', u.id, COALESCE(u.unread_conversations_count, 0)
FROM public.users u ORDER BY u.id;
SQL
;;
esac
