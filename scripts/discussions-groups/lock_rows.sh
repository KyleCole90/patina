# side SIDE COURSE_ID: topics and their assignments
side() {
  local s=$1 c=$2
  q "SELECT t.title, t.locked, t.workflow_state, t.lock_at, t.delayed_post_at, a.workflow_state, a.points_possible, a.due_at, a.lock_at FROM discussion_topics t LEFT JOIN assignments a ON a.id = t.assignment_id WHERE t.context_type = 'Course' AND t.context_id = $c ORDER BY 1"
}
