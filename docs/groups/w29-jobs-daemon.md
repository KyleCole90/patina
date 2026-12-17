# Wave 29: jobs-daemon (slot 9)

Goal: retire `script/delayed_job` and the inst-jobs pool, so Rails does
no job-daemon work. This closes the cp28 row "Inst-jobs operational
worker parity" (rust/docs/cp28.md, part 5 table).

## Landed

| SHA | What |
|-----|------|
| `89e5a53e064` | Inventory: `w29-jobs-daemon-inventory.md` |
| `2eb4d2d180b` | `canvas-jobs` daemon parity (jobs + server crates, one commit per lesson 11) |

## What `canvas-jobs` now does

- `script/delayed_job` CLI: `start`, `stop`, `restart`, `status`, `run`,
  `-c`, `-p`, `--no-tail`, `--with-prejudice`, `--with-extreme-prejudice`,
  and the same running, draining, and stopped exit codes.
- A multi-process pool: pid file and flock, respawn, recycling on
  `worker_max_job_count` and `worker_memory_high_water`, `RLIMIT_DATA`,
  `SIGQUIT`/`SIGTERM`/`SIGINT` with `slow_exit_timeout` escalation.
- Consul health checks with the Switchman `/{shard_id}` service name,
  abandoned-job rescheduling, and orphan and prefetch unlocks.
- The `parent_process` work queue over a Unix socket, prefetch,
  `forced_latency`, and `select_random_from_batch`.
- An ERB evaluator in pure Rust for `delayed_jobs.yml`, `database.yml`
  (with YAML merge keys), and `periodic_jobs.yml`.
- Fugit cron parity: seconds fields, aliases, IANA and fixed-offset
  zones, DST, `L`, `#`, `%`, `&`, and ranges that wrap.
- Operator subcommands: `audit`, `drain`, `unlock-orphans`,
  `cleanup-abandoned`, `list`, `counts`, `hold`, `unhold`, `destroy`,
  `requeue`.

Rebase onto rust-port kept `6a2e30b63e6` (cross-shard claim filter, now
`push_shard_filter`, applied to every registered and all-canvas claim)
and `d62312fb25b` (`claim_all_on`, test hooks, `effective_job_id`). The
`CANVAS_TEST_NOW` test clock is now one `clock()` shared by the ops,
pool, child, and work-queue processes.

## Gates

| Gate | Result |
|------|--------|
| `cargo test --profile gate -p canvas-jobs --lib` on `canvas_test_9` | 61 passed, 0 failed, 2 ignored |
| `cargo check` of `canvas-jobs` (jobs and server crates) | 0 errors, 0 warnings |
| `rust/scripts/write-safety/check.py` | 0 fallbacks after a write |
| `parity_gate.py` S1-S4 (Rails `script/delayed_job` vs Rust, same DB template, ERB configs, loopback Consul) | identical results |
| `parity_gate.py` S5 (Rust-only ops) | pass |
| Gate 4 mutation: recycle check in `child.rs` made unreachable | S2 fails (`max_job_count_recycled` false, Rails true) |

The gate ran in container `w29-jobs-9` on the `--internal` network
`w29-int-9`. An outbound connection test returned `ENETUNREACH`, so
no external sends were possible.

The S5 gate fix (gate only, not code): S5 used the `delayed_jobs.yml`
left by S3, which names only queue `q3`. Its `drain` therefore worked
nothing on `canvas_queue`, which is correct. S5 now writes its own
config.

## Before and after

- Before (cp28): one large-port row in the operator tooling part. The
  Rust daemon was a single async process without pools, recycling,
  memory limits, Consul, stop flags, ERB configs, or full cron.
- After: that row is closed. Operators can run `canvas-jobs` where
  they ran `script/delayed_job`.

## Left

- Nothing in scope. The gate harness and scenarios are in
  `/scratch/wave29/jobs-daemon/` (not committed: they need Docker
  and the Rails image).
