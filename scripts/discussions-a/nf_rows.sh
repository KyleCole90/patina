side() {
  q "select 'error_reports', count(*) from error_reports"
  q "select 'participants', discussion_topic_id, user_id, workflow_state, unread_entry_count from discussion_topic_participants order by 2, 3"
  q "select 'entry_participants', discussion_entry_id, user_id, workflow_state from discussion_entry_participants order by 2, 3"
  q "select 'asset_user_accesses', count(*) from asset_user_accesses"
}
