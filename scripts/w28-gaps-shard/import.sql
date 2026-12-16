-- Run with psql -v shard_id=... on the login database. Provision
-- postgres_fdw, a foreign server named for the Switchman server, and
-- a user mapping with SELECT privileges first. Use a trusted schema owner.
\set ON_ERROR_STOP on
BEGIN;
SELECT 'canvas_fdw_' || id AS local_schema, database_server_id AS server,
       coalesce(name, 'public') AS remote_schema
  FROM public.switchman_shards WHERE id = :'shard_id'::bigint
   AND NOT "default" AND database_server_id IS NOT NULL
\gset
CREATE SCHEMA :"local_schema";
IMPORT FOREIGN SCHEMA :"remote_schema" FROM SERVER :"server" INTO :"local_schema";
COMMIT;
