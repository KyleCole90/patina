# Rails vs Rust benchmark

One protocol, scripted end to end, run once against production Rails before the port and again against the Rust server after it. Everything here reruns against any base URL.

```
rust/bench/seed/build.sh               # once: build canvas_bench, dump it (about 80 minutes)
rust/bench/rails.sh                    # start the Rails target as container bench-server
rust/bench/quiet-check.sh              # is the host quiet enough?
rust/bench/run.sh rails http://bench-server:3000
```

`run.sh` writes `results/<target>/<UTC timestamp>/` and refuses to start unless `quiet-check.sh` passes. A full run takes about 70 minutes (below). A Rust run uses the same command with its own server in container `bench-server` on network `canvas-bench`, pinned to `BENCH_SERVER_CPUS`, plus `PROBE_REFERENCE=results/rails/<ts>/probe.tsv`.

## Endpoint mix

`mix/templates.rb` turns the request log of the green external run (`rust/oracle/traffic/`, 89k requests) into route templates, with numeric, uuid and hex path segments replaced by `:id` and query strings dropped, and counts them in `mix/templates.tsv`. It keeps only requests from spec files with at least one check-suite example. The log records the spec file, not the example, so this filter works per file. Nearly every file has a check-suite example, so it keeps 88,568 of the 89k requests.

`endpoints.json` holds the 25 chosen templates. They cover 54% of that traffic. Each weight is the template's count in `templates.tsv`, so the mix runs in the same proportions as the suite's own traffic:

| endpoint | role | share | why it is in |
|---|---|---:|---|
| `GET /api/v1/release_notes/unread_count` | student | 19.3% | most frequent request; every page polls it |
| `POST /api/graphql` (course work query) | student | 18.6% | GraphQL is the second most frequent template |
| `GET /api/v1/conversations/unread_count` | student | 15.9% | every page polls it |
| `GET /api/v1/users/self/content_shares/unread_count` | teacher | 12.3% | every teacher page polls it |
| `GET /api/v1/planner/items` | student | 5.7% | student dashboard, heavy |
| `GET /api/v1/calendar_events` | student | 5.4% | calendar, heavy |
| `GET /api/v1/courses/:id/sections` | teacher | 3.0% | frequent API GET |
| `GET /api/v1/courses/:id/assignment_groups` | student | 2.6% | assignments and grades data, heavy |
| `GET /api/v1/courses/:id/users` | teacher | 2.4% | users API |
| `GET /courses/:id/gradebook` | teacher | 2.1% | gradebook page |
| `GET /courses/:id/modules` | student | 2.0% | modules page, the heaviest page here |
| `GET /api/v1/courses/:id/students/submissions` | teacher | 1.9% | gradebook data |
| `GET /` | student | 1.5% | dashboard |
| `GET /api/v1/dashboard/dashboard_cards` | student | 1.2% | dashboard data |
| `GET /courses/:id` | student | 1.1% | course home |
| `GET /courses/:id/assignments/:id` | student | 0.8% | assignment page |
| `GET /courses/:id/discussion_topics/:id` | student | 0.7% | discussion page |
| `GET /api/v1/courses/:id/modules` | student | 0.7% | modules API |
| `GET /api/v1/courses/:id/pages` | teacher | 0.6% | pages |
| `POST /api/graphql` (createDiscussionEntry) | student | 0.6% | write: post a discussion reply |
| `GET /courses/:id/assignments` | student | 0.5% | assignments index |
| `PUT /api/v1/courses/:id/assignments/:id/submissions/:id` | teacher | 0.4% | write: grade a submission |
| `GET /api/v1/courses/:id/enrollments` | admin | 0.3% | enrollments API |
| `GET /api/v1/accounts/:id/users` | admin | 0.2% | account users API (6,000 users) |
| `GET /api/v1/courses/:id/discussion_topics` | student | 0.2% | discussions API |

Choices the log does not settle:

- **GraphQL.** The log has no request bodies, so the 9,150 GraphQL requests cannot be split by operation. 300 go to the `createDiscussionEntry` mutation, the size of the other common writes (190 to 350), and 8,850 to one read: a course's assignment groups, assignments and the student's submissions. That read is the kind of query the student pages send.
- **Writes** are ones that can repeat without limit: grading sets a new grade each time, and posting a reply adds one row. Both pass the checks on every request. Module collapse and gradebook settings were left out because they need CSRF handling and do little work.
- **Left out:** templates that need setup state the seed does not build (LTI launches, accessibility scans, file folders, outcomes, classic quizzes), and per-request ids that repeat (progress, file ids).
- **Roles** come from who sends the request in the specs: students for student pages and polls, teachers for gradebook and roster, admins for account and enrollment listings.
- **Auth.** Paths under `/api/` send the seeded bearer token, the way the mobile apps and integrations call. Pages send the session cookie from a real login.

