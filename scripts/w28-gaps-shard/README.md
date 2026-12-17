# Switchman on separate PostgreSQL servers

Rust uses the login database's public.switchman_shards registry. Set
`CANVAS_DATABASE_SERVER_ID` to the login server's database.yml key
(defaults to RAILS_ENV, then test). Set `CANVAS_DATABASE_URL_<key>`
to a PostgreSQL URL for each additional server, preserving case.
The key is the exact database_server_id. Use the same database and
schema mapping in Rails and Rust. An unnamed shard uses public.

For cross-server joins the login database also needs postgres_fdw.
Provision a foreign server named for each key and a user mapping for the
app role with read access to the remote data. As the schema owner run
`psql -v shard_id=147 -f import.sql` against the login database, replacing
147 with the registered shard ID. Grant the app role USAGE on the resulting
canvas_fdw_147 schema and SELECT on its foreign tables. Keep this schema
under trusted ownership. Reimport after remote schema changes. A missing
import excludes that shard from request views. Transactional reads and
writes use the direct pool, independently of the foreign tables.

## Two-server regression fixture

Use isolated test databases and Redis. The seed and HTTP scripts reset data.
Both servers need the same Canvas schema. Give the second server the Rails
configuration key remote7 and use its public schema. In the wave 25
shell-dashboard shard seed replace the server.create_new_shard setup with
`shard1 = Shard.find_or_create_by!(database_server_id: "remote7", name: "public")`.
Run with W25_SET=shard. In the wave 27 shard seed look up the shard by
database_server_id instead of name. Save each seed's final JSON line.
Import the foreign schema on the login server as above.

Run oracle.rb with Rails runner and save the two stdout lines in a file.
Set SHARD_ORACLE to that file's absolute path and run
`cargo test -p canvas-db --lib remote_course_enrollment -- --ignored`.
Rails and Rust each insert and roll back the enrollment, so the sequence
numbers differ. The test checks the returned shard and local key and
compares every other column. Run this before seeding a persistent
enrollment with the same student, role and section for attendance tests.

For HTTP parity run the wave 27 shard diff with SHARD_POSTGRES set to
w28-postgres-7, CANVAS_DATABASE_TEST set to canvas_test_7 and the two
seed files followed by the Rails and Rust origins. Use a fresh fixture
for each run. Only the generated account UUID and its copy in the LTI GUID
are normalized. The job's shard ID, serialized account key and singleton
are compared as stored.

## Enrollment HTTP callbacks

Start from the two seeds above, before running oracle.rb or seeding
attendance. Use a fresh remote course with no default section or student
shadow and an enrollment sequence starting at 1. Run the same HTTP diff
with `SHARD_ENROLLMENTS=active`, then `accept`, then `reject`, restoring
both databases and their sequences before each run. The Rails container
must be named w28-rails-<slot> and have the same database.yml as the seed.

The open-source User model leaves shadow synchronization to the deployment.
Without a shadow the Rails insert violates the enrollment user foreign key.
The diff runs shadow.rb on Rails only, after taking the initial snapshots.
Rust creates the missing row itself. The comparison covers the complete
shadow, home user, default section, account associations, delayed job,
enrollment, state, scores and metadata. It normalizes the generated
enrollment UUID. Logged-out and unauthorized Rust requests must leave
both databases unchanged.
