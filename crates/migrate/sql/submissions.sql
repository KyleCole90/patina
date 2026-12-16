SELECT DISTINCT child.id,e.user_id,e.course_id,child.root_account_id,parent.id,
    coalesce((
        WITH RECURSIVE chain AS (
            SELECT id,parent_account_id,0 AS depth FROM accounts WHERE id=course.account_id
            UNION ALL
            SELECT a.id,a.parent_account_id,chain.depth+1 FROM accounts a
                JOIN chain ON chain.parent_account_id=a.id WHERE chain.depth<100
        )
        SELECT f.state IN ('on','allowed_on') FROM chain
        JOIN feature_flags f ON f.context_type='Account' AND f.context_id=chain.id
            AND f.feature='discussion_checkpoints'
        ORDER BY chain.depth LIMIT 1
    ),$1::boolean) AS checkpoints
FROM assignments child
JOIN assignments parent ON parent.id=child.parent_assignment_id AND parent.type='Assignment'
JOIN courses course ON course.id=parent.context_id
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
ORDER BY child.id,e.user_id
