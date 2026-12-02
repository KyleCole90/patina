# side SIDE ACCT CB AB ASG COURSE
side() {
  local acct=$2 cb=$3 ab=$4 asg=$5 c=$6
  echo "== assessment_questions positions =="
  q "SELECT assessment_question_bank_id=$cb, name, position FROM assessment_questions WHERE assessment_question_bank_id IN ($cb, $ab) ORDER BY assessment_question_bank_id=$cb, position, id"
  echo "== account grading_standard_id =="
  q "SELECT grading_standard_id IS NOT NULL FROM accounts WHERE id = $acct"
  echo "== submissions after recompute =="
  q "SELECT score, grade, published_grade FROM submissions WHERE assignment_id = $asg ORDER BY id"
  echo "== rubric_imports =="
  q "SELECT workflow_state, progress, error_count, attachment_id IS NOT NULL FROM rubric_imports WHERE course_id = $c OR account_id = $acct ORDER BY course_id IS NOT NULL, id"
}
