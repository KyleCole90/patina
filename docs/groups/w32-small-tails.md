# w32 small-tails

Slot 11, Opus. Four leftovers: StatsD settings, CDN hosts on brand
defaults (and the CLI's duplicate brand logic), the w30 "left" items
the w31 reports didn't close, and a race the benchmark found.

Harnesses:

- `/scratch/wave32/small-tails/h`: the w31 harness, renamed to the
  `--internal` network `w32-small-tails-net` (198.51.100.0/24). It
  runs two Postgres servers, Redis, and the Consul/StatsD/S3 loopback
  fake. Outbound was checked as blocked.
- For each job gate, `jobprobe.py` runs one Rails worker and one
  `canvas-console jobs run` on the same restored state. It compares DB
  rows, Redis keys, files, Consul traffic and the StatsD packets the
  fake received.
- The CLI gate runs `rake brand_configs:generate_and_upload_all` and
  `canvas brand_configs:generate_and_upload_all` on the same restored
  state.
- The race gate is `rust/scripts/w32-small-tails/participant_race.py`
  on slot 11's Rails and Rust test servers.

## Result

| Item | Gate | Before | After |
|---|---|---|---|
| (1) StatsD env and boot | `statsd_gate.sh`, 10 cases (HaStore direct job): consul, consul-inv, file, none, env, env-merge, dog, dog-file, bad-bool, consul-down | The `INST_STATSD_*` and `INST_DOG_TAGS` settings were ignored. With Consul down, Rust booted with StatsD off. | 9 identical. bad-bool: both refuse to boot. The one diff is that Rails' boot reads `ha_cache.yml` from Consul before it raises. That is a read with no side effect, from an earlier initializer. |
| (2a) Brand files (BrandConfigReconciler job) | `brand_gate.sh`, 5 cases: manifest, nomanifest, cdn, cdn-nomanifest, cdn-bare. Compares 6 files by md5, rows on both servers, and `error_reports` | With a CDN host, Rails' fingerprinted image defaults start with the host and Rust's didn't (cdn diff). For a host with no scheme, Rails raises and Rust wrote files. | 5 of 5 identical, including the 2 `brand_config_reconciler` ErrorReports for cdn-bare |
| (2b) Brand rake tasks (canvas-cli) | `cli_gate.sh`, 4 cases: manifest, nomanifest, cdn, cdn-bare. Compares every file under `public/dist/brandable_css` plus the rows | The CLI had its own copy of the theme | 4 of 4 identical. cdn-bare: both exit with `undefined method 'protocol' for nil` and write nothing. |
| (3) Alerts last-sent cache (w30 regional) | `alerts_gate.sh`: once, twice, twice-redis | Rust always cached in Redis. Rails' `:null_store` re-sends on a second run. | once and twice identical. twice-redis: messages identical, but the Redis key and value format differ (see Left). |
| (4) Participant race | `participant_race.py`: 40 students, 8 concurrent first GETs of the topic page each, 3 rounds (960 requests per server) | G4 build without the retry: Rust returned 184 of 320 as 500 | 960 of 960 were 200 on both servers, with 1 participant row per student and the same shape. Postgres logged hundreds of unique violations during the Rust run, so the retry really ran. |
| Gate 4 | One mutant build: env settings ignored, no CDN host, alerts always cached, no retry | | statsd-env 1, brand-cdn 1, cli-cdn 1, alerts-twice 2, race 1 (184 × 500). All caught. |

`write-safety/check.py`: 0 fallbacks after a write.

## What changed

- **StatsD** (`web/src/job_handlers/statsd.rs`) ports
  `config/initializers/inst_statsd.rb` and `InstStatsd`:
  - It takes the yml section, else Consul `private/statsd.yml` with
    the failsafe file, runs `validate_settings` on it (an invalid key
    raises), and merges the result over `env_settings` (`INST_STATSD_HOST`,
    `_PORT`, `_NAMESPACE`, `_APPEND_HOSTNAME` with Rails' boolean check,
    `INST_DOG_TAGS`).
  - It resolves once, in `canvas_server::boot` and the console's
    `jobs run`, like `to_prepare`. A Consul error with no cache file
    fails the boot, as in Rails. I matched Rails rather than keeping the
    old behavior: booting with StatsD silently off hid the outage.
  - Without dog tags, packets use statsd-ruby's format: namespace
    prefix, `::`/`:|@` sanitizing, and `append_hostname`.
  - With dog tags, packets use dogstatsd-ruby's format:
    - the `short_stat` name
    - `DD_TAGS`/`DD_ENV`/`DD_SERVICE`/`DD_VERSION`/`DD_ENTITY_ID` global tags
    - the dog tags and the `host:` tag
    - origin detection (`|c:` container id from cgroup or mountinfo,
      `|e:`, `|card:`)
    - unix `socket_path`
  - `distributed_increment` keeps the gem's double `stat_name_for`.
  - The mailbox metrics now pass Rails' `short_stat` and tags.
- **Brands** (`migrate/src/brand.rs`): one `Theme` renders
  `all_brand_variable_values` for both `BrandConfig#save_all_files!`
  and the CLI's `brand_configs` tasks.
  - `cli/src/brands.rs` keeps only its shard walk and S3Uploader
    writes. It lost its copies of the defaults, values and shading.
  - A fingerprinted image default is `canvas_cdn.yml` `host`
    (credentials first) joined to the `/dist/...` path. The md5 still
    hashes the host-less path.
  - A host with no URI scheme raises Rails' `request.protocol`
    NoMethodError.
  - `shade` follows `CanvasColor`: named colors, the first 3-8 hex
    digits (anything else is white), float truncation, and no alpha
    suffix when the alpha is FF. The old migrate copy kept `FF` and
    errored on bad colors.
  - `periodic/brand.rs` writes the `brand_config_reconciler` ErrorReport
    on the default shard when a repair fails, as `handle_error` does.
- **Alerts** (`periodic/alerts.rs`): the last-sent check uses Redis only
  when `Canvas.cache_store_config_for(Rails.env)` (Consul, else the yml)
  names a Redis store. Otherwise it behaves like Rails' `:null_store`
  fallback, which never remembers a send.
- **Race** (`db/src/discussions_store.rs`): `save_topic_participant`
  runs in a savepoint, and on a unique violation rolls back and tries
  once more. That is `DiscussionTopic.unique_constraint_retry(1)`, and
  it covers every `update_or_create_participant` caller (pages, state
  routes, GraphQL, `mark_thread`).

## w30 "left" items checked against head

| Report | Item | Status |
|---|---|---|
| shards-tail | boot key check, `user_associated_accounts` | closed by w31 small-tails (cd9f5bda0e4) |
| regional | StatsD Consul fallback, brand digest without a manifest | closed by w31 small-tails |
| regional | alerts cache in test mode | fixed here (item 3) |
| jobs-framework | RetriableError | w32 jobs-tail owns it |
| jobs-framework | copyworker skipped BackgroundJob rows | closed by w31 jobs-gates |
| jobs-framework | InstFS multipart filename (Rails sends the Tempfile's full path) | not ported: it lives in the shared `LocalStore::store_attachment` (display name), InstFS only stores it, Canvas never reads it back, and the path is random per run |
| jobs-framework | backtrace frames, exception classes | inherent (Rust frames); classes are ported per site |
| gaps-external | GC error capture data | ported (`capture_in_thread` with Rails' thread-local-less fields); still no case triggers it |
| gaps-external | Rails Switchman thread race, real AWS/InstFS/Kaltura | not Rust behavior, out of scope |
| graphql-coverage | 17 documents | w31 GraphQL workers and w32 graphql-tail |

## Landed

| SHA | What |
|---|---|
| 094e5e3e72b | StatsD settings, CDN brand defaults and shared CLI theme, reconciler ErrorReport, alerts cache store, participant retry, race gate script |

## Left

- Alerts with `redis_cache_store`: Rust keeps its own key
  (`canvas:alerts:<shard>:<alert>:<updated_usec>:<user>`) and an epoch
  value. Rails writes `rails80:alerts/<id>-<usec>/<user>` with a
  Marshal'd `TimeWithZone`. Sends and skips match. Only a Rails and Rust
  worker sharing one cache would notice.
- Datadog client telemetry (`datadog.dogstatsd.client.*` packets every
  10 s) is not sent. These are the Ruby client's metrics about itself.
- `canvas_cdn.yml` is read from the file and credentials only. Rails'
  `load_config_file_or_consul` also falls back to Consul
  `private/canvas_cdn.yml`, and that path is still unported in
  `canvas_migrate::cdn` and the CLI.
- The CLI's `brand_configs:write` walks every shard's schema on the
  default database server, so it fails for a shard on another server.
  This was true before this wave.
- The theme editor page (`web-accounts` `brand_configs.rs`) still serves
  `baseBrandableVariables` from a fixture dumped from Rails. That fixture
  has dev-host digests and no CDN host. It could use `Theme` too.
