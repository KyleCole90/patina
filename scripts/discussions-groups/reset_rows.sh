# side SIDE COURSE_ID: the course's test students, old and new, and what hangs off them
side() {
  local s=$1 c=$2
  local u="SELECT user_id FROM enrollments WHERE course_id = $c AND type = 'StudentViewEnrollment'"
  q "SELECT u.name, u.workflow_state, u.deleted_at IS NOT NULL, u.preferences, u.root_account_ids IS NOT NULL FROM users u WHERE u.id IN ($u) ORDER BY u.id"
  q "SELECT p.workflow_state, p.deleted_at IS NOT NULL, p.account_id IS NOT NULL, p.position, p.password_auto_generated FROM pseudonyms p WHERE p.user_id IN ($u) ORDER BY p.id"
  q "SELECT e.workflow_state, es.state, es.state_is_current, es.lock_version, e.last_activity_at IS NOT NULL FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id WHERE e.course_id = $c AND e.type = 'StudentViewEnrollment' ORDER BY e.id"
  q "SELECT s.workflow_state, s.user_id = (SELECT max(user_id) FROM enrollments WHERE course_id = $c AND type = 'StudentViewEnrollment') FROM submissions s JOIN assignments a ON a.id = s.assignment_id WHERE a.context_id = $c ORDER BY s.id"
  q "SELECT r.action, r.performing_user_id, r.event_type FROM auditor_pseudonym_records r JOIN pseudonyms p ON p.id = r.pseudonym_id WHERE p.user_id IN ($u) ORDER BY r.id"
  q "SELECT count(*) FROM scores sc JOIN enrollments e ON e.id = sc.enrollment_id WHERE e.course_id = $c AND e.type = 'StudentViewEnrollment'"
}
