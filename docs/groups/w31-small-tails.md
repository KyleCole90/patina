# w31 small-tails

Slot 17, Opus. Four small parity gaps left by the w30 reports, plus
a sizing of two Ruby-only dev tools. Harness:
`/scratch/wave31/small-tails/h` (copied from w30 regional, on the
`--internal` network `w31-small-tails-net`, 198.51.100.0/24: two
Postgres servers, Redis, and the Consul/StatsD loopback fake) and the
slot 17 Rails and Rust test servers for the HTTP gate. Each gate runs
Rails and Rust on the same restored state.

## Result

| Item | Gate | Cases | Before | After |
|---|---|---|---|---|
| (1) boot key check | `key.py`: boot outcome, `settings` rows and sequence, Redis | missing, current, wrong, wrong + `UPDATE_ENCRYPTION_KEY_HASH`, previous key, previous key given as an integer, NULL value, current + override | Rust never checked or wrote the hash, so 4 cases differ by construction (wrong booted; missing, NULL and override not written) | 0 diffs, 8 of 8 |
| (2) associated accounts | `uaa_diff.py`: status, body and the `page_views` rows each request writes | API page views, CSV page views and admin merge, as a root admin, as the deleted sub-account's admin, and as the user | Root admin: Rails shows the deleted account's page view and lists it in the merge options; Rust didn't | 5 of 7 identical. The 2 other cases are refusals (403/401) where Rails also writes a page view row. That is a shared-layer gap, listed under "Left". |
| (3) StatsD settings | `statsd_gate.sh` (HaStore direct job): fake-received packets, `config/statsd.yml.cached`, rows, Redis, Consul traffic | Consul only (with and without invalidation), the file wins, neither | Without the file, Rust skipped the gauge and the HaStore job | 0 diffs, 4 of 4 (packet `consulns.ha_store_...:1\|g`; cache file bytes match, including `--- \n` for no value) |
| (4) brand digests | `brand_gate.sh` (BrandConfigReconciler on shard 2): rows on both servers, 6 files (name + md5) | with `rev-manifest.json`, without it | Without the manifest, Rails writes `variables-dc792a5d...` with `/images/`-stripped defaults. Rust always wrote the baked `9dec371a...` | 0 diffs, 2 of 2 |
| Gate 4 | one mutant build covering all four items | (see below) | | items 1-4: 1, 3, 2 and 1 diffs (all caught) |

Gate 4 mutant (one incremental build, then reverted; the clean tree
matched the landed files byte for byte): (1) never abort on a
mismatch -> `wrong` booted in Rust (1 diff); (2) re-add
`workflow_state = 'active'` -> API page views, CSV and merge options
for the root admin (3 diffs on top of the 2 refusal rows); (3) skip
the Consul fallback -> no packet and no cache file (2 diffs);
(4) keep `/images/` in default images -> all 6 brand files differ
(1 diff).

The "Before" column was not run on the cp30 binary. It follows from the old code, and gate 4 shows the gates catch each gap.

`write-safety/check.py`: 0 fallbacks after a write.

## Landed

| SHA | What |
|---|---|
| cd9f5bda0e4 | Boot key check, StatsD Consul fallback, runtime brand digest, associated accounts. |

## What changed

- `security_yml::validate_encryption_key` (web-core), called from
  `canvas_server::boot`. It ports `CanvasSecurity.validate_encryption_key`:
  if the stored hash matches the current key or a `previous_encryption_keys`
  entry, boot continues. If no row exists, the value is NULL, or
  `UPDATE_ENCRYPTION_KEY_HASH` is set, it writes the current key's hash.
  Otherwise boot aborts with Rails' message. An unreadable settings table
  skips the check. `EncryptionKeys` now carries the previous keys.
  `canvas_db::settings::set` is `Setting.set`'s row write. Rails also runs
  `MultiCache.delete("all_settings")`, which is not modeled: it is the
  null store in test, and Rust reads rows.
