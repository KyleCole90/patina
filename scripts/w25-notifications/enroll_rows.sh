# side SIDE: this side's enrollments, messages, delayed messages, policies and jobs, normalized
side() {
  local s=$1
  local users="SELECT id FROM users WHERE name ~ '$s\$'"
  local fix="s/\b(teacher|teachertwo|limited|invone|invtwo|prereg|act|quiet|obs|selfie|euone|eutwo|offeree|resend)$s\b/\1/g; s/(Course|Self|Offer) $s/\1/g; s/invitation=[A-Za-z0-9]+/invitation=U/g; s#/register/[A-Za-z0-9]+#/register/CODE#g"
  q "SELECT u.name, e.type, e.workflow_state, es.state, c.name FROM enrollments e JOIN users u ON u.id = e.user_id JOIN courses c ON c.id = e.course_id LEFT JOIN enrollment_states es ON es.enrollment_id = e.id WHERE e.user_id IN ($users) ORDER BY u.name, e.type, c.name" | sed -E "$fix"
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.path_type, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass, regexp_replace(m.body, '/(courses|users)/[0-9]+', '/\\1/N', 'g'), regexp_replace(m.html_body, '/(courses|users)/[0-9]+', '/\\1/N', 'g'), m.reply_to_name
     FROM messages m JOIN users u ON u.id = m.user_id WHERE m.user_id IN ($users) ORDER BY m.id" | sed -E "$fix"
  q "SELECT cc.path, d.frequency, d.workflow_state, d.context_type, d.name_of_topic, regexp_replace(d.link, '[0-9]+', 'N', 'g'), d.summary, d.send_at, (SELECT name FROM notifications WHERE id = d.notification_id), d.root_account_id IS NOT NULL FROM delayed_messages d JOIN communication_channels cc ON cc.id = d.communication_channel_id WHERE cc.user_id IN ($users) ORDER BY d.id" | sed -E "$fix"
  q "SELECT cc.path, (SELECT name FROM notifications WHERE id = p.notification_id), p.frequency FROM notification_policies p JOIN communication_channels cc ON cc.id = p.communication_channel_id WHERE cc.user_id IN ($users) ORDER BY p.id" | sed -E "$fix"
  q "SELECT j.tag, j.priority, j.queue, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id IN ($users) AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
  q "SELECT cc.path, cc.workflow_state, cc.root_account_ids IS NOT NULL FROM communication_channels cc WHERE cc.user_id IN ($users) ORDER BY cc.path" | sed -E "$fix"
}
