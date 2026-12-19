-- Switchman returns primary and foreign keys relative to the default
-- shard. The actor, site admin, and local rows keep their public IDs.
-- Project only the actual records, not a second copy of shadow rows.
WITH columns AS (
  SELECT c.relname AS tbl, a.attnum, a.attname AS col,
         a.atttypid = 'bigint'::regtype AND
         (a.attname = 'id' OR (right(a.attname, 3) = '_id'
           AND a.attname NOT IN ('turnitin_id', 'shard_id', 'delayed_jobs_shard_id', 'notification_id'))) AS sharded
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
   WHERE c.relnamespace = 'public'::regnamespace
     AND c.relkind = 'r'
     AND a.attnum > 0 AND NOT a.attisdropped
     AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits i WHERE i.inhrelid = c.oid)
     AND c.relname NOT IN (
       'switchman_shards', 'schema_migrations', 'ar_internal_metadata',
       'settings', 'notifications', 'delayed_jobs', 'failed_jobs'
     )
), keys AS (
  SELECT tbl,
         CASE
           WHEN bool_or(col = 'id' AND sharded) THEN 'id'
           WHEN tbl = 'enrollment_states' THEN 'enrollment_id'
           WHEN tbl = 'discussion_topic_materialized_views' THEN 'discussion_topic_id'
           ELSE NULL
         END AS key
    FROM columns
   GROUP BY tbl
), projections AS (
  SELECT c.tbl, s.id,
         format('SELECT %s FROM %I.%I%s',
           string_agg(CASE WHEN c.sharded THEN
             -- signed, like Switchman's signed_id_operation
             format('CASE WHEN %1$I BETWEEN 1 AND %2$s - 1 THEN %1$I + %3$s
                          WHEN %1$I BETWEEN 1 - %2$s AND -1 THEN %1$I - %3$s
                          WHEN %1$I / %2$s IN (%4$s, -%4$s) THEN %1$I %% %2$s ELSE %1$I END',
                    c.col, $2::bigint, s.id * $2, $3::bigint)
             -- Lti::ContextControl#path ("a1.a2.c3.") holds ids the way
             -- the shard stores them; show them relative to the default
             -- shard like the key columns.
             WHEN c.tbl = 'lti_context_controls' AND c.col = 'path' THEN
             format('(SELECT string_agg(left(t, 1) || (CASE WHEN n BETWEEN 1 AND %1$s - 1 THEN n + %2$s
                                                            WHEN n / %1$s = %3$s THEN n %% %1$s ELSE n END)::text, ''.'' ORDER BY o) || ''.''
                        FROM unnest(string_to_array(rtrim(path, ''.''), ''.'')) WITH ORDINALITY u(t, o),
                             LATERAL (SELECT substr(t, 2)::bigint AS n) v) AS path',
                    $2::bigint, s.id * $2, $3::bigint)
             ELSE quote_ident(c.col) END, ', ' ORDER BY c.attnum),
           s.name, c.tbl,
           CASE WHEN k.key IS NOT NULL
                THEN format(' WHERE %I > 0 AND %I < %s', k.key, k.key, $2)
                ELSE '' END) AS projection,
         k.key
    FROM columns c
    JOIN keys k ON k.tbl = c.tbl
    CROSS JOIN unnest($1::bigint[], $4::text[]) AS s(id, name)
    JOIN pg_catalog.pg_namespace rn ON rn.nspname = s.name
    JOIN pg_catalog.pg_class rc ON rc.relnamespace = rn.oid AND rc.relname = c.tbl
   GROUP BY c.tbl, s.id, s.name, k.key
)
SELECT format('CREATE TEMP VIEW %I AS SELECT * FROM public.%I%s UNION ALL %s;',
              tbl, tbl,
              CASE WHEN key IS NOT NULL THEN format(' WHERE %I < %s', key, $2) ELSE '' END,
              string_agg(projection, ' UNION ALL ' ORDER BY id)) AS ddl
    FROM projections GROUP BY tbl, key