## Seed dataset

`seed/build.sh` creates `canvas_bench` on the bench Postgres, runs `db:initial_setup`, runs `seed/seed.rb` with `rails runner`, then writes `$BENCH_STATE/canvas_bench.dump` (`pg_dump -Fc`), `fixtures.json` (the users, tokens and ids k6 draws from), and `SHA256SUMS`. `$BENCH_STATE` is `/scratch/canvas-bench`. `run.sh` checks the sums before each run and restores from the dump, so both targets start from the same bytes. The seed uses one fixed random seed, so a rebuild gives the same rows and ids. Timestamps differ, so a rebuild is a new dataset: rebuild only with `--force`, and never between the two runs being compared.

Size: 1 root account, 4 sub-accounts, 1 term, 300 courses (2 sections each), 6,000 users (5,840 students, 150 teachers with 2 courses each, 10 admins), 30 enrollments per course (1 teacher, 29 students; every student is in 1 or 2 courses), 20 assignments per course in 4 groups, 174,000 submissions (past work 85% submitted and 90% of that graded and posted), 5 discussions per course with 8 entries each, 2 announcements, 10 pages and 5 modules per course. Due dates fall in a fixed school year (2026-08-24 to 2027-06-11), so a run weeks after the seed still lands mid-year. The seed sends no notifications.

Sessions: `fixtures.json` lists 64 students, 32 teachers and 4 root admins, each with a seeded token and the shared password. Encrypted cookie sessions cannot live in a dump, so each run logs these users in through the target's own `/login/canvas` (`k6/login.js`) before the probe, outside any measured window.

## Production Rails

`rails.sh` runs the `canvas-lms-web` image with `RAILS_ENV=production`, `RUBY_YJIT_ENABLE=1`, Puma from `config/puma.rb`, `redis_cache_store` on the bench Redis, the production webpack build already in the `public_dist` volume, and `log_level: warn`. The app's `config/` is the repo's tracked `config/` plus `rust/bench/config/*.yml`. Your own untracked `config/*.yml` never leak in, and the repo tree is not written. The bench uses its own tmp and log volumes.

The services JWT secrets (`canvas_security`), which pages with the rich content editor sign tokens with, are in `config/credentials/production.yml.enc`. Its bench-only key is in `rails.sh`. Without them, those pages log `InvalidJwtKey` and skip the signing.

Puma: 24 workers × 1 thread, no preload.

- One thread per worker, because upstream `config/puma.rb` runs Canvas that way (`threads 0, 1`). Running Canvas threaded would be a configuration upstream does not ship.
- With one thread, a worker sits idle while it waits on Postgres and Redis. Canvas requests spend a large share of their time there. One worker per core would leave cores idle, so the config runs two per core: 24 workers on the 12 server cores (24 hardware threads). Postgres and Redis share those cores, and the CPU columns in `summary.md` show the split.
- No preload, as upstream's production setting (phased restarts). Each worker boots the app itself, at about 1 GB RSS each.
- `PUMA_WORKERS` overrides the count. This size is argued, not measured. A 12/24/36 sweep at 32 and 128 users on a quiet host would confirm it before the baseline.

Postgres (`config/postgres.conf`): PG 14 (the `docker-compose/postgres` image, tagged `canvas-bench/postgres:14`), `shared_buffers=8GB`, `effective_cache_size=32GB`, `work_mem=16MB`, SSD costs, `synchronous_commit=on` and fsync on. `run.sh` also runs `ALTER DATABASE canvas_bench SET synchronous_commit = on` and records every non-default setting in `postgres-settings.tsv`. The dev compose Postgres runs with `synchronous_commit=off`; the bench uses its own container so neither affects the other. Redis (`config/redis.conf`): 4 GB, LRU, no persistence, as a cache node runs.

## Protocol (`run.sh`)

1. `quiet-check.sh` must pass: no `Runner.Worker` process, no containers besides `bench-*` and the dev stack, 1-minute load under 2, host CPU under 5% busy over 5 s. The output goes to `quiet-check.txt`.
2. Machine state goes to `machine.txt`: git head, load average, CPU and governor, memory, kernel, containers, runner jobs, image pins, dump sums.
3. Stop the server, restore the dump, `ANALYZE`, restart Postgres and Redis. Each run starts with cold caches, empty Redis, the same data and the same settings.
4. Check placement: server, Postgres and Redis on CPUs `0-11,16-27` (cores 0-11), and k6 on `12-15,28-31` (cores 12-15). The run refuses to start otherwise.
5. Start the server and time it from container start to the first good authenticated API response (`startup.json`).
6. Log in the session users, then run the probe: every endpoint once per role (`probe.tsv`, `probe-check.txt`).
7. For each level of 1, 8, 32 and 128 users: a 60 s warmup, then three 5-minute measured runs. Users are closed-loop k6 VUs with no think time, each drawing the weighted mix from its own seeded PRNG. Every target gets the same request sequence per VU, and timing alone changes what interleaves.
8. `report.rb` writes `summary.md`.

