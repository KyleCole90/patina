# Rails vs Rust Canvas: comparison

Measured 2026-12-19 to 2026-12-21 on one host. Rust binary: glibc release
build of rust-port `be1c10cb9fa` plus the bench knobs in `d592684166f`
(`/scratch/cargo/bench-compare/gnu/release/canvas-server` and
`canvas-jobs`). Rails: image `canvas-lms-web` `3f0ac75f3e59`, same source
tree. The benched Rust is older than checkpoint 35 (`0964ffea9a7`); the
port has changed since, so read the parity negatives below as true of the
benched SHA. Charts: [bench/findings.html](bench/findings.html).

## Headline

On the same 12 cores (24 hardware threads, shared by the server, Postgres
and Redis), with the same data and request mix:

| | Rails | Rust | Rust / Rails |
|---|---:|---:|---:|
| Peak throughput (SLO sweep) | 141 req/s | 518 req/s | **3.7x** |
| Capacity at p99 < 500 ms (SLO sweep) | 62.5 req/s (8 users) | 425.4 req/s (16 users) | **6.8x** |
| Capacity at p99 < 1 s (SLO sweep) | 138.2 req/s (24 users) | 518.0 req/s (32 users) | **3.75x** |
| Server + Postgres threads per 1k req/s, p99 < 500 ms | 123.8 | 31.6 | **0.26x** |
| Server + Postgres threads per 1k req/s, p99 < 1 s | 166.1 | 33.0 | **0.20x** |
| Postgres threads per 1k req/s, p99 < 1 s | 13.3 | 15.6 | **1.17x (worse)** |
| Postgres statements per request (32 users) | 53.6 | 106.7 | **2.0x (worse)** |
| Jobs: worker CPU per job (660 jobs, 2 types) | 32.7 ms | 7.7 ms | **0.24x** |
| Jobs: Postgres CPU per job | 3.5 ms | 6.5 ms | **1.86x (worse)** |
| Jobs worker peak memory | 1.08 GB | 9 MB | ~0.008x |
| Server RSS at saturation | 28–29 GB (25 procs) | 0.41–0.52 GB (1 proc) | ~0.02x |
| Startup to first good request | 33.9–36.8 s | 0.15 s | ~0.004x |

For the cost model's example fleet (5,000 req/s at p99 < 1 s, jobs
included), the Rust **web + jobs tier** needs 8 instead of 69 `c7g.4xlarge`
or `m7i.4xlarge` (**0.12x**). Its **Postgres tier** needs 8 instead of 7
RDS `db.r7g.4xlarge`-equivalents (**1.14x**). Altogether Rust costs
**0.37x** (c7g) or **0.31x** (m7i) as much per month, **0.20x** counted in
vCPUs.

Verdict: Rust is much faster and much cheaper on the app and jobs tiers.
It pushes about 2x the statements onto Postgres, mostly uncached
configuration lookups, which makes the database the biggest line in the
Rust bill. Its writes slow down more under load. The main Rust protocol run
is INVALID because of one 500 in a warmup, caused by a real race bug (see
Negatives); all measured Rust runs had zero unexpected responses.

## Method

