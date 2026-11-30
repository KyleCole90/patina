# side SIDE COURSE_ID: the course's events, messages, policies and jobs
side() {
  local s=$1 c=$2
  q "SELECT e.title, e.start_at, e.end_at, e.workflow_state, e.series_head FROM calendar_events e WHERE e.context_type = 'Course' AND e.context_id = $c ORDER BY e.id"
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass, e.title,
       regexp_replace(m.body, '/(courses|calendar_events)/[0-9]+', '/\\1/N', 'g'), regexp_replace(m.html_body, '/(courses|calendar_events)/[0-9]+', '/\\1/N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id JOIN calendar_events e ON e.id = m.context_id AND m.context_type = 'CalendarEvent'
     WHERE e.context_id = $c ORDER BY e.id, u.name" | sed -E "s/(teacher|student)$s/\1/g; s/Course $s/C/g"
  q "SELECT u.name, p.frequency FROM notification_policies p JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $c ORDER BY 1" | sed -E "s/(teacher|student)$s/\1/g"
  q "SELECT j.tag, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN calendar_events e ON e.id = m.context_id WHERE e.context_id = $c AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
}
