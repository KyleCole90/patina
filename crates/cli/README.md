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
* `css:styleguide` and `lint:render_json` invoke the existing DressCode
  and Prism tools, which require the project's Ruby gems.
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
