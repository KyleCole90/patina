# side SIDE COURSE ACCT
side() {
  local c=$2 acct=$3
  echo "== learning_outcome_groups =="
  q "SELECT context_type, workflow_state, regexp_replace(COALESCE(title,''), ' [ab]$', '')
     FROM learning_outcome_groups WHERE (context_type='Course' AND context_id=$c) OR (context_type='Account' AND context_id=$acct) ORDER BY context_type, title, id"
  echo "== learning_outcomes =="
  q "SELECT context_type, workflow_state, regexp_replace(COALESCE(short_description,''), ' [ab]$', ''), regexp_replace(COALESCE(display_name,''), ' [ab]$', '')
     FROM learning_outcomes WHERE (context_type='Course' AND context_id=$c) OR (context_type='Account' AND context_id=$acct) ORDER BY context_type, short_description, id"
  echo "== content_tags =="
  q "SELECT context_type, content_type, tag_type, workflow_state FROM content_tags WHERE (context_type='Course' AND context_id=$c) OR (context_type='Account' AND context_id=$acct) ORDER BY context_type, content_type, tag_type, workflow_state, id"
}
