INSERT INTO submissions(assignment_id,user_id,course_id,root_account_id,workflow_state,
    grade_matches_current_submission,cached_due_date,created_at,updated_at)
SELECT DISTINCT child.id,e.user_id,e.course_id,child.root_account_id,'unsubmitted',
    true,child.due_at,now(),now()
FROM assignments child
JOIN assignments parent ON parent.id=child.parent_assignment_id AND parent.type='Assignment'
JOIN enrollments e ON e.course_id=parent.context_id
WHERE child.type='SubAssignment' AND child.workflow_state<>'deleted' AND child.context_type='Course'
    AND e.type IN ('StudentEnrollment','StudentViewEnrollment')
    AND e.workflow_state NOT IN ('deleted','inactive','rejected','creation_pending')
    AND (NOT parent.only_visible_to_overrides OR EXISTS (
        SELECT FROM assignment_overrides o
        WHERE o.assignment_id=parent.id AND o.workflow_state='active' AND (
            (o.set_type='CourseSection' AND o.set_id=e.course_section_id) OR
            (o.set_type='Group' AND EXISTS (SELECT FROM group_memberships g
                WHERE g.group_id=o.set_id AND g.user_id=e.user_id AND g.workflow_state='accepted')) OR
            EXISTS (SELECT FROM assignment_override_students s WHERE s.assignment_override_id=o.id
                AND s.user_id=e.user_id AND s.workflow_state='active'))))
    AND NOT EXISTS (SELECT FROM submissions s WHERE s.assignment_id=child.id AND s.user_id=e.user_id)
ORDER BY child.id,e.user_id ON CONFLICT DO NOTHING
