# side SIDE USER_ID COURSE_ID: the topic's and assignment's dates and states
side() {
  local c=$3
  q "SELECT t.title, t.workflow_state, t.locked, t.delayed_post_at, t.lock_at, t.unlock_at, a.workflow_state, a.unlock_at, a.lock_at, a.due_at FROM discussion_topics t JOIN assignments a ON a.id = t.assignment_id WHERE t.context_id = $c ORDER BY t.id" | sed "s/^g [ab]|/g|/"
  q "SELECT count(*) FROM versions v JOIN assignments a ON a.id = v.versionable_id AND v.versionable_type = 'Assignment' WHERE a.context_id = $c"
  q "SELECT count(*) FROM error_reports"
}
