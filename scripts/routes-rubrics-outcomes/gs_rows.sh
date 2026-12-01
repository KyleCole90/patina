# side SIDE ACCT COURSE ADMIN: grading_standards rows of the side's account and course
side() {
  local a=$2 c=$3 u=$4
  q "SELECT title, data, context_type, user_id IS NOT NULL, usage_count, workflow_state, version, points_based, scaling_factor FROM grading_standards WHERE (context_type='Account' AND context_id=$a) OR (context_type='Course' AND context_id=$c) ORDER BY title, id"
  q "SELECT grading_standard_id IS NOT NULL FROM accounts WHERE id=$a"
}
