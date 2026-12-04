# side SIDE COURSE: the side's entries and topics, messages, policies, jobs and stream items
side() {
  local s=$1 c=$2
  local users="u.name ~ '^(teacher|sone|stwo|outsider)$s\$'"
  local strip="sed -E s/(teacher|sone|stwo|outsider|Course|Unpub|Group|Topic|Ann|GTopic|Projects|Plan)\\s?$s\\b/\\1/g"
  q "SELECT t.title, t.type, t.workflow_state, t.context_type, (SELECT name FROM users WHERE id = t.user_id), (SELECT count(*) FROM discussion_entries e WHERE e.discussion_topic_id = t.id) FROM discussion_topics t JOIN users u ON u.id = t.user_id WHERE $users ORDER BY t.id" | $strip
  q "SELECT u.name, m.\"to\", m.subject, m.delay_for, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.workflow_state, m.notification_name,
       regexp_replace(m.url, '[0-9]+', 'N', 'g'), m.from_name, m.reply_to_name, m.to_email, m.root_account_id IS NOT NULL, m.context_type, m.tableoid::regclass,
       regexp_replace(m.body, '[0-9]+', 'N', 'g'), regexp_replace(m.html_body, '[0-9]+', 'N', 'g')
     FROM messages m JOIN users u ON u.id = m.user_id WHERE $users ORDER BY u.name, m.notification_name, m.id" | $strip
  q "SELECT u.name, cc.path, n.name, p.frequency FROM notification_policies p JOIN notifications n ON n.id = p.notification_id JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id WHERE $users ORDER BY u.name, n.name, p.id" | $strip
  q "SELECT j.tag, j.priority, j.queue, round(extract(epoch FROM j.run_at - j.created_at)), regexp_replace(j.handler, '[0-9]+', 'N', 'g') FROM delayed_jobs j WHERE j.tag LIKE 'MessageDispatcher%' AND EXISTS (SELECT 1 FROM messages m JOIN users u ON u.id = m.user_id WHERE $users AND j.handler ~ ('(Message |id: )' || m.id || E'\n')) ORDER BY j.id"
  q "SELECT u.name, si.asset_type, si.context_type, si.notification_category, sii.workflow_state, sii.hidden, regexp_replace(regexp_replace(si.data, '[0-9]{4}-[0-9]{2}-[0-9]{2}[ T][0-9:.]+( ?Z|[+-][0-9:]+)?', 'T', 'g'), '[0-9]+', 'N', 'g')
     FROM stream_item_instances sii JOIN stream_items si ON si.id = sii.stream_item_id JOIN users u ON u.id = sii.user_id WHERE $users ORDER BY u.name, si.asset_type, si.id" | $strip |
    # a pre-existing difference, the same with no notifications: Rust writes the
    # topic data's times as plain times where Rails has TimeWithZone objects
    perl -0pe 's/ !ruby\/object:ActiveSupport::TimeWithZone\n\s+utc: [^\n]*\n\s+zone: [^\n]*\n(\s+name: [^\n]*\n)?\s+time: [^\n]*/ T/g; s/lti_id: \S+/lti_id: X/g' 
}
