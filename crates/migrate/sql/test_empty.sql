DO $$
DECLARE
    relation text;
    occupied boolean;
    dirty text[];
BEGIN
    FOR relation IN SELECT tablename FROM pg_tables WHERE schemaname = current_schema()
        AND tablename NOT IN ('schema_migrations', 'ar_internal_metadata', 'switchman_shards')
    LOOP
        EXECUTE format('SELECT EXISTS (SELECT FROM %I WHERE %s)', relation,
            CASE relation WHEN 'accounts' THEN 'id <> 0'
                          WHEN 'settings' THEN 'name NOT IN (''session_secret_key'', ''encryption_key_hash'')'
                          ELSE 'true' END) INTO occupied;
        IF occupied THEN dirty := array_append(dirty, relation); END IF;
    END LOOP;
    IF dirty IS NOT NULL THEN
        RAISE EXCEPTION 'Test database is not empty! Tables with data: %', array_to_string(dirty, ', ');
    END IF;
END $$;