- Harness: `rust/bench` (README). k6 runs closed-loop users with no think
  time over 25 weighted endpoints (54% of the suite's traffic). Each target
  gets the same seeded request sequence. Each run restores the same
  `canvas_bench` dump (300 courses, 6,000 users, 174k submissions), then
  runs ANALYZE and restarts Postgres and Redis.
- Placement: server, Postgres 14 and Redis are pinned to cores 0–11 (24
  threads); k6 is pinned to cores 12–15. Postgres: shared_buffers 8 GB,
  synchronous_commit on.
- Rails: `RAILS_ENV=production`, YJIT, Puma 24 workers x 1 thread, no
  preload. The November 12/24/36-worker sweep put 24 on top: 141 / 175 req/s
  at 32 / 128 users, against 97 / 127 for 12 and 136 / 149 for 36.
- Rust: `cargo build --release`, glibc (`x86_64-unknown-linux-gnu`, built
  offline in the canvas-lms-web image), log level warn, no job worker beside
  it (`CANVAS_JOB_WORKER=0`).
  - **Pool 48** (`CANVAS_DB_POOL`). At 32 / 128 users, pool 24 gave 465–477 /
    425–451 req/s, pool 48 gave 509–513 / 505–507 (3 runs), and pool 96 gave
    456 / 449. 48 measured best. Rails holds at most 24 connections.
  - The static **musl** build (the repo's default) was rejected: at 32 users
    it does 32.5 req/s vs 485 for glibc (see Negatives).
- Main protocol order: Rails, Rust, Rails, each 4 levels x (60 s warmup + 3 x 5 min).
  Every 200 is checked (status, non-empty body, GraphQL `data` with no
  `errors`).
- Correctness probe: each endpoint is sent once as each role (75 requests).
  Rust matched Rails on all 75 statuses, and every body was within 0.5–2x.
- Host noise: host CPU was logged every second. A run counts as
  interfered if CPU outside the bench containers exceeds 1 core plus 5% of
  the bench's own use. Every run started only after 3 quiet checks 60 s
  apart. All 48 main-protocol runs are clean. Interfered SLO levels were
  set aside and rerun alone (`results/*-slo-rerun/`; each interfered run
  dir has an `INTERFERED-LEVELS` note). An earlier attempt and the first
  SLO sweep ran during other work and were discarded.
- `quiet-check.sh` gained `QUIET_ALLOW`: container names someone else owns
  that the bench must not stop (an idle spec slot here). Their CPU still
  counts in the busy check.
- SLO sweep: one 2-minute run per level, Rails at 4–48 users, Rust at
  8–256 users. Capacity is the highest-throughput level that meets the SLO.
- Postgres per request: a bench Postgres with `pg_stat_statements`
  (only for this step), reset, then 120 s of the same k6 mix at 32 users
  per target. Statements and exec time are divided by k6's request count.
- Jobs: an 8-minute, 32-user Rails run enqueued 660 jobs from real writes:
  394 `Submission#context_module_action` and 266
  `DiscussionTopic::MaterializedView#update_materialized_view`. That queue
  was saved as a template database. Each drain starts from a fresh copy,
  pinned to the same cores, one worker, run twice per side. Rails:
  `Delayed::Worker#run` in process, process CPU clock, `VmHWM`. Rust:
  `canvas-jobs drain` with `RUST_JOBS_ONLY`, container cgroup `cpu.stat`
  and `memory.peak`. All four drains finished all 660 with 0 failed.
  Postgres CPU is the Postgres container's cgroup delta.
- Harness changes for this comparison (`d592684166f`):
  - The GraphQL read is now the Grades page's `GetAssignments` document. The
    old bench-written query is something Rust doesn't answer (it only answers
    UI documents). This makes the November Rails numbers (233 req/s)
    **not comparable** with these: GetAssignments is much heavier.
  - After the restore, `run.sh` runs Canvas's own partitioners. The dump's
    weekly messages partitions had run out, and grading failed on both
    targets.

## Results

Medians of 3 x 5 min runs, range in brackets. "Threads" are hardware threads
busy (CPU-seconds per second).

| users | target | req/s | p50 ms | p95 ms | p99 ms | server thr | pg thr | RSS MB |
|---:|---|---|---:|---:|---:|---:|---:|---:|
| 1 | Rails 1 | 13.4 [12.7–13.4] | 14.1 | 217 | 259 | 0.85 | 0.09 | 20,720 |
| 1 | Rails 2 | 13.4 [12.6–13.7] | 14.3 | 214 | 277 | 0.85 | 0.09 | 20,714 |
| 1 | Rust | 56.5 [56.1–57.3] | 7.6 | 77 | 182 | 0.48 | 0.42 | 240 |
| 8 | Rails 1 | 67.4 [66.9–68.0] | 21.8 | 372 | 404 | 7.06 | 0.69 | 26,661 |
| 8 | Rails 2 | 68.7 [68.3–68.7] | 21.4 | 363 | 402 | 7.06 | 0.69 | 26,502 |
| 8 | Rust | 289.7 [287.5–293.6] | 13.3 | 125 | 289 | 3.72 | 3.49 | 308 |
| 32 | Rails 1 | 136.6 [136.2–136.6] | 113.9 | 641 | 987 | 20.87 | 1.80 | 27,992 |
| 32 | Rails 2 | 140.2 [139.6–140.9] | 107.4 | 624 | 966 | 20.82 | 1.83 | 27,978 |
| 32 | Rust | 509.9 [508.1–515.1] | 29.7 | 270 | 618 | 9.03 | 8.04 | 409 |
| 128 | Rails 1 | 138.7 [137.9–139.7] | 859.4 | 1,945 | 2,459 | 21.24 | 1.81 | 29,330 |
| 128 | Rails 2 | 141.6 [141.2–142.9] | 849.8 | 1,811 | 2,244 | 21.19 | 1.84 | 29,299 |
| 128 | Rust | 511.5 [510.5–515.3] | 108.0 | 1,057 | 2,462 | 10.33 | 8.29 | 516 |

**The two Rails runs agree within 2–3%.** Run 2 is consistently faster
(+1.9% / +2.6% / +2.1% at 8 / 32 / 128 users), and the ranges don't overlap
at 32 and 128 users, so this is a small real drift with no cause found.
It is about 100x smaller than the Rails/Rust gap.

**Limiters ("why not double").**
- Rails is CPU-bound in Ruby: 21 of 24 threads go to Puma at 32+ users.
- Rust flattens at about 510 req/s with only about 18.7 of 24 threads busy
  (10.3 server, 8.3 Postgres), so it is not CPU-bound. Pool size is not the
  limit (48 beat 96). Its Postgres threads per request rise with
  concurrency (12.0 to 16.2 per 1k req/s from 8 to 128 users), and its
  writes slow sharply under load. pg_stat_statements shows Rust sends 2x
  the statements per request, about 51 of them repeated config lookups
  (see Negatives). That is consistent with Postgres-side contention as the
  limiter, but no lock or wait profile was taken, so it is **not
  confirmed**. Rust's capacity figures are lower bounds.

**SLO sweep** (one 2-minute run per level, all levels clean; req/s and p99):

| users | 4 | 8 | 12 | 16 | 24 | 32 | 48 | 64 | 96 | 128 | 192 | 256 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Rails req/s | 38.5 | 62.5 | 82.7 | 108.3 | 138.2 | 137.2 | 140.9 | | | | | |
| Rails p99 ms | 413 | 446 | 571 | 520 | 619 | 992 | 1,119 | | | | | |
| Rust req/s | | 287.8 | | 425.4 | 486.7 | 518.0 | 505.3 | 516.9 | 514.7 | 515.4 | 504.9 | 499.9 |
| Rust p99 ms | | 292 | | 394 | 503 | 623 | 911 | 1,218 | 1,839 | 2,444 | 3,764 | 5,052 |

| SLO | target | point | req/s | server thr / 1k req/s | pg thr / 1k req/s |
|---|---|---:|---:|---:|---:|
| p99 < 500 ms | Rails | 8 users | 62.5 | 112.8 | 11.0 |
| p99 < 500 ms | Rust | 16 users | 425.4 | 16.6 | 14.9 |
| p99 < 1 s | Rails | 24 users | 138.2 | 152.7 | 13.3 |
| p99 < 1 s | Rust | 32 users | 518.0 | 17.4 | 15.6 |

Rails' p99 is not monotonic at 12/16 users (571 then 520 ms) because each
level is a single 2-minute run; the SLO point (8 users) is the last level
before the first miss either way.

**Postgres per request** (32 users, 120 s, 0 unexpected responses):

| | requests | statements / req | pg exec ms / req |
|---|---:|---:|---:|
| Rails | 16,252 | 53.6 | 1.54 |
| Rust | 60,293 | 106.7 | 2.88 |

**Jobs drain** (660 jobs, one serial worker, 2 runs each):

| | wall s | worker CPU s | CPU ms / job | peak memory | pg CPU s | pg ms / job |
|---|---:|---:|---:|---:|---:|---:|
| Rails `delayed_job` | 27.8 / 28.1 | 21.6 / 21.6 | 32.7 | 1.08 / 1.09 GB (VmHWM) | 2.33 / 2.31 | 3.5 |
| Rust `canvas-jobs` | 14.1 / 13.3 | 5.2 / 5.0 | 7.7 | 8.7 / 9.3 MB (cgroup peak) | 4.35 / 4.29 | 6.5 |

**Memory.**
- Rails: about 1.1–1.27 GB per Puma worker, 20.7 GB idle-ish (1 user) to
  29.3 GB at 128 users for 24 workers. The peak per process was 1,265 MB.
- Rust: one process, 240 MB at 1 user to 516 MB at 128 users.

**Startup and size.**

| | Rails | Rust |
|---|---|---|
| Container start to first good API response | 33.9 / 36.8 s (first worker; all 24 boot in parallel without preload) | 0.15 s |
| Image | canvas-lms-web 1.83 GB plus 442 MB of gems, plus app source (~80 MB). A production image (`Dockerfile.production`) wasn't built, because that needs the network. Estimate: ≥ 2.3 GB | Stripped binary 701 MB (579 MB of it machine code) plus glibc/libz. Estimate: ~0.72 GB on a slim base |
| Webpack assets (`public/dist`, 682 MB) | needed | needed (same files) |

**Per endpoint** (Rails run 1 vs Rust, p50).
- At 1 user, Rust is faster on 23 of 25 endpoints. For example,
  `graphql_get_assignments` takes 202 ms in Rails and 9.5 ms in Rust (0.05x).
- The JSON for that query was checked: Rails and Rust return **identical**
  parsed JSON (20 assignments, 20 submissions, 32,475 bytes each).
- See Negatives for the endpoints where Rust is slower.

## Cost model

Every value here is an assumption and is labelled as one.

- **Fleet:** the web tier must serve X = 5,000 req/s at p99 < 1 s.
- **Capacity:** the SLO sweep's p99 < 1 s point. App threads per 1k req/s:
  Rails 152.7, Rust 17.4. Postgres plus Redis threads per 1k req/s: Rails
  14.2, Rust 15.7.
- **Jobs:** the jobgen run made 660 jobs of the two measured types from
  about 66k Rails requests, so 5,000 req/s makes about 50 jobs/s. Each side
  pays its measured worker CPU per job, and its Postgres CPU per job is
  added to the DB tier. The jobs worker vCPU is added to the web instances.
  Only these two job types are counted.
- **vCPU:** 1 measured hardware thread = 1 vCPU. On m7i a vCPU is a
  hyperthread, like the bench host. On c7g (Graviton, arm64) a vCPU is a
  full core, and our numbers come from x86 (Zen 5). Treating them as equal
  is a simplification. Neither target has been measured on arm64.
- **Utilization:** every tier is provisioned at 70% target CPU.
- **Prices:** public on-demand list prices for us-east-1, Linux, as I know
  them (2024–25 list). They were **not fetched**, are not checked for
  December 2026, and are approximate:
  - `c7g.4xlarge` (16 vCPU, 32 GiB): $0.58/h
  - `m7i.4xlarge` (16 vCPU, 64 GiB): $0.8064/h
  - RDS PostgreSQL `db.r7g.4xlarge` (16 vCPU, 128 GiB, single-AZ): ~$1.91/h
  - 730 h per month.
- Memory does not bind for either target at 1 Puma worker per vCPU:
  - Rails needs 16 x 1.27 GB = 20 GB on a 32 GiB `c7g.4xlarge`.
  - At the bench's 2 workers per physical core on Graviton, Rails would need
    32 x 1.27 GB = 41 GB. That exceeds 32 GiB, so memory would force m-class
    instances or fewer workers. Rust needs about 0.5 GB per instance.

| tier | Rails | Rust | Rust / Rails |
|---|---:|---:|---:|
| Web vCPU needed | 1,091 | 124 | 0.11 |
| Jobs worker vCPU needed (~50 jobs/s) | 2.35 | 0.55 | 0.24 |
| Web + jobs instances, `c7g.4xlarge` | 69 ($29,215/mo) | 8 ($3,387/mo) | 0.12 |
| Web + jobs instances, `m7i.4xlarge` | 69 ($40,618/mo) | 8 ($4,709/mo) | 0.12 |
| Postgres + Redis vCPU needed (web + jobs) | 101.6 | 112.6 | 1.11 |
| RDS `db.r7g.4xlarge`-equivalents | 7 ($9,760/mo) | 8 ($11,154/mo) | 1.14 |
| **Total, c7g + RDS** | **$38,975/mo** | **$14,541/mo** | **0.37** |
| **Total, m7i + RDS** | **$50,378/mo** | **$15,864/mo** | **0.31** |
| Total vCPU (web + jobs + DB) | 1,195 | 238 | 0.20 |

The fleet ratio (Rust / Rails) is the headline: about **0.12 on the web
tier** and **0.2–0.4 overall**. Once the web tier shrinks, the database
dominates the Rust bill, so its higher Postgres load per request (1.17x
CPU, 2x statements) is the biggest lever left. Caching the config lookups
named in Negatives would likely remove most of it; that is not measured. A single Postgres can't really be split into
"8 instances". The DB row is CPU-equivalents; Canvas shards its databases.

## Negatives

- **Postgres does more work per request in Rust.**
  - 15.6 vs 13.3 threads per 1k req/s at p99 < 1 s (1.17x); the gap grows
    with concurrency (7.4 vs 6.7 at 1 user, 16.2 vs 13.0 at 128 users).
  - 106.7 vs 53.6 statements per request (2.0x), 2.88 vs 1.54 ms of
    Postgres execution time per request (1.9x).
  - Cause: about 51 of Rust's statements per request are configuration
    lookups that Rails serves from its caches: `settings` 11.2,
    `feature_flags` 9.6, the recursive account chain 9.4, accounts by id
    7.5, brand chain / course account / brand md5 3.4 each, account chain
    2.1, page-view settings 1.1. Rails' top statements are per-request data
    reads.
  - Jobs show the same pattern: 6.5 vs 3.5 ms of Postgres CPU per job
    (1.86x), though Rust's worker CPU per job is 0.24x.
  - In the cost model this makes the RDS tier one instance (14%) bigger.
- **Rust plateaus with idle CPU.** At about 510–518 req/s, roughly 5 of 24
  threads are idle, and the limiter is not confirmed (see Limiters). Past
  32 users extra users only add queueing: p99 reaches 5 s at 256 users
  while throughput stays flat.
- **Endpoints where Rust is slower:**

  | Endpoint | Load | Rails p50 | Rust p50 | Rust / Rails |
  |---|---|---:|---:|---:|
  | `gradebook_submissions` | 1 user | 147 ms | 183 ms | 1.24x |
  | `grade_submission` (write) | 1 user | 93 ms | 113 ms | 1.21x |
  | `grade_submission` | 32 users | 198 ms | 437 ms | 2.21x |
  | `create_discussion_entry` | 32 users | 134 ms | 222 ms | 1.66x |
  | `gradebook_submissions` | 32 users | 401 ms | 620 ms | 1.55x |
  | `course_sections` | 32 users | 31 ms | 39 ms | 1.28x |
  | `course_home` | 32 users | 208 ms | 219 ms | 1.05x |

  Their p99 is still lower than Rails', because Rails' tail at 32 users is
  driven by worker queueing.
- **A real race bug.** One `discussion_page` request returned 500 in the
  Rust run's 8-user warmup.
  - Cause: a Postgres unique-key violation on
    `index_topic_participant_on_topic_id_and_user_id`. Two concurrent
    requests inserted the same participant row.
  - Rails wraps this in `DiscussionTopic.unique_constraint_retry`
    (`app/models/discussion_topic.rb:824`), and Rust has no retry.
  - It happened once in about 470k requests, and it makes the Rust run's
    protocol verdict INVALID.
- **The static musl build is unusable under load.**
  - It's the repo's default build (`rust-test-server.sh`, gate profile).
  - At 32 users it does 30.8–32.6 req/s against 501 for glibc (0.06x), with
    the server burning 19.8–20.5 threads.
  - At 1 user it is 0.82x of glibc, and at 4 users 0.65x. Throughput falls
    as concurrency and CPU rise, which means lock contention inside the
    process. That is consistent with musl's single malloc lock, but not
    profiled (no perf; ptrace would need root).
  - It had zero errors and no k6 timeouts.
  - Shipping Rust means a glibc build or a different allocator. The
    workspace sets no `#[global_allocator]`.
- **Page parity gaps seen in a hand diff** (course home and modules page):
  - Rust links `dist/webpack-dev` bundles instead of `webpack-production`.
    It reads only `USE_OPTIMIZED_JS`, while Rails uses `RAILS_ENV`. So a
    production deploy would serve dev bundles unless that variable is set.
  - The timezone in `ENV` is `Etc/UTC`, where Rails has `America/Denver`.
  - `files_domain` is `localhost`, where Rails has `canvas.bench`.
  - Rust adds an extra course breadcrumb, an extra `badge_counts`, and the
    module markup differs.
  - Bodies are 22% smaller, but whitespace-collapsed they differ by only
    3%. Most of the size gap is Rails' ERB indentation, not missing work.
- **GraphQL is not a general engine (at the benched SHA).** Rust answers only documents that fit
  a registered UI document. The bench's own hand-written query got 500
  ("outside the ported fields"). Any client sending an unregistered query
  (integrations, mobile apps, new UI code) gets 500 until someone ports
  it. 17 UI documents still return 500 where Rails returns 200
  (`rust/docs/groups/w30-graphql-coverage.md`): SearchStudents,
  GetTeacherAssignment(Deprecated), SetWorkflow and SaveAssignment
  (`updateAssignment`), CreateSubmission, five Gradebook reads,
  GetDashboardCards and GetDashboardActivityStreamSummary,
  GetUserCoursesWithGradesConnection, and CreateSpeedGraderSubmissionComment.
- **Still not ported or unverified at the benched SHA** (`rust/docs/cp29.md`).
  Checkpoint 35 (`0964ffea9a7`) reports these closed and 11,087 of 11,090
  GraphQL fields matching Rails; that newer build was not benchmarked:
  - Jobs:
    - BackgroundJob ErrorReport parity is missing.
    - Kinesis failures fail the Rust job, where Rails delivers
      asynchronously.
    - Kaltura and remote/cross-region paths are unverified.
  - Remote page_views returns one row where Rails returns none.
  - 15 shared red examples remain.
- **Build and binary.**
  - A cold release build took 48–60 min under load, while the 4-slot build
    queue had 40-minute waits.
  - The stripped binary is 701 MB, 579 MB of it machine code.
  - Each `canvas-web` build peaks at 9–12 GB of rustc memory (see
    `cargo-slot.sh`).
  - CI for this stack is much heavier than Ruby's, which has no compile step.
- **Not measured, but bearing on cost:**
  - CI and build minutes.
  - The operational maturity of a new stack: profiling, debugging and
    on-call runbooks.
  - Team skills and hiring.
  - Re-porting every upstream Canvas change, which Instructure ships to
    Rails continuously.
  - The ongoing parity-maintenance burden: the oracle suite, shard gates and
    two code bases during migration.
  - These could outweigh the compute saving for anyone who isn't running a
    large fleet.

## Caveats

- **Benched SHA.** All runs use the same binaries and image, from
  `be1c10cb9fa` + `d592684166f`, not the cp35 build. Later parity fixes may
  change per-endpoint costs in either direction.
- **SLO sweep is one run per level.** Two minutes, no replicates, so
  capacity sits between levels (Rust's p99 < 500 ms point is between 16
  and 24 users, Rails' between 8 and 12).
- **Jobs cover two job types.** They are the two types the bench writes
  enqueue in volume. Rails' 1.08 GB is a fully booted worker, which is what
  a real `delayed_job` process holds; Rust's 9 MB is the drain container's
  cgroup peak. The drains have no interference windows; each ran after the
  quiet check, and the replicates agree within 6%.
- **Run counts.**
  - One Rust protocol run (3 measured runs per level) between two Rails
    runs. Rust's run-to-run range is within 2.1% at every level.
  - The benchmark checklist asks for 5 alternating runs per side. This
    comparison has 2 Rails runs and 1 Rust run, so treat the effect sizes as
    firm (3.7x, with ranges far apart) but the decimals as soft.
- **One shared box.** The server shares 24 threads with Postgres, so
  neither tier had the host to itself. Saturated Rails squeezes Postgres
  less than Rust does.
- **The cost model is the crudest part.**
  - It treats x86 hardware threads as AWS vCPUs.
  - It uses one-run SLO points, list prices from memory, and a 70%
    utilization target.
  - The jobs tier counts only the two measured job types. Caches and CDN
    are not modelled.
- **Coverage.** The mix covers 54% of the suite's traffic (25 endpoints),
  with GraphQL represented by one read and one write. Endpoints outside the
  mix weren't measured.
- **Dates.** Planner, calendar and dashboard results depend on the current
  date (the seed uses fixed dates). Both targets ran within 3 hours of each
  other.
