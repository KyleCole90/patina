# canvas-migrate

This opt-in CLI applies Canvas forward migrations on PostgreSQL. It uses
the Rails version table, records the environment and Switchman advisory
lock ID, and skips versions already present. It runs predeploy before
postdeploy, in version order within each phase. Versions are strings
because EnsureTestDbEmpty exceeds the range of a 64-bit integer.

Build from the Rust workspace with `cargo build -p canvas-migrate`.
Supply the target PostgreSQL URL in `DATABASE_URL`. Examples assume the
binary is on PATH.

```sh
canvas-migrate test prepare
canvas-migrate test predeploy
canvas-migrate test postdeploy
canvas-migrate test all public shard10
canvas-migrate development initial_setup
canvas-migrate production predeploy
canvas-migrate production postdeploy
```

* `prepare` creates the named database if missing and applies migrations.
  The name must be canvas_test or start with canvas_test_. Creation needs
  access to the postgres maintenance database and CREATEDB. Existing data
  is preserved. The last test migration checks the Rails empty-DB invariant.
* `all` is the default. Use existing schema names after the phase to run
  a specific shard list on the same database. Run once per database for
  multiple database servers. An omitted schema means public. Switchman
  registration and database provisioning remain separate operations.
* `test initial_setup` additionally loads the test defaults, Site Admin,
  roles, reports and notifications. This is for a fresh test installation
  without administrator credentials. Leave initial setup out of the spec
  template. Development migrations write brand files beneath
  `public/dist/brandable_css` or `CANVAS_BRAND_DIR`. `CANVAS_HOST` selects
  the host for absolute links in the attachment data fix.
* To trial a spec template, set DATABASE_URL to a new private test DB,
  run `canvas-migrate test prepare`, then clone that DB with PostgreSQL
  CREATE DATABASE ... TEMPLATE while no connections are open. The
  parallel spec harness still owns its shared template and slot resets.
* Production writes delayed jobs. Set CANVAS_DATABASE_SERVER_ID to the
  Switchman server ID for stranded jobs (defaults to production). The Rust
  worker must register `canvas_migrate::HANDLERS` alongside its domain
  handlers. Migration operations schedule bounded process_range jobs.
  Verify the worker configuration and rehearsal results before switching
  a deployment.
* The runner discovers installed pg_trgm and vector namespaces from
  pg_extension. It skips vector migrations when the extension is unavailable
  and omits trigram indexes if pg_trgm cannot be installed. Down migrations
  and shared harness changes remain outside this CLI.

## First installation

Use a fresh database. Start with a plain YAML security configuration at
config/security.yml or CANVAS_SECURITY_CONFIG. The generate_security_key
command takes the environment as its first argument and requires no database.
It replaces a missing or short encryption_key in that section and writes
the YAML with mode 0600. It preserves an existing key of at least 20
characters. If the file is absent, supply ENCRYPTION_KEY. Initial setup
checks the key against the database and refuses a populated installation.

Development and production initial_setup prompt for an administrator,
account name and usage statistics. To automate, set CANVAS_LMS_ADMIN_EMAIL,
CANVAS_LMS_ADMIN_PASSWORD, CANVAS_LMS_ACCOUNT_NAME and
CANVAS_LMS_STATS_COLLECTION (opt_in, anonymized or opt_out). Keep credentials
out of command lines. Test setup defaults to no administrator and opt_out.
Pass CANVAS_SECURITY_CONFIG explicitly to initialize the key hash in test
when comparing against a separate Rails boot.

## Services

* Configure CANVAS_REDIS_HOST for cache invalidation. The CLI uses the
  same Redis client as the web service. Audit files use local storage under
  CANVAS_ROOT. Use the same storage for the worker and migration command.
* For S3 brand uploads configure the environment section of
  config/canvas_cdn.yml or CANVAS_CDN_CONFIG with bucket, region,
  aws_access_key_id and aws_secret_access_key. CANVAS_CDN_BUCKET, AWS_REGION,
  AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY override those fields.
  CANVAS_CDN_ENDPOINT selects a path-style endpoint for testing. Uploads
  require curl with AWS SigV4 support and remove local files after success.
* For LearnPlatform unified IDs supply CANVAS_LEARN_PLATFORM_ENDPOINT
  and CANVAS_LEARN_PLATFORM_SECRET to the worker. The default service
  name is interop, configurable via CANVAS_LEARN_PLATFORM_SERVICE.

## Audit and parity checks

Run `python3 check_catalog.py` in this directory to compare the catalog
with the Rails sources. The SQL in sql/migrations.sql comes from the
sql.active_record events of a fresh db:migrate with pg_trgm and pgvector
available. To refresh, subscribe after loading the application and before
invoking the task, collect DDL through each INSERT into schema_migrations,
and group it under that version's migration header. Preserve separate
statement markers for migrations with disable_ddl_transaction!, including
concurrent indexes. Leave transaction control, metadata, conditional
operations and data changes to Rust. Partition templates use UTC calendar
months and ISO weeks. The brand defaults and asset hash come from
BrandableCSS.variables_map_with_image_urls and default_variables_md5.

For isolated databases in the test PostgreSQL container, run
`python3 compare.py RAILS_DB RUST_DB`. It checks public schema, rows
(including migration history and internal metadata) and sequence values
via the shared gate_db helpers. It validates then normalizes account and
course UUIDs, related LTI GUIDs, timestamps and pg_dump restriction
nonces. Compare the migration names in stdout separately. Each process
should apply zero migrations after the other. A Rails boot on an already
populated schema can also initialize encryption_key_hash and consume
Switchman sequence values independently of migration execution.

Use the fixture SQL only on disposable clones. It removes migration history
for selected fixes. Load fixtures/populated.sql on a fresh development
initial_setup with an administrator, then clone the result for each runner.
For the queue comparison, also load fixtures/production.sql and change
ar_internal_metadata.environment to production before cloning. For LTI
inheritance, start from the migrated development fixture and apply
fixtures/inherited.sql, optionally followed by fixtures/forced.sql. Compare
before running workers. The comparison checks queued YAML, relative run
times, callback rows and serialized submission versions. It normalizes
generated credentials, tokens, timestamps and operation times.

For a second production worker comparison apply fixtures/checkpoints.sql
after migration. Rails uses the account flag to decide whether creating the
child submission should also create the parent. Invoke jobs in ID order
on each clone before comparing snapshots. Compare range handlers on a
fresh pair of clones of the first worker result. Run due jobs only when
testing the live worker, since audit cleanup is scheduled 90 days later.
