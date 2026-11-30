# side SIDE COURSE_ID: messages, policies, stream items and conference rows for the course
side() {
  local s=$1 c=$2
  q "SELECT count(*) FROM messages m JOIN users u ON u.id = m.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $c"
  q "SELECT u.name, p.frequency FROM notification_policies p JOIN communication_channels cc ON cc.id = p.communication_channel_id JOIN users u ON u.id = cc.user_id JOIN enrollments e ON e.user_id = u.id WHERE e.course_id = $c ORDER BY 1" | sed -E "s/(teacher|student)$s/\1/g"
  q "SELECT si.asset_type, (SELECT count(*) FROM stream_item_instances i WHERE i.stream_item_id = si.id) FROM stream_items si WHERE si.context_type = 'Course' AND si.context_id = $c ORDER BY si.id"
  q "SELECT w.conference_type, w.title, w.ended_at IS NULL, (SELECT count(*) FROM web_conference_participants p WHERE p.web_conference_id = w.id) FROM web_conferences w WHERE w.context_type = 'Course' AND w.context_id = $c ORDER BY w.id"
  q "SELECT tag, count(*) FROM delayed_jobs WHERE tag LIKE 'MessageDispatcher%' GROUP BY 1"
}
