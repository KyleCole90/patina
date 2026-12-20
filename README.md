# Patina

> [!WARNING]
> **Do not use this.** Patina is a personal experiment. It is not
> supported, endorsed or maintained by Instructure, and it is not ready for
> any real Canvas install.

Patina is a port of the Canvas LMS Rails backend to Rust. The goal is a
backend where Rails does no work at all: no requests, no background jobs,
no operator tooling. Rust takes over, and Rails stays only as the reference
it is tested against.

The port matches Canvas's behaviour, not just its API shape. It runs against
the same Postgres schema and data and produces the same responses, the same
database rows, the same emails and the same job side effects. Each area is
gated by running Rails and Rust on the same snapshot and diffing the results.

## Status

The port is complete against its five-part goal. Rails does no work for
any request, background job or operator task that Canvas uses. Every
check that compares Rust with Rails now differs only in test-environment
data or in orders that Rails itself does not keep stable.

Final numbers, from checkpoint 35 (`rust/docs/cp35.md`, measured at
`a1f19a22906`):

- **Requests.** 91,739 requests in the 13,375-example suite and 2,737
  outside it were served by Rust. None were proxied to Rails. All 2,852
  Rails routes are registered in Rust.
- **Suite.** 13,361 of 13,375 examples pass in normal mode. The same
  13,361 pass when only the Rust job worker runs jobs. The other 14 fail
  under Rails too, in this offline test setup.
- **No fallback.** There are 0 `Fallback(` exits, 0 direct proxy calls
  and 0 panics.
- **GraphQL.** 11,087 of 11,090 schema fields match Rails, and so do
  2,218 of 2,218 anonymous fields. Rust never answers 5xx where Rails
  answers. The 3 left are a timestamp Rails takes from the database
  clock. Every query the UI sends matches.
- **REST and HTML.** In the 1,445-case REST replay, Rust differs from
  Rails only in unordered lists and test-clock artifacts. All 87 HTML
  page cases match.
- **Jobs and shards.** The jobs gates pass 13/13 and 35/36. The one left
  is an export zip whose size depends on its temporary path. The
  two-server cross-shard harnesses show only Rails-unstable orders or
  generated values.
- **Operator tooling.** Migrations (`canvas-migrate`), rake tasks (the
  `canvas` CLI) and the console (`canvas-console`) run with no Ruby on
  PATH.

What "complete" does not cover:

- **The frontend.** Rust serves the JavaScript bundles that Canvas's
  existing Node build produces. The JS build itself is out of scope.
- **Spec wrappers.** The dev and test spec runners still call Ruby,
  because the specs are Ruby.
- **Outside services** (S3 and InstFS, Turnitin, LTI tools, Kaltura,
  SAML, IMAP, Kinesis, SQS and others) are ported. They are tested only
  against local loopback fakes, never the real services.
- **It has never served real users.** All evidence comes from test
  snapshots and benchmark data.

## Why

The TypeScript team's native port of their compiler inspired this project.
They took a large, mature codebase in a dynamic runtime, rewrote it
faithfully in a compiled language, and got large speed and memory wins
without changing what it does. We wanted to know whether the same move
works for a large Rails application, and what it costs and gains:

- **Compute and cost.** Can the same traffic run on far fewer cores and far
  less memory?
- **Operational gains.** Faster startup, one small process instead of many
  large ones, and simpler deploys.
- **Whether AI agents can do it.** Canvas is a large, mature Rails codebase
  with plugins and gems. The open question was whether coordinated coding agents
  could port it at this fidelity, with every claim checked against Rails
  itself.

## Results so far

This is the first Rails vs Rust comparison, measured 2026-12-19. Both ran on
the same 12 cores (24 hardware threads, shared by the server, Postgres and
Redis) with the same data and the same 25-endpoint request mix. Rails ran in
production mode with YJIT and 24 Puma workers. Rust ran as a release build.

