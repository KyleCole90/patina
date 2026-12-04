# side SIDE COURSE_ID UNPUB_ID: the groups, slots, messages, policies and jobs.
# Messages are sorted by recipient name: both servers write them in the users
# heap order (DelayedNotification's User.where, no ORDER BY), which differs
# between the a and b fixtures; heap_order checks that per side.
side() {
  local s=$1 c=$2 u=$3
  q "SELECT g.title, g.workflow_state, g.start_at, g.end_at, g.participants_per_appointment FROM appointment_groups g JOIN appointment_group_contexts x ON x.appointment_group_id = g.id WHERE x.context_id IN ($c, $u) ORDER BY g.id"
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass,
       regexp_replace(m.body, '/(appointment_groups)/[0-9]+', '/\\1/N', 'g'), regexp_replace(m.html_body, '/(appointment_groups)/[0-9]+', '/\\1/N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id JOIN appointment_group_contexts x ON x.appointment_group_id = m.context_id AND m.context_type = 'AppointmentGroup'
     WHERE x.context_id IN ($c, $u) ORDER BY m.context_id, u.name" | sed -E "s/(teacher|student|other|observer)$s/\1/g; s/(Course|Unpub) $s/\1/g"
  q "SELECT u.name, cc.path, p.frequency FROM notification_policies p JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id WHERE u.name ~ '$s\$' ORDER BY p.id" | sed -E "s/(teacher|student|other|observer)$s/\1/g"
  q "SELECT j.tag, j.priority, j.queue, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN appointment_group_contexts x ON x.appointment_group_id = m.context_id AND m.context_type = 'AppointmentGroup' WHERE x.context_id IN ($c, $u) AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
}
heap_order() {
  local s=$1
  # the recipients of each group in message id order, against the users heap order
  q "SELECT string_agg(u.name, ',' ORDER BY m.id) FROM messages m JOIN users u ON u.id = m.user_id WHERE m.context_type = 'AppointmentGroup' AND u.name ~ '$s\$' GROUP BY m.context_id ORDER BY m.context_id LIMIT 1"
  q "SELECT string_agg(name, ',') FROM (SELECT name FROM users WHERE name ~ '^(student|other|observer)$s\$') x"
}
