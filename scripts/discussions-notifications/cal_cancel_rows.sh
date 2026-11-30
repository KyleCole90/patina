# side SIDE COURSE_ID: messages, policies and jobs for this side's appointment groups
side() {
  local s=$1 c=$2
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, m.dispatch_at - m.created_at, m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass,
       regexp_replace(regexp_replace(m.body, '[0-9]{3,}', 'N', 'g'), 'Course [ab]', 'C', 'g'), regexp_replace(regexp_replace(m.html_body, '[0-9]{3,}', 'N', 'g'), 'Course [ab]', 'C', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id JOIN calendar_events e ON e.id = m.context_id AND m.context_type = 'CalendarEvent'
     JOIN calendar_events p ON p.id = e.parent_calendar_event_id JOIN appointment_group_contexts agc ON agc.appointment_group_id = p.context_id
     WHERE agc.context_id = $c ORDER BY m.id" | sed -E "s/(me|teacher|other)$s/\1/g; s/Course $s/C/g; s/appointment_groups\/[0-9]+/appointment_groups\/N/g"
  q "SELECT u.name, p.frequency FROM notification_policies p JOIN communication_channels c ON c.id = p.communication_channel_id JOIN users u ON u.id = c.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $c ORDER BY u.name" | sed -E "s/(me|teacher|other)$s/\1/g"
  q "SELECT j.tag, j.priority, j.max_attempts, j.run_at - j.created_at, regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN users u ON u.id = m.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $c AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
  q "SELECT e.workflow_state, e.title FROM calendar_events e JOIN calendar_events p ON p.id = e.parent_calendar_event_id JOIN appointment_group_contexts agc ON agc.appointment_group_id = p.context_id WHERE agc.context_id = $c ORDER BY e.id"
}