Expected duration: 4 levels × (60 s + 3 × 300 s) = 64 minutes of load, plus restore (about 1 minute), Rails boot, login and probe. About 70 minutes in all.

**Validity.** Every response is checked in k6 (`lib.js` `badResponse`): status 200, a non-empty body, and for GraphQL `data` with no `errors`. Any other response counts in `unexpected`. A run with any unexpected response, or with no requests, is marked INVALID in `summary.md`, and the protocol keeps going. The verdict at the top is INVALID if any run or the probe is.

**Correctness probe.** Before measuring, each endpoint is sent once as each role with fixed ids (75 requests), and the status and body size are saved. The endpoint's own role must get a good response, and no 200 may have an empty body. With `PROBE_REFERENCE`, every status must match the reference and every 200 body must be within 0.5x to 2x of the reference size. A Rust run must therefore do the same work: matching statuses, similar body sizes, and no "200 with an empty body" shortcut.

**Resources.** `sample.sh` records each container's cgroup CPU and memory, and the RSS of every process in the server container, every second (`<run>.cgroup.tsv`, `<run>.procs.tsv`). Exact CPU deltas per run for server, Postgres and Redis go to `cpu-window.tsv`. `summary.md` shows cores used per container, k6's cores (a k6 near its 8 threads means the load generator set the pace), the server process count, per-process peak RSS, and total RSS.

**Outputs** per run dir: `<level>-<run>.json` (raw k6 summaries), `<level>-<run>.k6.log`, the resource files, `startup.json`, `probe.tsv`, `probe-check.txt`, `machine.txt`, `quiet-check.txt`, `postgres-settings.tsv`, `placement.tsv`, `server-container.txt`, `run.log`, `summary.md`.

**Smoke and control.** `BENCH_SMOKE=1` runs one level of 8 users with a 5 s warmup and one 20 s run. It records the quiet check without enforcing it, and labels everything SMOKE TEST: NOT A MEASUREMENT. `BREAK_ENDPOINT=<name>` gives that endpoint a course id that does not exist, so it 404s. Use an endpoint with a course id, such as `course_sections`. The run must come out INVALID, which shows the check works.

## What can skew a Rails vs Rust comparison

- **Weeks apart.** The host can change between the two runs: kernel, Docker, firmware, other load. Compare `machine.txt` from both runs, and run `quiet-check.sh` both times. If the host changed, rerun Rails next to Rust.
- **Writes enqueue jobs and no worker runs them.** Grading and replies insert `delayed_jobs` rows that nothing drains. Rails does that insert. If Rust skips it or does the work inline, its writes cost differently.
- **Data grows during the run.** Replies and grade versions add a few thousand rows over the protocol. It is the same for both targets, since each run restores the dump first.
- **Rails boot.** Puma boots 24 workers without preload. The startup time covers the first worker that answers, not all 24, and the first minute of the 1-user warmup also absorbs YJIT compilation.
- **Proxy header.** k6 sends `X-Forwarded-Proto: https`, as a TLS proxy would. Without it, Rails' secure session cookies do not round-trip. Rust must accept the header, and may ignore it.
- **Time.** Planner, calendar and dashboard results depend on the current date. Fixed seed dates and fixed calendar ranges keep this small, but not zero.
- **Rare endpoints have few samples.** At 1 user a 5-minute run sends a few thousand requests, so an endpoint at 0.2% gets about 5. Its p99 means little. `summary.md` prints each endpoint's request count next to its latencies.
- **Rails logs a warning per GraphQL request** (a graphql-ruby deprecation notice for complexity cost), even at warn level. Rails pays for that log write and Rust will not.
- **Probe sizes** allow 0.5x to 2x. A Rust page that leaves out heavy parts of the HTML (the `ENV` blob, bundles) can stay inside that range while doing less work. Diff a few bodies by hand.

## Proof the harness works (smoke, not a measurement)

These ran on 2026-11-23 while CI jobs were running, so they prove only that the harness works.

- `results/rails/20261123T050909Z-smoke/`: production Rails at 8 users. VALID. 1,044 requests in the 20 s run, 0 unexpected, probe PASS on 75 requests.
- `results/rails-invalid-control/20261123T051117Z-smoke/`: the same run with `BREAK_ENDPOINT=course_sections` and the smoke probe as reference. INVALID: 31 unexpected 404s in the run, and the probe failed on exactly the 4 `course_sections` checks. The other 72 probe rows had the same status and byte-identical sizes as the reference.
