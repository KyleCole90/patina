-- Only current administrative states written in the course-date regression window.
WITH affected AS (
    SELECT e.id,e.user_id,e.workflow_state,s.state,
        CASE WHEN e.start_at IS NOT NULL AND e.end_at IS NOT NULL THEN e.start_at
             WHEN section.restrict_enrollments_to_section_dates THEN section.start_at
             ELSE c.start_at END AS begins,
        CASE WHEN e.start_at IS NOT NULL AND e.end_at IS NOT NULL THEN e.end_at
             WHEN section.restrict_enrollments_to_section_dates THEN section.end_at
             ELSE c.conclude_at END AS ends,
        e.start_at IS NULL OR e.end_at IS NULL AS use_term,
        o.start_at AS term_start,coalesce(o.end_at,t.end_at) AS term_end
    FROM enrollments e JOIN enrollment_states s ON s.enrollment_id=e.id
    JOIN courses c ON c.id=e.course_id JOIN enrollment_terms t ON t.id=c.enrollment_term_id
    LEFT JOIN course_sections section ON section.id=e.course_section_id
    LEFT JOIN enrollment_dates_overrides o ON o.enrollment_term_id=t.id AND o.enrollment_type=e.type
    WHERE e.id BETWEEN $1 AND $2 AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment')
      AND e.workflow_state IN ('active','invited') AND s.state IN ('completed','inactive')
      AND s.state_is_current AND s.updated_at BETWEEN '2026-03-12 20:00' AND '2026-04-15 06:00'
      AND c.workflow_state='available' AND c.restrict_enrollments_to_course_dates
      AND (c.conclude_at IS NULL OR c.conclude_at>now()) AND t.end_at<now()
), ranges AS (
    SELECT *,coalesce(begins,now())<=now() AND coalesce(ends,now())>=now() AS within_dates,
        use_term AND coalesce(term_start,now())<=now() AND term_end>=now() AS within_term,
        least(begins,ends,CASE WHEN use_term THEN least(term_start,term_end) END) AS earliest
    FROM affected
), changed AS (
    UPDATE enrollment_states s SET state_is_current=true,access_is_current=true,lock_version=s.lock_version+2,
        state=CASE WHEN within_dates OR within_term THEN workflow_state
                   WHEN earliest<now() THEN 'completed' ELSE 'pending_'||workflow_state END,
        state_started_at=CASE WHEN within_dates THEN begins WHEN within_term THEN term_start
                              WHEN earliest<now() THEN least(ends,CASE WHEN use_term THEN term_end END) END,
        state_valid_until=CASE WHEN within_dates THEN ends WHEN within_term THEN term_end
                               WHEN earliest>=now() THEN earliest END,
        updated_at=now()
    FROM ranges r WHERE s.enrollment_id=r.id
    RETURNING r.user_id,r.state AS old_state,s.state
)
UPDATE users SET updated_at=now() WHERE id IN (SELECT user_id FROM changed WHERE old_state<>state) RETURNING id
