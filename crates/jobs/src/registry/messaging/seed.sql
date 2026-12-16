INSERT INTO users (id,workflow_state,created_at,updated_at,unread_conversations_count)
SELECT id,'registered','2026-01-01','2026-01-01',9 FROM generate_series(281601,281603) id;
INSERT INTO conversations (id) VALUES (281601),(281602);
INSERT INTO conversation_messages (id,updated_at) VALUES (281601,'2026-01-01');
INSERT INTO conversation_participants (conversation_id,user_id,workflow_state,last_message_at) VALUES
(281601,281601,'unread','2026-01-01'),(281602,281601,'unread','2026-01-01'),
(281601,281602,'read','2026-01-01'),(281602,281602,'unread',null),
(281602,281603,'unread','2026-01-01');
INSERT INTO conversation_batches (id,user_id,root_conversation_message_id,workflow_state,created_at,updated_at) VALUES
(281601,281601,281601,'sent','2025-01-01','2025-01-01'),
(281602,281601,281601,'sending','2025-01-01','2025-01-01'),
(281603,281601,281601,'sent','2025-01-01','2026-04-03');
INSERT INTO delayed_messages (id,workflow_state,send_at,root_account_id) VALUES
(281601,'pending','2025-01-01',null),(281602,'pending','2026-04-03',null),
(281603,'pending','2026-07-02',null),(281604,'sent','2026-06-01',null),
(281605,'pending','2026-06-30',null),(281606,'pending','2026-06-30',2);
