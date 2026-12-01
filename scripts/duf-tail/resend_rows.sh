# side SIDE OWNER OTHER: the users' channels, messages, policies and the jobs naming those messages
side() {
  local s=$1 o=$2 x=$3
  q "SELECT c.path, c.path_type, c.workflow_state, c.confirmation_sent_count, c.bounce_count, c.updated_at > c.created_at, c.root_account_ids FROM communication_channels c WHERE c.user_id IN ($o, $x) ORDER BY c.id" | sed -E "s/$s@/@/; s/801123555[56]@/8011235550@/"
  q "SELECT (to_jsonb(m) - ARRAY['id','created_at','updated_at','dispatch_at','user_id','communication_channel_id','context_id','notification_id','root_account_id'])::text, round(extract(epoch FROM m.dispatch_at - m.created_at)), m.context_id = m.communication_channel_id FROM messages m WHERE m.user_id IN ($o, $x) ORDER BY m.id" | sed -E "s/(owner|other|active|bounce|limit)$s@/\1@/g; s/801123555[56]@/8011235550@/g; s/(Owner|Other) $s/\1/g; s#register/[A-Za-z0-9]+#register/CODE#g; s/code [A-Za-z0-9]+ for/code CODE for/g"
  q "SELECT c.path, n.name, p.frequency FROM notification_policies p JOIN communication_channels c ON c.id = p.communication_channel_id JOIN notifications n ON n.id = p.notification_id WHERE c.user_id IN ($o, $x) ORDER BY p.id" | sed -E "s/$s@/@/"
  q "SELECT j.tag, j.priority, j.queue, regexp_replace(j.handler, 'Message [0-9]+', 'Message N', 'g'), round(extract(epoch FROM j.run_at - j.created_at)) FROM delayed_jobs j WHERE j.handler ~ ('Message (' || (SELECT coalesce(string_agg(id::text, '|'), '0') FROM messages WHERE user_id IN ($o, $x)) || ')\n') ORDER BY j.id"
}
