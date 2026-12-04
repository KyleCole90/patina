# side SIDE AG_ID: the group's slots and reservations, their messages, policies and jobs
side() {
  local s=$1 g=$2
  q "SELECT e.title, e.workflow_state, e.context_type, regexp_replace(e.context_code, '[0-9]+', 'N'), e.comments, (SELECT name FROM users WHERE id = e.user_id) FROM calendar_events e LEFT JOIN calendar_events p ON p.id = e.parent_calendar_event_id WHERE (e.context_type = 'AppointmentGroup' AND e.context_id = $g) OR (p.context_type = 'AppointmentGroup' AND p.context_id = $g) ORDER BY e.id" | sed -E "s/(teacher|student|other)$s/\1/g"
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass,
       regexp_replace(m.body, '/(appointment_groups)/[0-9]+\\?event_id=[0-9]+', '/\\1/N', 'g'), regexp_replace(m.html_body, '/(appointment_groups)/[0-9]+\\?event_id=[0-9]+', '/\\1/N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id JOIN calendar_events e ON e.id = m.context_id AND m.context_type = 'CalendarEvent' JOIN calendar_events p ON p.id = e.parent_calendar_event_id
     WHERE p.context_type = 'AppointmentGroup' AND p.context_id = $g ORDER BY m.id" | sed -E "s/(teacher|student|other)$s/\1/g; s/Course $s/Course/g"
  q "SELECT u.name, cc.path, p.frequency FROM notification_policies p JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id WHERE u.name ~ '$s\$' ORDER BY p.id" | sed -E "s/(teacher|student|other)$s/\1/g"
  q "SELECT j.tag, j.priority, j.queue, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN calendar_events e ON e.id = m.context_id AND m.context_type = 'CalendarEvent' JOIN calendar_events p ON p.id = e.parent_calendar_event_id WHERE p.context_id = $g AND p.context_type = 'AppointmentGroup' AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
}
