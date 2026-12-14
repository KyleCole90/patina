# side SIDE: this side's messages, policies and jobs, normalized
side() {
  local s=$1
  local users="SELECT id FROM users WHERE name ~ '$s\$'"
  local fix="s/\b(teacher|ta|designer|stone|sttwo)$s\b/\1/g; s/(Course|Group|Draft|S1|S2|Cat) $s\b/\1/g"
  q "SELECT u.name, m.\"to\", m.subject, m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.context_type, regexp_replace(m.body, '/(courses|groups|discussion_topics|announcements)/[0-9]+', '/\\1/N', 'g'), regexp_replace(m.html_body, '/(courses|groups|discussion_topics|announcements)/[0-9]+', '/\\1/N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id WHERE m.user_id IN ($users) ORDER BY m.notification_name, u.name, m.subject" | sed -E "$fix"
  q "SELECT cc.path, (SELECT name FROM notifications WHERE id = p.notification_id), p.frequency FROM notification_policies p JOIN communication_channels cc ON cc.id = p.communication_channel_id WHERE cc.user_id IN ($users) ORDER BY 2, 1" | sed -E "$fix"
  q "SELECT j.tag, j.priority, j.queue, regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id IN ($users) AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
}
