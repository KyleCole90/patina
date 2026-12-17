-- Helpers for shard_write_views.sql. b = ids per shard, s = this shard,
-- l = login shard. canvas_global maps a key stored on shard s to the login
-- shard's view (as shard_views.sql reads it); canvas_local is its inverse.
-- Both keep the sign, like Switchman's signed_id_operation.
CREATE OR REPLACE FUNCTION pg_temp.canvas_global(v bigint, b bigint, s bigint, l bigint) RETURNS bigint
LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE WHEN v BETWEEN 1 AND b - 1 THEN v + s * b
              WHEN v BETWEEN 1 - b AND -1 THEN v - s * b
              WHEN v / b IN (l, -l) THEN v % b ELSE v END
$$;

CREATE OR REPLACE FUNCTION pg_temp.canvas_local(v bigint, b bigint, s bigint, l bigint) RETURNS bigint
LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE WHEN v / b IN (s, -s) THEN v % b
              WHEN v BETWEEN 1 AND b - 1 THEN v + l * b
              WHEN v BETWEEN 1 - b AND -1 THEN v - l * b ELSE v END
$$;

-- `course_1` and comma lists of asset strings.
CREATE OR REPLACE FUNCTION pg_temp.canvas_map_code(v text, b bigint, s bigint, l bigint, to_global boolean) RETURNS text
LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE WHEN v IS NULL OR v = '' THEN v ELSE (
    SELECT string_agg(CASE WHEN n IS NULL THEN p
                           ELSE left(p, length(p) - length(substring(p FROM '_([0-9]{1,18})$'))) ||
                                CASE WHEN to_global THEN pg_temp.canvas_global(n, b, s, l)
                                     ELSE pg_temp.canvas_local(n, b, s, l) END END, ',' ORDER BY o)
      FROM unnest(string_to_array(v, ',')) WITH ORDINALITY u(p, o),
           LATERAL (SELECT substring(p FROM '_([0-9]{1,18})$')::bigint) x(n)) END
$$;

-- Map the key columns of a row (as jsonb) between the two views; asset
-- strings and id arrays only towards the shard (they read raw).
CREATE OR REPLACE FUNCTION pg_temp.canvas_map_row(j jsonb, ids text[], codes text[], b bigint, s bigint, l bigint, to_global boolean) RETURNS jsonb
LANGUAGE plpgsql IMMUTABLE AS $$
DECLARE c text;
BEGIN
  FOREACH c IN ARRAY ids LOOP
    IF jsonb_typeof(j -> c) = 'number' THEN
      j := jsonb_set(j, ARRAY[c], to_jsonb(CASE WHEN to_global
        THEN pg_temp.canvas_global((j ->> c)::bigint, b, s, l)
        ELSE pg_temp.canvas_local((j ->> c)::bigint, b, s, l) END));
    END IF;
  END LOOP;
  FOREACH c IN ARRAY codes LOOP
    IF NOT to_global AND jsonb_typeof(j -> c) = 'string' THEN
      j := jsonb_set(j, ARRAY[c], to_jsonb(pg_temp.canvas_map_code(j ->> c, b, s, l, to_global)));
    ELSIF NOT to_global AND jsonb_typeof(j -> c) = 'array' THEN
      j := jsonb_set(j, ARRAY[c], (SELECT coalesce(jsonb_agg(pg_temp.canvas_local(e::bigint, b, s, l) ORDER BY o), '[]')
                                     FROM jsonb_array_elements_text(j -> c) WITH ORDINALITY u(e, o)));
    END IF;
  END LOOP;
  RETURN j;
END
$$;

-- TG_ARGV: schema, key column, b, s, l, key columns, code columns.
CREATE OR REPLACE FUNCTION pg_temp.canvas_write_through() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  sch text := TG_ARGV[0];
  key text := TG_ARGV[1];
  b bigint := TG_ARGV[2]::bigint;
  s bigint := TG_ARGV[3]::bigint;
  l bigint := TG_ARGV[4]::bigint;
  ids text[] := TG_ARGV[5]::text[];
  codes text[] := TG_ARGV[6]::text[];
  j jsonb;
  old_j jsonb;
  cols text;
  r jsonb;
BEGIN
  IF TG_OP = 'DELETE' THEN
    old_j := pg_temp.canvas_map_row(to_jsonb(OLD), ids, codes, b, s, l, false);
    EXECUTE format('DELETE FROM %I.%I WHERE %I = ($1 ->> %L)::bigint', sch, TG_TABLE_NAME, key, key)
      USING old_j;
    RETURN OLD;
  END IF;
  j := pg_temp.canvas_map_row(to_jsonb(NEW), ids, codes, b, s, l, false);
  IF TG_OP = 'INSERT' THEN
    SELECT string_agg(quote_ident(k), ', ') INTO cols FROM jsonb_object_keys(j) k;
    EXECUTE format('INSERT INTO %1$I.%2$I AS x (%3$s) SELECT %3$s FROM jsonb_populate_record(NULL::%1$I.%2$I, $1) RETURNING to_jsonb(x)',
                   sch, TG_TABLE_NAME, cols)
      USING j INTO r;
  ELSE
    old_j := to_jsonb(OLD);
    -- Only the columns the statement changed, as a direct UPDATE would.
    SELECT string_agg(quote_ident(k), ', ') INTO cols
      FROM jsonb_object_keys(to_jsonb(NEW)) k
     WHERE to_jsonb(NEW) -> k IS DISTINCT FROM old_j -> k;
    old_j := pg_temp.canvas_map_row(old_j, ids, codes, b, s, l, false);
    IF cols IS NULL THEN
      EXECUTE format('SELECT to_jsonb(x) FROM %I.%I x WHERE %I = ($1 ->> %L)::bigint', sch, TG_TABLE_NAME, key, key)
        USING old_j INTO r;
    ELSE
      EXECUTE format('UPDATE %1$I.%2$I AS x SET (%3$s) = (SELECT %3$s FROM jsonb_populate_record(NULL::%1$I.%2$I, $1)) WHERE x.%4$I = ($2 ->> %5$L)::bigint RETURNING to_jsonb(x)',
                     sch, TG_TABLE_NAME, cols, key, key)
        USING j, old_j INTO r;
    END IF;
    IF r IS NULL THEN
      RETURN NULL;
    END IF;
  END IF;
  RETURN jsonb_populate_record(NEW, pg_temp.canvas_map_row(r, ids, codes, b, s, l, true));
END
$$;
