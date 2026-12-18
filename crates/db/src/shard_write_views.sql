-- DDL for a translating write transaction on a non-login shard: one temp
-- view per sharded table of schema $1 that shows keys relative to the login
-- shard (as the request's read views do), and an INSTEAD OF trigger that
-- stores them relative to this shard again. Asset strings (`course_1`)
-- and id arrays (`root_account_ids`) read raw, as Switchman leaves them,
-- and are localized on write. $2 = ids per shard, $3 = this
-- shard, $4 = login shard. Same column rules as shard_views.sql; partitions
-- (`versions_0`) get their own view because writes name them directly.
WITH columns AS (
  SELECT c.relname AS tbl, a.attnum, a.attname AS col,
         a.atttypid = 'bigint'::regtype AND
         (a.attname = 'id' OR (right(a.attname, 3) = '_id'
           AND a.attname NOT IN ('turnitin_id', 'shard_id', 'delayed_jobs_shard_id', 'notification_id'))) AS sharded,
         (a.atttypid IN ('text'::regtype, 'varchar'::regtype) AND a.attname IN
           ('context_code', 'effective_context_code', 'sub_context_code',
            'asset_code', 'asset_group_code', 'submission_context_code'))
         OR (a.atttypid = 'bigint[]'::regtype AND right(a.attname, 4) = '_ids') AS code,
         pg_get_expr(d.adbin, d.adrelid) AS dflt
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
    LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum
   WHERE c.relnamespace = $1::regnamespace
     AND c.relkind = 'r'
     AND a.attnum > 0 AND NOT a.attisdropped
     AND c.relname NOT IN (
       'switchman_shards', 'schema_migrations', 'ar_internal_metadata',
       'settings', 'notifications', 'delayed_jobs', 'failed_jobs'
     )
), tables AS (
  SELECT tbl,
         CASE
           WHEN bool_or(col = 'id' AND sharded) THEN 'id'
           WHEN tbl = 'enrollment_states' THEN 'enrollment_id'
           WHEN tbl = 'discussion_topic_materialized_views' THEN 'discussion_topic_id'
         END AS key,
         string_agg(CASE
           WHEN sharded THEN format('pg_temp.canvas_global(%1$I, %2$s, %3$s, %4$s) AS %1$I', col, $2::bigint, $3::bigint, $4::bigint)
           ELSE quote_ident(col) END, ', ' ORDER BY attnum) AS projection,
         coalesce(array_agg(col::text ORDER BY attnum) FILTER (WHERE sharded), '{}') AS ids,
         coalesce(array_agg(col::text ORDER BY attnum) FILTER (WHERE code), '{}') AS codes,
         string_agg(format('ALTER VIEW pg_temp.%I ALTER COLUMN %I SET DEFAULT %s;', tbl, col,
                           CASE WHEN sharded THEN format('pg_temp.canvas_global((%s)::bigint, %s, %s, %s)', dflt, $2::bigint, $3::bigint, $4::bigint)
                                ELSE dflt END), ' ' ORDER BY attnum)
           FILTER (WHERE dflt IS NOT NULL) AS defaults
    FROM columns
   GROUP BY tbl
)
SELECT format('CREATE OR REPLACE TEMP VIEW %1$I AS SELECT %2$s FROM %3$I.%1$I; %4$s
               CREATE OR REPLACE TRIGGER canvas_write_through INSTEAD OF INSERT OR UPDATE OR DELETE ON pg_temp.%1$I
                 FOR EACH ROW EXECUTE FUNCTION pg_temp.canvas_write_through(%5$L, %6$L, %7$s, %8$s, %9$s, %10$L, %11$L);',
              tbl, projection, $1::text, coalesce(defaults, ''), $1::text, key,
              $2::bigint, $3::bigint, $4::bigint, ids::text, codes::text)
  FROM tables
 WHERE key IS NOT NULL
