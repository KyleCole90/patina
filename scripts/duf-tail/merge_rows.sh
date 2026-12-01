# side SIDE FROM TARGET: every row the merge touches, with user ids as labels
side() {
  local s=$1 f=$2 t=$3
  local who="CASE WHEN x.user_id = $f THEN 'FROM' WHEN x.user_id = $t THEN 'TARGET' ELSE 'OTHER' END"
  q "SELECT u.id = $f, u.name, u.workflow_state, u.merged_into_user_id IS NOT NULL, u.deleted_at IS NOT NULL, u.root_account_ids, u.lti_context_id IS NOT NULL, u.updated_at FROM users u WHERE u.id IN ($f, $t) ORDER BY u.id = $f" | sed -E "s/ $s\|/|/"
  q "SELECT $who, c.name, x.type, x.workflow_state, x.course_section_id IS NOT NULL, x.updated_at, x.associated_user_id, es.state, es.state_is_current, es.access_is_current, (SELECT count(*) FROM scores sc WHERE sc.enrollment_id = x.id AND sc.workflow_state = 'active') FROM enrollments x JOIN courses c ON c.id = x.course_id LEFT JOIN enrollment_states es ON es.enrollment_id = x.id WHERE x.user_id IN ($f, $t) ORDER BY c.name, x.id" | sed -E "s/ $s\|/|/"
  q "SELECT $who, x.unique_id, x.position, x.workflow_state FROM pseudonyms x WHERE x.user_id IN ($f, $t) ORDER BY x.id" | sed -E "s/$s@/@/"
  q "SELECT $who, x.path, x.position, x.workflow_state FROM communication_channels x WHERE x.user_id IN ($f, $t) ORDER BY x.id" | sed -E "s/$s(_cc)?@/\1@/"
  q "SELECT $who, c.name, (to_jsonb(es) - ARRAY['enrollment_id','root_account_id'])::text FROM enrollment_states es JOIN enrollments x ON x.id = es.enrollment_id JOIN courses c ON c.id = x.course_id WHERE x.user_id IN ($f, $t) ORDER BY c.name, x.id" | sed -E "s/ $s\|/|/"
  q "SELECT $who, c.name, (to_jsonb(sc) - ARRAY['id','enrollment_id','root_account_id','grading_period_id','assignment_group_id'])::text FROM scores sc JOIN enrollments x ON x.id = sc.enrollment_id JOIN courses c ON c.id = x.course_id WHERE x.user_id IN ($f, $t) ORDER BY c.name, sc.id" | sed -E "s/ $s\|/|/"
  q "SELECT md.workflow_state, md.user_id = $t, md.from_user_id = $f FROM user_merge_data md WHERE md.user_id IN ($f, $t) ORDER BY md.id"
  q "SELECT CASE WHEN i.user_id = $f THEN 'FROM' ELSE 'TARGET' END, i.item_type, regexp_replace(regexp_replace(i.item, '[0-9]{3,}', 'N', 'g'), '(Student [0-9]) [ab]', '\1', 'g') FROM user_merge_data_items i JOIN user_merge_data md ON md.id = i.user_merge_data_id WHERE md.user_id IN ($f, $t) ORDER BY i.id"
  q "SELECT r.context_type, r.previous_user_id = $f, r.previous_workflow_state FROM user_merge_data_records r JOIN user_merge_data md ON md.id = r.user_merge_data_id WHERE md.user_id IN ($f, $t) ORDER BY r.id"
  q "SELECT $who, x.context_type, x.user_lti_id IS NOT NULL, x.user_lti_context_id IS NOT NULL, x.user_uuid IS NOT NULL FROM user_past_lti_ids x WHERE x.user_id IN ($f, $t) ORDER BY x.id"
  q "SELECT $who, x.account_id IS NOT NULL, x.depth, x.updated_at FROM user_account_associations x WHERE x.user_id IN ($f, $t) ORDER BY x.user_id = $f, x.depth"
  q "SELECT j.tag, j.priority, j.strand IS NOT NULL, j.singleton, regexp_replace(j.handler, '[0-9]{3,}', 'N', 'g') FROM delayed_jobs j WHERE j.handler ~ ('(User|Enrollment|Attachment|Course)[^0-9]{0,40}(' || $f || '|' || $t || ')') OR j.handler ~ ('\n- ' || $t || '\n') OR j.handler ~ ('\n- ' || $f || '\n') ORDER BY j.id" | sed -E "s/_[0-9]+/_N/g"
}
