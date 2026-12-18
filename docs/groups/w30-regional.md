# w30 regional

Slot 3, Opus. Covers the cp29 part-3 rows "jobs-periodic / shards" and
"cache/daemon": cross-region fan-out, remote BrandConfig parent chains,
the UK Federation refresh, localized alert emails, and HaStore
`validate_consul_event`.
Harness: `/scratch/wave30/regional/` (two Postgres servers, Redis, and a
loopback fake for SAML metadata, Consul and StatsD on an `--internal`
network, 203.0.113.0/24). Each gate runs Rails and Rust on the same
restored databases and diffs rows, Redis keys, files and fake traffic.
`noreg` is the shipped `database.yml` (no `region:`); `reg` gives the
default server `us-east-1` and `remote12` `eu-west-1`.

## Result

| Gate | Cases | After |
|---|---|---|
| Periodic fan-out (`probe.py`) | 9 tags x noreg/reg | 0 / 0 diffs |
| UKFed `refresh_providers` (`ukfed.py`) | v1, v2, bad-sig, expired, unsigned x reg; v1, v2, bad-sig x noreg | 0 diffs each |
| `BrandConfigReconciler.process` remote chains (+ canvas-migrate `save_files`) | stale, current and orphaned accounts on shard 2 | 0 diffs (rows + 6 files) |
| `Alerts::DelayedAlertSender.process` localized | fr, es, ja recipients; email + daily summary | 0 row diffs (19 rows) |
| HaStore / `MultiCache.validate_consul_event` | noreg/reg x periodic/direct x invalidate yes/no | 0 diffs each (8 cases) |
| Gate 4: `region::plan` forced inline | fan-out reg, HaStore reg | 9 and 4 diffs (caught) |
| `canvas-jobs` lib tests | against the slot DB | 61 passed |

The "before" side was not run on the cp29 binary. At cp29 these paths
ignored `region:` (the gate 4 mutant shows the cost: 9 fan-out diffs),
resolved `shard~md5` BrandConfig parents only on the local shard,
sent alert emails in English only, and keyed HaStore probes without the
`rails80:` prefix.

`write-safety/check.py`: 0 fallbacks after a write.

## Landed

| SHA | What |
|---|---|
| b9b9ea5c309 | Regions, remote brand chains, UKFed, alert locales, HaStore. |

## What changed

- `canvas_jobs::periodic::region`: `DatabaseServer.send_in_each_region`
  (inline without regions; otherwise inline or async here plus one job per
  other region on its first shard) and
  `PeriodicJobs.with_each_shard_by_database_in_region` (strand per server,
  pending-strand skip, local offset, jitter, job clusters). The
  `PeriodicJobs.with_each_shard_by_database_in_region` job it enqueues for
  other regions is registered (`registry/regional.rs`).
  `db_config` reads `region:` and the server order.
- IncomingMail, Bounce, NotificationFailure, LiveEvents heartbeat and
  HaStore crons go through `region::send_async`.
- UKFed: the cron runs `refresh_providers` on every non-held shard and
  saves each provider as Rails does (`populate_from_metadata` always marks
  the record changed), then enqueues the other regions' job with
  `shard_scope:`.
- BrandConfigReconciler: first parent from the account chain or Site
  Admin on the default shard; new parents are `"<shard>~<md5>"` across
  shards; orphan detection looks the parent up on its own shard.
  canvas-migrate `save_files` follows `shard~md5` parents to the other
  shard's database.
- Alerts: locale from course, then user, then account default; subject,
  body and summary from `messages.alert.*` with locale number formats.
- HaStore probe keys carry Canvas' `rails80:` cache prefix.

## What's left

- Alerts: Rust always records "last sent" in Redis (production's
  `redis_cache_store`); the Rails test env uses a null cache, so a
  repeated run in test mode would differ. Not a localization issue.
- StatsD settings: Rust reads only `config/statsd.yml`; Rails also falls
  back to Consul `private/statsd.yml`. Harmless where the file ships.
- Brand file names use the shipped-assets digest from
  `crates/migrate/brand.json`. A Rails host without a compiled
  `public/dist/rev-manifest.json` computes another digest (the gate
  copies the built manifest into the harness dist).
