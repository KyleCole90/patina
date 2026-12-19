# Rails vs Rust Canvas: first comparison (interim)

Measured 2026-12-19 on rust-port `be1c10cb9fa` plus the bench commit
`d592684166f`. This is the **interim** report. The SLO capacity sweep,
Postgres load per request (pg_stat_statements) and the jobs drain still need
a quiet host and are **PENDING**. The SLO figures below are coarse: they come
from the main protocol's 1, 8, 32 and 128-user points. Charts:
[bench/findings.html](bench/findings.html).

## Headline

On the same 12 cores (24 hardware threads, shared by the server, Postgres
and Redis), with the same data and request mix:

| | Rails | Rust | Rust / Rails |
|---|---:|---:|---:|
| Peak throughput (32 and 128 users) | 137–142 req/s | 508–515 req/s | **3.7x** |
| Throughput at p99 < 1 s (32 users) | 138 req/s | 510 req/s | 3.7x |
| App-server threads per 1,000 req/s at p99 < 1 s | 150.6 | 17.7 | **0.12x** |
| Postgres threads per 1,000 req/s at p99 < 1 s | 13.1 | 15.8 | **1.20x (worse)** |
| Server + Postgres threads per 1,000 req/s at p99 < 1 s | 163.8 | 33.5 | **0.20x** |
| Server RSS at saturation | 28–29 GB (25 procs) | 0.41–0.52 GB (1 proc) | ~0.02x |
| Startup to first good request | 33.9–36.8 s | 0.15 s | ~0.004x |

For the cost model's example fleet, serving 5,000 req/s at p99 < 1 s, the
Rust **web tier** needs about **0.12x** the instances of Rails: 8 instead of
68 `c7g.4xlarge` or `m7i.4xlarge`. Its **Postgres tier** needs about
**1.14x** more. Web and database together cost **0.32–0.38x** as much, or
**0.20x** counted in vCPUs. Jobs workers are not in the model yet (pending).

Verdict: Rust is faster and much cheaper on the app tier. It pushes slightly
more load onto Postgres per request, and its writes are slower under load.
The Rust run's protocol verdict is INVALID, because of one 500 in a warmup
caused by a real race bug (see Negatives). All 12 measured Rust runs had
zero unexpected responses.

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
- Order: Rails, Rust, Rails, each 4 levels x (60 s warmup + 3 x 5 min).
  Every 200 is checked (status, non-empty body, GraphQL `data` with no
  `errors`).
- Correctness probe: each endpoint is sent once as each role (75 requests).
  Rust matched Rails on all 75 statuses, and every body was within 0.5–2x.
- Host noise: host CPU was logged every second. For every measured run, CPU
  not used by the bench containers stayed under 1 core (0.1–0.95). All 48
  measured runs are clean. An earlier attempt and the first SLO sweep ran
  during other work, were flagged and discarded.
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
  limit (48 beat 96). Its Postgres threads per request rise with concurrency
  (12.0 to 16.2 per 1k req/s from 8 to 128 users), and its writes slow
  sharply under load. That suggests contention in Postgres (locks or
  connections), but it is **not confirmed**: pg_stat_statements and a
  profile are pending. Rust's capacity figures are therefore lower bounds.

**Coarse SLO capacity** (highest protocol point that meets the SLO; both
Rails runs must pass):

| SLO | target | point | req/s | server thr / 1k req/s | pg thr / 1k req/s |
|---|---|---:|---:|---:|---:|
| p99 < 500 ms | Rails | 8 users | 68 | 103.8 | 10.1 |
| p99 < 500 ms | Rust | 8 users | 290 | 12.8 | 12.0 |
| p99 < 1 s | Rails | 32 users | 138 | 150.6 | 13.1 |
| p99 < 1 s | Rust | 32 users | 510 | 17.7 | 15.8 |