- `job_handlers::statsd::settings` is `InstStatsd.settings`: the
  `config/statsd.yml` section, else Consul `private/statsd.yml`. It counts
  only a non-empty hash. `dynamic_settings::Proxy::failsafe_cache()` ports
  `failsafe_cache:`: it writes `config/<key>.cached` when Consul's answer
  changes (Psych dump) and reads that file when Consul fails. The direct
  `MultiCache.validate_consul_event` job no longer needs StatsD. Only the
  cron does, as in `periodic_jobs.rb`.
- `canvas_migrate::brand`: deleted `brand.json`. Defaults and
  `default_variables_md5` come from `config/brandable_css.yml`, the
  variables JSON and `public/dist/rev-manifest.json` at run time. A
  missing manifest counts as `{}` outside production, like
  `Canvas::Cdn::Registry::Gulp`. Default images lose `/images/`, like
  `brand_variable_value`.
- `db::user_associated_accounts`: no `workflow_state` filter, ordered by
  `user_account_associations.depth` like `User#associated_accounts`.
  The policy checks in Rust, as in Rails, then decide which accounts
  count. A deleted account's own admin is refused, and its root admin
  is granted.

## Item 5: Ruby-only dev tools (report only, not ported)

| Task | What it does | Runs today | Port cost |
|---|---|---|---|
| `css:styleguide` (`lib/tasks/css.rake`, also from `canvas:compile_assets` unless `COMPILE_ASSETS_STYLEGUIDE=0`) | `bin/dress_code config/styleguide.yml`: scans `app/stylesheets/**/*.scss` for `/* @styleguide <name> ... */` blocks (35 blocks), renders each block's Markdown with Redcarpet, highlights its fenced code with Pygments (Python, 30 `html` blocks, also inlined raw as a live example), and renders `doc/styleguide/template.mustache` into the gitignored `app/views/info/styleguide.html.erb` (85 KB). | Yes, offline in 0.7 s. | Medium, not trivial. The gem is 157 Ruby lines, and Rust already has `crates/redcarpet`. Byte-identical output needs a Pygments-compatible HTML lexer and formatter (the hard part, ~300-500 lines plus a corpus check against the 30 blocks) and a small Mustache renderer. About a day with its gate. Note: the Rust `/styleguide` route already answers with Rails' missing-template page, so the output only matters on hosts that build it. |
| `lint:render_json` (`lib/tasks/canvas.rake`) | `script/render_json_lint`: parses every `app/controllers/*.rb` with Prism's RubyParser translation and flags `render json: x.to_json(...)` where `x` is not a literal. | Runs in 2.6 s but **fails on stock Canvas**: 8 violations (block_editor_templates_api:196, calendar_events_api:717, course_paces:620, courses:4051, files:1705, outcome_groups_api:327, release_notes:30, 50). So no CI runs it. | Small to medium. It needs a Ruby AST, not tokens: the check is "the first keyword argument's value is an outermost `.to_json` call". Options: the `ruby-prism` crate (bindgen, so libclang in the musl build) or extending the i18nliner tokenizer in `crates/cli` with an expression parser (~200 lines, parity risk). Low value while the lint itself fails. |

## Left

- **New gap (shared layer, not ported):** `page_view::layer` skips page
  views for every 4xx/5xx response ("a filter that rendered"). Rails
  still runs `log_page_view` when `authorized_action` refuses *inside*
  the action, so `page_views#index` 403 and `users#admin_merge` 401 each
  write a row in Rails and none in Rust. Fixing this needs per-route
  knowledge of whether a refusal came from a `before_action` or from the
  action. It belongs to whoever owns `web-core/page_view.rs`.
- StatsD: Rails' boot raises when Consul fails with no cache file. Rust
  then leaves StatsD off. `InstStatsd` env settings
  (`INST_STATSD_HOST`, `INST_DOG_TAGS`, `append_hostname`) are not read
  by Rust. That was already true before this wave.
- Brand image defaults never get the `canvas_cdn.yml` `host` prefix that
  Rails' `image_url` adds when a CDN host is set. This was true before
  too. `crates/cli/src/brands.rs` keeps a separate copy of the theme
  logic, which could share `canvas_migrate::brand`.
