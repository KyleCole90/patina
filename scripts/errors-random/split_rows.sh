# side SIDE COURSE_ID: per category, sorted group sizes and member placement invariants
side() {
  local c=$2
  q "SELECT gc.name, g.name, g.workflow_state, g.max_membership FROM groups g JOIN group_categories gc ON gc.id = g.group_category_id WHERE g.context_id = $c ORDER BY gc.name, g.name"
  q "SELECT gc.name, string_agg(n::text, ',' ORDER BY n) FROM (SELECT g.group_category_id, count(gm.id) n FROM groups g LEFT JOIN group_memberships gm ON gm.group_id = g.id AND gm.workflow_state <> 'deleted' WHERE g.context_id = $c AND g.workflow_state <> 'deleted' GROUP BY g.id) x JOIN group_categories gc ON gc.id = x.group_category_id GROUP BY gc.name ORDER BY gc.name"
  q "SELECT gc.name, count(*), count(DISTINCT gm.user_id), bool_and(gm.workflow_state = 'accepted' AND NOT gm.moderator AND gm.uuid IS NOT NULL AND gm.root_account_id = g.root_account_id), count(*) FILTER (WHERE gm.created_at <> gm.updated_at) FROM group_memberships gm JOIN groups g ON g.id = gm.group_id JOIN group_categories gc ON gc.id = g.group_category_id WHERE g.context_id = $c GROUP BY gc.name ORDER BY gc.name"
  q "SELECT gc.name, count(*) FILTER (WHERE g.updated_at > g.created_at) FROM groups g JOIN group_categories gc ON gc.id = g.group_category_id WHERE g.context_id = $c GROUP BY gc.name ORDER BY gc.name"
  q "SELECT count(*) FROM delayed_jobs WHERE handler LIKE '%GroupMembership%' OR tag LIKE '%send_notification%'"
  q "SELECT count(*), string_agg(DISTINCT workflow_state, ',') FROM progresses WHERE context_type = 'GroupCategory'"
}
