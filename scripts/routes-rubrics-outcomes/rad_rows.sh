# side SIDE COURSE ACCT A1 A3: rubric, association and alignment rows of the side
side() {
  local c=$2 a=$3 a1=$4 a3=$5
  q "SELECT ra.purpose, ra.association_type, ra.workflow_state, ra.bookmarked, ra.context_code IS NOT NULL, ra.use_for_grading, r.workflow_state, r.association_count, r.read_only, regexp_replace(r.title, ' [ab]$', '')
     FROM rubric_associations ra JOIN rubrics r ON r.id = ra.rubric_id WHERE (ra.context_type='Course' AND ra.context_id=$c) OR (ra.context_type='Account' AND ra.context_id=$a) ORDER BY r.title, ra.id"
  q "SELECT content_type, tag_type, workflow_state, learning_outcome_id IS NOT NULL FROM content_tags WHERE context_type='Course' AND context_id=$c ORDER BY id"
  q "SELECT points_possible, workflow_state FROM assignments WHERE id IN ($a1, $a3) ORDER BY id"
  q "SELECT COUNT(*) FROM rubric_criteria rc JOIN rubrics r ON r.id = rc.rubric_id WHERE r.context_type='Course' AND r.context_id=$c"
}
