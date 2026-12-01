# side SIDE COURSE_ID: root topics and their group children, assignments, versions
side() {
  local s=$1 c=$2
  local roots="SELECT id FROM discussion_topics WHERE context_type = 'Course' AND context_id = $c"
  q "SELECT t.title, t.workflow_state, t.group_category_id IS NOT NULL, t.assignment_id IS NOT NULL, (SELECT count(*) FROM discussion_topic_participants p WHERE p.discussion_topic_id = t.id) FROM discussion_topics t WHERE t.id IN ($roots) ORDER BY 1"
  q "SELECT r.title, g.name, k.title, k.workflow_state, k.message, k.assignment_id IS NOT NULL, k.user_id IS NOT NULL, k.type, (SELECT count(*) FROM discussion_topic_participants p WHERE p.discussion_topic_id = k.id),
       (SELECT count(*) FROM discussion_topic_materialized_views v WHERE v.discussion_topic_id = k.id)
     FROM discussion_topics k JOIN discussion_topics r ON r.id = k.root_topic_id JOIN groups g ON g.id = k.context_id WHERE r.id IN ($roots) ORDER BY 1, 2"
  q "SELECT a.title, a.workflow_state, a.group_category_id IS NOT NULL, a.description, (SELECT count(*) FROM versions v WHERE v.versionable_type = 'Assignment' AND v.versionable_id = a.id) FROM assignments a WHERE a.context_id = $c ORDER BY 1"
  q "SELECT r.title, coalesce(k.title, r.title), a.display_name, aa.user_id IS NOT NULL, aa.root_account_id IS NOT NULL, aa.context_concern FROM attachment_associations aa JOIN discussion_topics k ON k.id = aa.context_id AND aa.context_type = 'DiscussionTopic' LEFT JOIN discussion_topics r ON r.id = coalesce(k.root_topic_id, k.id) JOIN attachments a ON a.id = aa.attachment_id WHERE r.id IN ($roots) ORDER BY 1, 2, 3"
  q "SELECT r.title, g.name, k.attachment_id = r.attachment_id, k.podcast_enabled, k.group_category_id = r.group_category_id, k.assignment_id = r.assignment_id FROM discussion_topics k JOIN discussion_topics r ON r.id = k.root_topic_id JOIN groups g ON g.id = k.context_id WHERE r.id IN ($roots) ORDER BY 1, 2"
}