The true capacity lies between protocol points. Both targets meet p99 <
500 ms at 8 users and miss it at 32. The SLO sweep (4 to 256 users) will
pin it down. It is PENDING.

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
- **Capacity:** the coarse p99 < 1 s point above. App threads per 1k req/s:
  Rails 150.6, Rust 17.7. Postgres plus Redis threads per 1k req/s: Rails
  13.98, Rust 15.89.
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
| Web vCPU needed | 1,076 | 126 | 0.12 |
| Web instances, `c7g.4xlarge` | 68 ($28,791/mo) | 8 ($3,387/mo) | 0.12 |
| Web instances, `m7i.4xlarge` | 68 ($40,030/mo) | 8 ($4,709/mo) | 0.12 |
| Postgres vCPU needed | 100 | 113 | 1.14 |
| RDS `db.r7g.4xlarge`-equivalents | 7 ($9,760/mo) | 8 ($11,154/mo) | 1.14 |
| Jobs workers | PENDING | PENDING | |
| **Total, c7g + RDS** | **$38,551/mo** | **$14,541/mo** | **0.38** |
| **Total, m7i + RDS** | **$49,790/mo** | **$15,863/mo** | **0.32** |
| Total vCPU (web + DB) | 1,176 | 240 | 0.20 |

The fleet ratio (Rust / Rails) is the headline: about **0.12 on the web
tier** and **0.2–0.4 overall**. Once the web tier shrinks, the database
dominates the Rust bill, so its 1.2x higher Postgres load per request is
the biggest lever left. A single Postgres can't really be split into
"8 instances". The DB row is CPU-equivalents; Canvas shards its databases.

## Negatives

- **Postgres does more work per request in Rust.**
  - 15.8 vs 13.1 threads per 1k req/s at p99 < 1 s (1.20x).
  - The gap grows with concurrency: 7.4 vs 6.7 at 1 user, 16.2 vs 13.0 at
    128 users.
  - The query-count comparison (pg_stat_statements) is PENDING. Until it
    runs, we can't say whether Rust issues more queries or heavier ones.
  - In the cost model this makes the RDS tier about 14% bigger.
- **Rust plateaus with idle CPU.** At about 510 req/s, roughly 5 of 24
  threads are idle, and the limiter is unidentified (see Limiters).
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
- **GraphQL is not a general engine.** Rust answers only documents that fit
  a registered UI document. The bench's own hand-written query got 500
  ("outside the ported fields"). Any client sending an unregistered query
  (integrations, mobile apps, new UI code) gets 500 until someone ports
  it. 17 UI documents still return 500 where Rails returns 200
  (`rust/docs/groups/w30-graphql-coverage.md`): SearchStudents,
  GetTeacherAssignment(Deprecated), SetWorkflow and SaveAssignment
  (`updateAssignment`), CreateSubmission, five Gradebook reads,
  GetDashboardCards and GetDashboardActivityStreamSummary,
  GetUserCoursesWithGradesConnection, and CreateSpeedGraderSubmissionComment.
- **Still not ported or unverified** (`rust/docs/cp29.md`, remaining work;
  cp30 has not landed):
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

- **Interim.** These steps are PENDING a quiet host:
  - the SLO capacity sweep (4–48 users for Rails, 8–256 for Rust, 2 min per
    level)
  - pg_stat_statements calls per request
  - the jobs drain (2–3 job types, delayed_job vs `RUST_JOBS_ONLY`,
    CPU-seconds per job and RSS)

  The first SLO sweep ran while wave 32 started (other processes used
  14–22 cores) and was discarded.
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
  - It uses coarse SLO points, list prices from memory, and a 70%
    utilization target.
  - It covers no jobs tier, caches or CDN.
- **Coverage.** The mix covers 54% of the suite's traffic (25 endpoints),
  with GraphQL represented by one read and one write. Endpoints outside the
  mix weren't measured.
- **Dates.** Planner, calendar and dashboard results depend on the current
  date (the seed uses fixed dates). Both targets ran within 3 hours of each
  other.
