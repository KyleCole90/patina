# Canvas task CLI

Build with `cargo build -p canvas-cli` from the Rust workspace. Run the
resulting `canvas` binary from the Canvas application root. Supply one
Rake-style task name, including any bracketed arguments, as a single
argument. Existing scripts continue to use their original tools.

```sh
canvas i18n:generate_js
I18N_JS_PRECOMPILED=1 canvas i18n:generate_js
canvas graphql:schema
```

* `i18n:check_js` and `i18n:extract_js` run the project's Yarn tasks.
  Generation runs extraction unless the precompiled flag is set.
  It reads the generated JS index, Canvas and plugin locales, and
  community links and writes one JSON file per locale under
  `public/javascripts/translations`. The locale Ruby files declare
  ordinal functions, represented as empty objects in JSON.
* `graphql:schema` writes `schema.graphql` and Apollo's
  `ui/shared/apollo-v3/possibleTypes.json` from the introspection
  snapshot used by the Rust endpoint. Regenerate the snapshot when
  the GraphQL API changes. This command does not boot the Rails app.
* `css:styleguide` ports DressCode: it writes the same
  `app/views/info/styleguide.html.erb`, highlighting `html` code blocks
  with a port of Pygments' HTML lexer. A block in another language, or
  one with `<script>` or `<style>`, is an error.
* `lint:render_json` invokes the existing Prism tool, which requires
  the project's Ruby gems.
* `remove_schema_signature` and its alias `remove_schema_sig` rewrite
  top-level model, model spec and fixture files. The legacy expression
  matches a signature only if it occupies the entire file.
* `canvas:upload_sentry_sourcemaps[token,url,org,project,version]` uses
  Yarn or the global sentry-cli when `SENTRY_CLI_GLOBAL=1`. Like Rake,
  the task takes a token in its argument. Avoid exposing it in logs.
* `canvas:seed_consul` and `canvas:seed_vault` use curl and the
  `RAILS_ENV` section of rendered YAML under `config/` (development by
  default). Consul writes with CAS zero. Vault mounts KV version 1.
  AWS IAM authentication also requires the Vault command-line client.
* `spec:server:start`, `stop`, `restart` and `status` use
  `tmp/pids/spec_server.pid`. The legacy `script/spec_server` is absent
  from this checkout, so a fresh start fails.

## Build and operator commands

* `canvas:compile_assets` and `canvas:compile_assets_dev` honor the Rake
  build switches and concurrency limit. They invoke Yarn for revisioning
  and webpack. `css:compile` writes default variables before building CSS.
* `brand_configs:write` and `brand_configs:generate_and_upload_all` read
  Switchman schemas in the configured database. Both clean up unused
  themes older than a week unless `BRAND_CONFIG_MD5` selects a theme.
  The latter also writes the default and high contrast themes.
* `canvas:cdn:upload_to_s3` uploads new paths from `public/dist` with
  curl's AWS signing support. Supply rendered Canvas CDN configuration
  and credentials. It does not use an EC2 instance metadata provider.
* `lti:local_vs_binding_diffs[output.csv]` compares local registrations
  with their template bindings. Omit the brackets to print CSV.
* `doc:api` and `doc:openapi[path]` use the `canvas-docs` crate, which
  reads `config/routes.rb` and the YARD comments in the controllers
  without Ruby. `doc:api` writes HTML to `public/doc/api`, or Markdown
  to `public/doc/api_md` with `OUTPUT_FORMAT=markdown`. Set
  `INCLUDE_INTERNAL_API_DOCS=true` to include internal APIs.
  `doc:openapi` writes `public/doc/openapi/canvas.openapi.yaml` unless
  you give a path.
* `i18n:check`, `i18n:check_rb`, `i18n:i18n_environment`, `i18n:extract`,
  `i18n:generate` and `i18n:generate_lolz` parse Ruby, ERB and feature
  flag sources in Rust; they need no Ruby. `i18n:import[source,translation]` is interactive on
  conflicts. `i18n:autoimport[translation,source]` discards mismatches.
  Use `i18n:lock -- -lfr key.path` to copy a value into locales.yml.
* `default`, `spec` and the spec selectors use the bundled RSpec
  adapter. `coverage:report[glob]` uses SimpleCov. The installed adapter
  lacks the legacy spec_opts setter, so the selectors that use it still
  fail. The legacy statistics hook also needs a top-level CodeStatistics.
  Selected tests can load their own Rails environment.

Database tasks use canvas-db's connection settings and the database for
`RAILS_ENV` (e.g. `CANVAS_DATABASE_TEST` in test). Run in the intended
environment and supply database credentials as for the Rust server.

## Database operations

For setting writes, install the matching `canvas-console` alongside
`canvas` on PATH or set `CANVAS_CONSOLE` to its path. The CLI passes the
same database URL to the console. Redis uses `CANVAS_REDIS_HOST`,
`CANVAS_REDIS_PORT` and the test environment's `PARALLEL_INDEX`.

* `db:generate_security_key` initializes a short or missing encryption
  key in the current environment's security.yml mapping. The YAML
  loader rejects aliases like the Rake generator. `db:load_environment`
  checks the rendered key and domain. `db:reset_encryption_key_hash`
  updates the stored hash after an intentional change.
* `db:create_default_accounts`, `db:configure_default_settings`,
  `db:load_notifications`, `db:evaluate_notification_templates` and
  `db:generate_data` initialize the built-in data. `db:load_initial_data`
  runs the setup tasks on a migrated database, including admin setup. Use
  `db:initial_setup` for the migration and seed together. This requires
  `canvas-migrate` on PATH or a path in `CANVAS_MIGRATE`.
* `db:configure_admin` reads `CANVAS_LMS_ADMIN_EMAIL` and
  `CANVAS_LMS_ADMIN_PASSWORD`. Without both values it prompts outside
  test and skips setup in test. It checks the site admin account before
  the default account, registers the user if needed, rotates the password
  and grants both AccountAdmin roles. Only new logins get an email channel.
  A rejected password prints a warning. In test, check stderr even on exit 0.
* `db:create_user` stops at shard selection. Canvas disables
  `Shard.activate!`, so selecting a shard returns NotImplementedError
  and exits 1 without creating a user.
* Set `CANVAS_LMS_ACCOUNT_NAME` for `db:configure_account_name` and
  `CANVAS_LMS_STATS_COLLECTION` for `db:configure_statistics_collection`
  outside test. The latter refreshes account counts and historical series.
* `db:set_ignored_columns[accounts,first+second]`,
  `db:get_ignored_columns[accounts]` and
  `db:clear_ignored_columns[accounts]` use the configured Consul service.
  The CLI checks PostgreSQL columns directly. Use model-backed tables.
* `ci:discard_past_quiz_event_partitions` changes the retention setting.
  `canvas:quizzes:create_event_partitions` creates missing monthly tables.
  `canvas:quizzes:dump_events[submission_id,output.json]` uses the Canvas
  question serializers to export the current submission attempt.
* `canvas:quizzes:generate_events_from_snapshots[quiz_id]` reports the
  snapshot count and exits 1 with the Rake task's undefined `events`
  NameError. The CLI leaves the database unchanged, matching the rollback.
* **Destructive** `db:nuke` marks attachments deleted and cleans up
  related records before failing on PostgreSQL. The legacy SQLite
  reset is unavailable. Do not run this command on a live database.

For `i18n:export`, use the desired working tree and a previous YAML file
or Git revision. An empty base exports all strings. The CLI leaves the
output in en.yml. Publishing and changing branches are manual.
