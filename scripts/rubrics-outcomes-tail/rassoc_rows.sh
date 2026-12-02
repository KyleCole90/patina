# side SIDE COURSE ACCT A1 A2 A_ANON
side() {
  local c=$2 acct=$3 a1=$4 a2=$5 aanon=$6
  echo "== rubric_associations =="
  q "SELECT purpose, association_type, workflow_state, use_for_grading, hide_score_total, bookmarked, regexp_replace(COALESCE(title,''), ' [ab]$', '')
     FROM rubric_associations WHERE (context_type='Course' AND context_id=$c) OR (context_type='Account' AND context_id=$acct) ORDER BY purpose, association_type, id"
  echo "== anonymous_or_moderation_events =="
  q "SELECT event_type, payload IS NOT NULL, user_id IS NOT NULL FROM anonymous_or_moderation_events WHERE assignment_id = $aanon ORDER BY id"
  echo "== assignments =="
  q "SELECT points_possible, workflow_state FROM assignments WHERE id IN ($a1, $a2, $aanon) ORDER BY id"
}
