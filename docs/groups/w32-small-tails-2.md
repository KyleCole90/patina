# w32 small-tails-2

Slot 11, Opus. Four leftovers from w32 small-tails: the alerts cache format,
the `canvas_cdn.yml` Consul fallback, the cli shard walk across database
servers, and the theme editor's fixture. The Datadog client's self-telemetry
packets were skipped, as the brief said.

Harnesses (notes in `/scratch/wave32/small-tails-2/`):

- `h/`: the w32 small-tails harness, renamed to the `--internal` network
  `w32-small-tails-2-net` (198.51.100.0/24). It runs two Postgres servers
  (pg1 = server `test`, pg2 = server `remote12`), Redis, and the Consul,
  StatsD and S3 loopback fake. Outbound was checked as blocked. The Consul
  fake gained `fail_keys` (500 for matching KV paths).
- `h/alerts_mixed.py`: runs `Alerts::DelayedAlertSender.process` twice on
  one restored DB and Redis, the second run on the other side
  (Rails>Rust, Rust>Rails, Rust>Rust). It compares messages and the
  `rails80:alerts*` keys and values with Rails>Rails.
- `h/cli2_gate.sh`: `rake brand_configs:generate_and_upload_all` vs
  `canvas brand_configs:generate_and_upload_all` on the same restored state.
  It compares every file under `public/dist/brandable_css`, the
  `brand_configs` rows on both servers, and `config/canvas_cdn.yml.cached`.
- `h/jobprobe.py` (BrandConfigReconciler) with a seeded Consul
  `canvas_cdn.yml`.
- `theme/run.sh`: starts slot 11's Rails and Rust servers with a
  `canvas_cdn.yml` per case. It seeds a root account with a brand and a
  sub-account, then compares `GET /accounts/:id/brand_configs`: status,
  `<title>`, and `ENV.brandConfigStuff.baseBrandableVariables` and
  `brandableVariableDefaults`.

## Result

| Item | Gate | Before | After |
|---|---|---|---|
| (1) Alerts last-sent cache | `alerts_mixed.py`, 3 orders; `alerts_gate.sh` once, twice, twice-redis | Rust kept `canvas:alerts:<shard>:<alert>:<usec>:<user>` with an epoch value. Rails>Rust and Rust>Rails re-sent: 16 messages instead of 8. | 3 of 3 identical: 8 messages and the same 4 keys with byte-identical values. once and twice identical. twice-redis: the alert keys are identical. Rails also caches its own account and settings lookups. |
| (2) `canvas_cdn.yml` Consul fallback | cli: cdn-consul, cdn-file-wins, cdn-consul-bare, cdn-cached. Brand job: consul, consul-bare. Brand job file cases: manifest, nomanifest, cdn, cdn-nomanifest, cdn-bare | Rust read only the file and credentials, so a host set only in Consul was lost (cdn-consul and the brand job's consul case differ). | cli 4 of 4. Brand job: 5 of 5 file cases, and consul and consul-bare identical in files, rows, ErrorReports and the `.cached` file. The only diff is Rails' boot reading `ha_cache.yml` (4 GETs, no side effect, from an earlier initializer, as in w32 small-tails' statsd gate). |
| (3) cli `brand_configs:write` on every server | cli2 `remote`: shard 2 on `remote12` with 3 brand configs (one with a parent on shard 1, one whose parent is gone) | Shard 2's `public` schema was read on pg1, which is the default shard again. pg2's brands were never written. | identical: 24 files, the rows on both servers, cleanup on both servers |
| (4) Theme editor base variables | theme plain, cdn, cdn-bare, each on the root (no parent brand) and a sub-account (parent brand) | `brand_base_variables.json` and `brand_variable_defaults.json` were fixtures dumped from Rails. With a CDN host, 7 image variables lacked the host. With a bare host, Rails returned 500 and Rust returned 200. | 6 of 6 identical. cdn: images carry `https://cdn.example.invalid/dist/...`. cdn-bare: both return 500 with title `Themes: <account>`. |
| Gate 4 | One mutant build: old alerts key prefix, no Consul fallback, the default-server pool for every shard, a theme without the CDN host | | alerts-mixed 3, cli remote 1, cli cdn-consul 1, brand job consul 3 (files, cached, gets), theme cdn 2. All caught. |

`write-safety/check.py`: 0 fallbacks after a write.

## What changed

- **Alerts** (`web/src/job_handlers/periodic/alerts.rs`): the key is
  `[alert, user_id].cache_key` under RedisCacheStore's namespace,
  `rails80:alerts/<id>-<updated_at %Y%m%d%H%M%S%6N>/<user>`. The value is
  the `Marshal70WithFallback` entry Rails writes: a mark byte, then
  `Marshal.dump([today])` of a UTC `ActiveSupport::TimeWithZone`. Rust
  reads Rails' entries and its own. Anything else is a miss, as in Rails.
  A unit test pins the bytes Rails wrote.
- **CDN config** (`migrate/src/cdn.rs`): `cdn::config` is
  `Canvas::Cdn.config`. It takes the yml section, else
  `DynamicSettings.find(tree: :private)["canvas_cdn.yml", failsafe_cache:]`
  (a Consul error reads as `{}`, as `load_config_from_consul` rescues it),
  then merges `canvas_cdn_creds` over it. `host` and `Bucket::load` use it,
  and so does the cli's `Cdn`, which used to read the yml alone without
  the credentials. Paths honor `CANVAS_ROOT`.
- **cli shard walk** (`cli/src/brands.rs`): shards come in Switchman's
  order (`database_server_id IS NOT NULL, database_server_id, id`). Each
  shard reads and cleans up through `canvas_db::shards::shard_pool`, so
  it uses its own server's connection (`CANVAS_DATABASE_URL_<server>`).
  The progress line is `Shard#description`.
- **Theme editor** (`web-accounts/.../brand_configs.rs`):
  `baseBrandableVariables` is `Theme::render` of the base brand's
  variables, and `brandableVariableDefaults` and `process_variables` use
  `Theme::variables_map`. The theme is loaded once per process with
  `Canvas::Cdn.config`'s host, like Rails' memoized
  `variables_map_with_image_urls`. Both fixtures are deleted. A bare host
  raises Rails' `NoMethodError`. `brand_named_colors.json` stays because
  `migrate::brand::shade` reads it.
- **Raised pages** (`web-core/src/page/error_pages.rs`): when the action
  noted an `@page_title` before it raised, `<title>` keeps it and the
  template's "Page Error" becomes the header title. That is `_head`'s
  `@page_title || yield(:page_title)`. The only noted page with a title is
  the theme editor's.

## Landed

| SHA | What |
|---|---|
| 32c6ae05039 | Cargo.lock: canvas-web-accounts depends on canvas-migrate |
| eafd92ad28b | alerts cache, CDN Consul fallback, cli shard walk, theme editor Theme, raised-page title |

No new crates. No spec patches.

## Left

- **Page shell asset host.** With a `canvas_cdn.yml` host, Rails puts the
  host on every fingerprinted script and stylesheet in the layout
  (`https://cdn.example.invalid/dist/webpack-production/...`, the timezone
  files, brandable_css). Rust's layout leaves them host-less. The theme
  gate's `-v` shape check showed this on every case with a host. With a
  bare host, Rails' layout uses `request.protocol`
  (`http://cdn.example.invalid/...`) for those. This lives in web-core's
  shared page assets, affects every page, and was outside this brief.
- Rails' boot reads `ha_cache.yml` from Consul whatever the cache store
  is. Rust's console boot doesn't. These reads have no side effect.
- Datadog client self-telemetry: skipped per the brief.
