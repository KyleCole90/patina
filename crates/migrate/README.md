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
canvas-migrate development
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
* Production, interactive installer prompts, security.yml generation,
  CDN uploads, Redis invalidation, and down migrations are outside this
  executable. Use the existing deployment workflow for those operations.
  Do not run against a live populated installation. Populated data fixes
  have less verification than fresh installs.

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
