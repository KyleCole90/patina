# side SIDE COMMUNITY AGROUP: memberships, and the users and channels invites created
side() {
  local s=$1 c=$2 g=$3
  q "SELECT g.id = $c, u.name, u.workflow_state, u.sortable_name, u.root_account_ids IS NOT NULL, m.workflow_state, m.moderator,
            (SELECT string_agg(cc.path || ':' || cc.workflow_state || ':' || cc.path_type, ',') FROM communication_channels cc WHERE cc.user_id = u.id),
            (SELECT count(*) FROM pseudonyms p WHERE p.user_id = u.id)
     FROM group_memberships m JOIN groups g ON g.id = m.group_id JOIN users u ON u.id = m.user_id
     WHERE m.group_id IN ($c, $g) ORDER BY m.id" | sed -E "s/(moderator|member|amod|target|leonard|sheldon)$s/\1/g"
  q "SELECT count(*) FROM users WHERE name LIKE 'leonard$s@%' OR name LIKE 'sheldon$s@%'"
  q "SELECT g.id = $c, g.workflow_state, g.leader_id IS NULL FROM groups g WHERE g.id IN ($c, $g) ORDER BY 1"
  q "SELECT tag, count(*) FROM delayed_jobs GROUP BY 1 ORDER BY 1"
}
