# side SIDE SUB SUBSUB FRESH: root outcome groups of the side's accounts
side() {
  q "SELECT context_type, CASE context_id WHEN $2 THEN 'sub' WHEN $3 THEN 'subsub' WHEN $4 THEN 'fresh' END, learning_outcome_group_id IS NULL, workflow_state, regexp_replace(title, ' [ab]$', '') FROM learning_outcome_groups WHERE context_type='Account' AND context_id IN ($2, $3, $4) ORDER BY 2"
}
