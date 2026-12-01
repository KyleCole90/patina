# side SIDE COURSE_ID: messages, policies, stream items, conference rows and jobs for the course
side() {
  local s=$1 c=$2
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass,
       regexp_replace(m.body, '/courses/[0-9]+', '/courses/N', 'g'), regexp_replace(m.html_body, '/courses/[0-9]+', '/courses/N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id JOIN web_conferences w ON w.id = m.context_id AND m.context_type = 'WebConference'
     WHERE w.context_id = $c ORDER BY u.name" | sed -E "s/(teacher|student)$s/\1/g; s/Course $s/C/g"
  q "SELECT u.name, n.name, p.frequency FROM notification_policies p JOIN notifications n ON n.id = p.notification_id JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $c ORDER BY 1, 2" | sed -E "s/(teacher|student)$s/\1/g"
  q "SELECT si.asset_type, (SELECT count(*) FROM stream_item_instances i WHERE i.stream_item_id = si.id) FROM stream_items si WHERE si.context_type = 'Course' AND si.context_id = $c ORDER BY si.id"
  q "SELECT w.conference_type, w.title, (SELECT string_agg(p.participation_type, ',' ORDER BY p.participation_type) FROM web_conference_participants p WHERE p.web_conference_id = w.id) FROM web_conferences w WHERE w.context_type = 'Course' AND w.context_id = $c ORDER BY w.id"
  q "SELECT j.tag, j.priority, j.max_attempts, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN web_conferences w ON w.id = m.context_id AND m.context_type = 'WebConference' WHERE w.context_id = $c AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
}
