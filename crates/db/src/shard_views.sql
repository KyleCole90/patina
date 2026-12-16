-- Switchman returns primary and foreign keys relative to the default
-- shard. The actor, site admin, and local rows keep their public IDs.
-- Project only the actual records, not a second copy of shadow users.
WITH columns AS (
  SELECT c.relname AS tbl, a.attnum, a.attname AS col,
         a.atttypid = 'bigint'::regtype AND
         (a.attname = 'id' OR (right(a.attname, 3) = '_id' AND a.attname <> 'turnitin_id')) AS sharded
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
   WHERE c.relnamespace = 'public'::regnamespace AND a.attnum > 0 AND NOT a.attisdropped
     AND c.relname IN (
       'accounts', 'account_users', 'roles', 'role_overrides', 'feature_flags',
       'users', 'pseudonyms', 'user_observers', 'user_account_associations',
       'courses', 'course_sections', 'course_account_associations', 'enrollments',
       'enrollment_states', 'enrollment_terms', 'groups', 'group_memberships', 'group_categories',
       'grading_period_groups', 'grading_periods', 'enrollment_dates_overrides',
       'master_courses_master_templates', 'master_courses_child_subscriptions',
       'accessibility_course_statistics', 'post_policies', 'grading_standards',
       'assessment_requests', 'assignment_configuration_tool_lookups', 'assignment_override_students',
       'assignment_overrides', 'assignments', 'assignment_groups', 'attachment_associations',
       'attachments', 'content_tags', 'context_module_progressions', 'context_modules',
       'discussion_entries', 'discussion_topic_section_visibilities', 'discussion_topics',
       'folders', 'submissions', 'wiki_pages', 'communication_channels', 'user_profiles'
     )
), projections AS (
  SELECT tbl, s.id, format('SELECT %s FROM %I.%I WHERE %I > 0 AND %I < %s',
         string_agg(CASE WHEN sharded THEN
           format('CASE WHEN %1$I BETWEEN 1 AND %2$s - 1 THEN %1$I + %3$s
                        WHEN %1$I / %2$s = %4$s THEN %1$I %% %2$s ELSE %1$I END',
                   col, $2::bigint, s.id * $2, $3::bigint)
           ELSE quote_ident(col) END, ', ' ORDER BY attnum),
         s.name, tbl, key, key, $2) AS projection, key
    FROM columns
    CROSS JOIN public.switchman_shards s
    CROSS JOIN LATERAL (SELECT CASE WHEN tbl = 'enrollment_states' THEN 'enrollment_id' ELSE 'id' END AS key) k
   WHERE s.id = ANY($1) AND NOT s."default"
   GROUP BY tbl, s.id, s.name, key
)
SELECT format('CREATE TEMP VIEW %I AS SELECT * FROM public.%I WHERE %I < %s UNION ALL %s;',
                tbl, tbl, key, $2, string_agg(projection, ' UNION ALL ' ORDER BY id)) AS ddl
    FROM projections GROUP BY tbl, key
