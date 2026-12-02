# side SIDE COURSE A1 A_DEL G1 G_DEL AR1
side() {
  local c=$2 a1=$3 adel=$4 g1=$5 gdel=$6 ar1=$7
  echo "== rubric_assessments =="
  q "SELECT assessment_type, score, artifact_type, hide_points, replace(data, ':comments_html: !str ', ':comments_html: ') FROM rubric_assessments WHERE rubric_association_id IN ($g1, $gdel) ORDER BY rubric_association_id=$g1, user_id, assessment_type"
  echo "== submissions =="
  q "SELECT assignment_id=$a1, workflow_state, score, grade, published_score, published_grade, graded_anonymously FROM submissions WHERE assignment_id IN ($a1, $adel) ORDER BY assignment_id=$a1, user_id"
  echo "== scores =="
  q "SELECT sc.current_score, sc.final_score, sc.workflow_state FROM scores sc JOIN enrollments e ON e.id = sc.enrollment_id WHERE e.course_id = $c ORDER BY e.user_id, sc.grading_period_id NULLS FIRST"
  echo "== learning_outcome_results =="
  q "SELECT workflow_state, score, possible, percent, mastery, hide_points FROM learning_outcome_results WHERE association_id IN ($g1, $gdel) ORDER BY association_id=$g1, user_id"
  echo "== versions counts =="
  q "SELECT versionable_type, COUNT(*) FROM versions WHERE (versionable_type='RubricAssessment' AND versionable_id IN (SELECT id FROM rubric_assessments WHERE rubric_association_id IN ($g1, $gdel))) OR (versionable_type='Submission' AND versionable_id IN (SELECT id FROM submissions WHERE assignment_id IN ($a1, $adel))) OR (versionable_type='LearningOutcomeResult' AND versionable_id IN (SELECT id FROM learning_outcome_results WHERE association_id IN ($g1, $gdel))) GROUP BY versionable_type ORDER BY versionable_type"
  echo "== assessment_requests =="
  q "SELECT workflow_state, uuid IS NOT NULL FROM assessment_requests WHERE id = $ar1"
  echo "== stream_items =="
  q "SELECT asset_type, context_type FROM stream_items WHERE asset_type='AssessmentRequest' AND asset_id = $ar1"
  echo "== messages_count =="
  q "SELECT COUNT(*) FROM delayed_jobs WHERE strand LIKE '%Message%' OR handler LIKE '%DeliverWorker%'"
}
