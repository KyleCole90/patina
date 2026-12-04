# side SIDE COURSE_ID UNPUB_ID: the courses' events, messages, policies and jobs
side() {
  local s=$1 c=$2 u=$3
  q "SELECT e.title, e.start_at, e.end_at, e.workflow_state, e.all_day FROM calendar_events e WHERE e.context_type = 'Course' AND e.context_id IN ($c, $u) ORDER BY e.id" | sed -E "s/ $s / X /"
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass, e.title,
       regexp_replace(m.body, '/(courses|calendar_events)/[0-9]+', '/\\1/N', 'g'), regexp_replace(m.html_body, '/(courses|calendar_events)/[0-9]+', '/\\1/N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id JOIN calendar_events e ON e.id = m.context_id AND m.context_type = 'CalendarEvent'
     WHERE e.context_id IN ($c, $u) ORDER BY m.id" | sed -E "s/(teacher|student|other)$s/\1/g; s/(Course|Unpub) $s/\1/g"
  q "SELECT u.name, cc.path, p.frequency FROM notification_policies p JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id WHERE u.name ~ '$s\$' ORDER BY p.id" | sed -E "s/(teacher|student|other)$s/\1/g"
  q "SELECT j.tag, j.priority, j.queue, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN calendar_events e ON e.id = m.context_id WHERE e.context_id IN ($c, $u) AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
}
