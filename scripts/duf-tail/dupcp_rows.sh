# side SIDE COURSE: topics, assignments (with sub-assignments), overrides, versions, post policies, submissions
side() {
  local s=$1 c=$2
  q "SELECT t.title, t.workflow_state, t.reply_to_entry_required_count, t.lock_at, t.unlock_at, t.position, t.pinned, a.title, t.user_id IS NOT NULL, (SELECT count(*) FROM discussion_topic_participants p WHERE p.discussion_topic_id = t.id), t.updated_at FROM discussion_topics t LEFT JOIN assignments a ON a.id = t.assignment_id WHERE t.context_type = 'Course' AND t.context_id = $c ORDER BY t.id"
  q "SELECT a.title, a.type, a.workflow_state, a.position, a.points_possible, a.due_at, a.lock_at, a.unlock_at, a.has_sub_assignments, a.sub_assignment_tag, p.title, d.title, a.only_visible_to_overrides, a.submission_types, a.updated_at, a.created_at, a.lti_context_id IS NOT NULL, a.peer_review_count,
       (SELECT count(*) FROM versions v WHERE v.versionable_type IN ('Assignment', 'AbstractAssignment', 'SubAssignment') AND v.versionable_id = a.id),
       (SELECT count(*) FROM submissions x WHERE x.assignment_id = a.id), (SELECT count(*) FROM post_policies x WHERE x.assignment_id = a.id),
       (SELECT count(*) FROM assignment_overrides o WHERE o.assignment_id = a.id AND o.workflow_state = 'active')
     FROM assignments a LEFT JOIN assignments p ON p.id = a.parent_assignment_id LEFT JOIN assignments d ON d.id = a.duplicate_of_id WHERE a.context_id = $c ORDER BY a.id"
  q "SELECT a.title, v.number, regexp_replace(regexp_replace(v.yaml, '(id|_id|lti_context_id|assignment_group_id|context_id|position): [^\n]*', '\1: X', 'g'), '(created_at|updated_at): [^\n]*', '\1: T', 'g') FROM versions v JOIN assignments a ON a.id = v.versionable_id WHERE a.context_id = $c AND a.title LIKE '%Copy%' ORDER BY v.id"
  local ids="SELECT string_agg(id::text, '|') FROM (SELECT id FROM assignments WHERE context_id = $c UNION SELECT $c UNION SELECT id FROM discussion_topics WHERE context_id = $c) x"
  q "SELECT j.tag, j.priority, j.strand IS NOT NULL, j.singleton IS NOT NULL, j.run_at - j.created_at FROM delayed_jobs j WHERE j.handler ~ ('(Assignment|AbstractAssignment|SubAssignment|DiscussionTopic|Course)[^0-9]{0,30}(' || ($ids) || ')\n') ORDER BY j.id"
}
