# side SIDE COURSE_ID: enrollments, their states, submissions and group memberships
side() {
  local s=$1 c=$2
  q "SELECT u.name, e.type, e.workflow_state, es.state, es.state_is_current, es.state_valid_until FROM enrollments e JOIN users u ON u.id = e.user_id LEFT JOIN enrollment_states es ON es.enrollment_id = e.id WHERE e.course_id = $c ORDER BY 1" | sed -E "s/(teacher|student|other|acc|fav)$s/\1/g"
  q "SELECT u.name, a.title, sb.workflow_state, sb.cached_due_date, sb.submission_type, sb.score FROM submissions sb JOIN assignments a ON a.id = sb.assignment_id JOIN users u ON u.id = sb.user_id WHERE a.context_id = $c ORDER BY 1, 2" | sed -E "s/(teacher|student|other|acc|fav|graded|disc) ?$s/\1/g"
  q "SELECT u.name, gm.workflow_state FROM group_memberships gm JOIN groups g ON g.id = gm.group_id JOIN users u ON u.id = gm.user_id WHERE g.context_id = $c ORDER BY 1" | sed -E "s/(other)$s/\1/g"
  q "SELECT u.name, sc.course_score, sc.workflow_state, sc.current_score, sc.final_score, sc.assignment_group_id IS NULL FROM scores sc JOIN enrollments en ON en.id = sc.enrollment_id JOIN users u ON u.id = en.user_id WHERE en.course_id = $c ORDER BY 1, 2, 6" | sed -E "s/(teacher|student|other|acc|fav)$s/\1/g"
  q "SELECT u.name, count(*) FROM favorites f JOIN users u ON u.id = f.user_id WHERE f.context_id = $c GROUP BY 1 ORDER BY 1" | sed -E "s/(acc|fav)$s/\1/g"
}