| | Rails | Rust | Rust / Rails |
|---|---:|---:|---:|
| Peak throughput | 137–142 req/s | 508–515 req/s | **3.7x** |
| App-server threads per 1,000 req/s at p99 < 1 s | 150.6 | 17.7 | **0.12x** |
| Postgres threads per 1,000 req/s at p99 < 1 s | 13.1 | 15.8 | **1.20x (worse)** |
| Server + Postgres threads per 1,000 req/s | 163.8 | 33.5 | **0.20x** |
| Server memory at saturation | 28–29 GB | 0.4–0.5 GB | ~0.02x |
| Startup to first good request | 34–37 s | 0.15 s | – |

Rails was measured twice, before and after Rust, and the two runs agree
within 2–3%.

There are real negatives too:
- Postgres works about 1.2x harder per request.
- Some writes are slower under load. Grading is 2.2x slower at 32 users.
- Rust levels off at about 510 req/s with some cores idle, for a reason not
  yet found.
- A cold release build takes about an hour.

[FINDINGS.md](FINDINGS.md) has the full method, the negatives and the
validity notes. [bench/findings.html](bench/findings.html) has the charts.
The SLO sweep, Postgres load per request and the jobs comparison are still
pending.

## How it was built

Coding agents did the work, orchestrated from T3 Code on one 16-core workstation. A coordinating agent planned each step, and the
port advanced in waves:

1. **Checkpoint.** An agent measures what is still left in Rails and writes
   a table of remaining work.
2. **Wave.** That table is split into areas, and up to 14–18 workers each
   take one area. Each worker gets its own git worktree, its own build
   target and its own Docker stack (Rails, Rust, Postgres, Redis).
3. **Gate.** Every change is proven against Rails on the same snapshot:
   responses, database rows, emails, jobs and cross-shard behaviour. Each
   gate must also catch a deliberate break (a mutation control) before it
   counts.
4. **Land.** Commits go through a shared queue that builds and checks the
   stacked result before it lands.

Thirty-two waves and thirty-one checkpoints in, the port is:

| | |
|---|---:|
| Rust source | ~1.02 million lines in 1,543 files |
| Crates | 30 |
| Commits on the port | 3,682 (from 2026-11-22) |
| Area reports | 251 (in `docs/groups/`) |

## Models and tokens

Token counts cover 2026-11-22 to 2026-12-19.

**Claude**, from the Claude Code sessions in this checkout. These counts
are specific to the port.

| Model | Sessions | API calls | Input | Cache read | Cache write | Output |
|---|---:|---:|---:|---:|---:|---:|
| Claude Opus 5.5 | 393 | 140,476 | 0.29 M | 34,099 M | 305 M | 69.9 M |
| Claude Fable 5.2 | 1 | 13 | <0.01 M | 0.77 M | 0.09 M | 0.01 M |

Opus 5.5 did nearly all of it: coordinating, porting, checkpoints and
reviews. It ran at low or medium effort, and reviewers at high.

**Other models.** Some waves ran on Google Gemini 4 Neon (high) through T3
Code's Antigravity provider, and some (including a checkpoint) on OpenAI
GPT 6.3 Astra (medium) through Codex. These counts come from T3 Code's
per-turn usage records for this project's threads only.

| Model | Threads | Turns | Uncached input | Cached input | Output |
|---|---:|---:|---:|---:|---:|
| Gemini 4 Neon | 182 | 278 | 420 M | 25,009 M | 64.8 M |
| GPT 6.3 Astra | 65 | 68 | 51.0 M | 6,731 M | 11.3 M |

Almost all input tokens are cache reads. Agents reread the same large
context on every turn, so prompt caching is what made a project this size
affordable.

## Layout

- `crates/`
  - `server`: the axum server.
  - `web-*`: request handlers by area.
  - `jobs`: background jobs.
  - `migrate`: migrations.
  - `cli`: operator tooling (rake tasks).
  - `db`, `core`, `policy`, `serializers` and friends: the shared domain.
- `bench/`: the Rails vs Rust benchmark harness.
- `harness/`, `oracle/` and `scripts/`: the Rails-vs-Rust gates and replays.
- `docs/`: checkpoint reports (`cpNN.md`) and per-area wave reports
  (`groups/`).
