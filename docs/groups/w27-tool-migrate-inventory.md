# Wave 27 migration inventory

At f8f61656ae6 the repository has 95 migrations in db/migrate, 53
predeploy and 42 postdeploy. No other tracked gem or plugin migration
directory contributes files. The Switchman jobs migration is in db/migrate.
Two brand rebuilds run outside test, the final cleanup only in test,
and two embedding migrations depend on pgvector availability.

* lib/tasks/canvas.rake wraps predeploy and tagged migrations in Switchman
  and rebuilds test databases via db:migrate. lib/tasks/db.rake clears the
  schema cache. Rails stores versions in schema_migrations and environment,
  lock and guard state in ar_internal_metadata.
* lib/tasks/rspec.rake calls db:test:prepare. spec/spec_helper.rb cleans up
  test data. There is no tracked schema dump or db/seeds.rb. The parallel
  spec script dumps canvas_test into canvas_test_tmpl and clones each slot.
* build/new-jenkins/{consumer-smoke-test,docker-compose-setup-databases}.sh
  use db:migrate. script/common/canvas/build_helpers.sh migrates development
  and test, and runs db:initial_setup for new local installs as documented
  in doc/docker/developing_with_docker.md. lib/tasks/db_load_data.rake
  handles security key generation, accounts, admin, reporting, settings
  and notifications. No canvas:setup_first_time task found.
* Keep the Rust binary opt-in. Compare isolated databases before changing
  any harness, template or deployment commands. No web fallback sites.
