# side SIDE COURSE_ID: the course's topics, messages, policies and jobs
# Messages sort by topic then recipient: Rails loads recipients with User.where(id:) (no ORDER BY), so
# their order follows each twin's heap layout (it differs even for requests Rust proxies to Rails).
side() {
  local s=$1 c=$2
  q "SELECT t.type, t.title, t.message, t.workflow_state, t.locked, t.delayed_post_at, t.is_section_specific, t.editor_id IS NOT NULL FROM discussion_topics t WHERE t.context_type = 'Course' AND t.context_id = $c ORDER BY t.id"
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name, regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass,
       regexp_replace(m.body, '/(courses|announcements)/[0-9]+', '/\\1/N', 'g'), regexp_replace(m.html_body, '/(courses|announcements)/[0-9]+', '/\\1/N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id JOIN discussion_topics t ON t.id = m.context_id AND m.context_type = 'DiscussionTopic'
     WHERE t.context_id = $c ORDER BY t.id, u.name" | sed -E "s/(teacher|someone|other|quiet)$s/\1/g; s/Course $s/C/g"
  q "SELECT u.name, n.name, p.frequency FROM notification_policies p JOIN notifications n ON n.id = p.notification_id JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $c ORDER BY 1, 2" | sed -E "s/(teacher|someone|other|quiet)$s/\1/g"
  q "SELECT j.tag, j.priority, j.max_attempts, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN discussion_topics t ON t.id = m.context_id WHERE t.context_id = $c AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
  q "SELECT si.asset_type, (SELECT count(*) FROM stream_item_instances i WHERE i.stream_item_id = si.id) FROM stream_items si WHERE si.context_type = 'Course' AND si.context_id = $c ORDER BY si.id"
}
