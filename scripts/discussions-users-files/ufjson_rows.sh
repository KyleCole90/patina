# side SIDE USER TXT PDF: the owner's asset accesses, page views and the files
side() {
  local s=$1 u=$2 t=$3 p=$4
  q "SELECT replace(replace(asset_code, '$t', 'TXT'), '$p', 'PDF'), asset_group_code, asset_category, context_type, context_id = $u, view_score, participate_score, action_level, membership_type, display_name, root_account_id, last_access IS NOT NULL FROM asset_user_accesses WHERE user_id = $u ORDER BY asset_code"
  q "SELECT count(*), max(context_type), max(controller), max(action) FROM page_views WHERE user_id = $u"
  q "SELECT id = $t, workflow_state, file_state, updated_at = created_at FROM attachments WHERE id IN ($t, $p) ORDER BY id"
}
