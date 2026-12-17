# Wave 29: jobs-only-suite (slot 10)

Scope: the 36 examples that failed only when the check suite runs with
`RUST_JOBS_ONLY=1`, where the Rust job worker is the only job worker.

## Landed

- `d62312fb25b` Support jobs-only test draining and job parity fixes
  (11 files under `rust/`).
  - `drain_all` / `claim_all_on`: with `X-Canvas-Rust-Jobs-Only: 1` or
    `CANVAS_RUST_JOBS_ONLY=1`, `POST /rust_test/run_jobs` claims every ready
    local-shard job on `canvas_queue`, not only registered tags. Unknown
    handlers fail with inst-jobs semantics (retry with backoff, then
    `failed_jobs`). `Kernel.raise` fails with its message.
  - Parity fixes: `Auditors::Course.record_copied` rows after course copy and
    import, `ProgressRunner` error rescue in the course and conversation batch
    updates, the `inbox.conversation.unarchived.legacy` statsd metric, and a
    fix for the importer overwriting `migration_settings["job_ids"]`.
  - Test-mode hooks on `run_jobs` only (`X-Canvas-Test-Job-Id`,
    `-Fail-Progress-Complete`, `-Fail-Job`). They return statsd calls so the
    spec process can replay them.

## Gates

| Gate | Result |
|---|---|
| `canvas-jobs --lib` (`--test-threads=1`) | 49 passed, 2 ignored |
| `canvas-web` `table_tests` | 1/1 |
| Group A+B, 26 examples, rust jobs-only and external | 26/26 in both modes |
| 5 check-suite API files under `RUST_JOBS_ONLY=1` | 291/291, 0 `delayed_jobs` left |
| Group C, 10 Selenium examples, with patches | 10/10 in both modes |
| Gate 4: `Kernel.raise` branch disabled | new test fails (`Unregistered job: Kernel.raise` != `uh oh`) |
| Gate 4: `drain_all` claims registered tags only | new test fails (tests.rs:432) |
| `courses_api_spec.rb:5889,5979`, rust jobs-only | unpatched 2/2 fail; with 01+02 2/2 pass in rust, external, and stock |

## Patches outside `rust/` (for the coordinator)

All are in `/scratch/wave29/jobs-only-suite/`.

- `01-external-server-job-hooks.patch`: **KEEP.** Test-only bridge in
  `spec/support/external_server.rb`, active only when `CANVAS_RUST_JOBS_ONLY=1`.
  It follows the `fa928addf2f` `CanvasHttp` bridge: mocks set in the spec
  process become `run_jobs` headers, and the statsd and `auditor_course_records`
  rows that Rust wrote are replayed into the mocks. Rails answers 404 before
  any replay, so external and stock modes are unchanged. Probing a stub calls
  it once, which is safe because every `complete!` and `to_csv` stub in `spec/`
  uses `allow` with no call count. Covers `courses_api_spec.rb:5889` (asked
  about by jobs-coursecopy).
- `02-courses-api-link-validation.patch`: **KEEP.** Replaces stubs of
  `CourseLinkValidator` internals (`check_course`, `issues`) with a real
  broken wiki link and asserts the real result. The new assertion is stronger
  and passes in stock, external, and rust. Covers `courses_api_spec.rb:5979`.
- `04-gradebook-prefetch-race.patch`: **KEEP, preferably as
  `04b-gradebook-prefetch-race-slim.patch`.** A real frontend race: the
  `user_ids` prefetch can settle before `<Gradebook>` mounts, or React 18 can
  batch `isStudentIdsLoading` false→true→false into one update, so
  `componentDidUpdate` misses the transition and the grid stays blank. The
  fix is a load counter in `studentsState`. Vitest `GradebookInit.test.js`:
  patched 7/7; negative control (original `Gradebook.tsx`) 2/7 fail, and the
  2 failures are exactly the new tests. 04b drops the extra
  `prevProps.studentIds !==` trigger, which no test needs (04b 7/7); the
  counter alone covers both cases.
- `03-selenium-flakes.patch`: **mixed. Land `03b-selenium-real-spec-bugs.patch`
  instead.** Unpatched, the 8 examples ran twice in external and rust
  jobs-only mode: 31/32 passed. The only failure was `rce_next_spec`, on Rails,
  on a selection-offset assertion the patch does not touch. No flake
  reproduced, so each hunk is judged on whether the spec is wrong.

  | File | Verdict | Reason |
  |---|---|---|
  | `admin_settings_announcements_spec.rb`, `wait_for_ajax_requests` before `notification.reload` | KEEP | reads the DB before the save request finishes; a slower server makes it worse |
  | same file, `keep_trying_until` on the message value | DROP | polling an assertion; no repro in either mode |
  | `gradebook_spec.rb`, find score by `user_id` | KEEP | `scores_api` is an unordered `Score` query, so `.first` is undefined in any mode |
  | `postmessage_listener_spec.rb`, wait for body class | KEEP | `postMessage` dispatches asynchronously, so the immediate check races in any mode |
  | `custom_alert_actions.rb`, rescue `NoSuchAlertError` | KEEP | the rescue also catches `UnknownError`, where no alert exists, so `switch_to.alert` raises |
  | `modules_performance_shared_examples.rb` | DROP | widens a retry window; no repro |
  | `student_planner_spec.rb`, `scrollIntoView` | DROP | no repro; if the footer covers the checkbox only under Rust, that is an HTML layout parity gap, not a spec bug |
  | `files_common.rb`, `wait_for_selector` | DROP | `ff` already waits; no repro |
  | `past_global_announcements_spec.rb`, retried resize | DROP | Chrome transient error, not reproduced |

## Commit guard root cause

The guard refused this commit twice, first with `canvas_db::shards::global_id`
and then with `GlobalId::to_param`. HEAD was not broken. `/scratch/cargo/guard`
is shared by `/scratch/wt/guard-seq` (`--commit` mode) and the hook-mode
temporary worktrees, which `git worktree add HEAD` from the committer's
possibly old HEAD. Workspace artifacts hash relative paths, so both trees
share units. At 07:39 a hook-mode run rebuilt 21 workspace crates from older
sources. Those fingerprints are newer than guard-seq's unchanged files
(mtime 05:41), so cargo reused the old artifacts. Unblocked by touching the
sources of those 21 crates in guard-seq; the guard target was not deleted.
Lasting fix for the coordinator: give hook mode its own
`CARGO_TARGET_DIR`, for example `/scratch/cargo/guard-hook`, in
`rust/scripts/commit-guard.sh`. guard-seq checkouts only move forward and
write changed files with the current mtime, so a target only it uses stays
correct.

## Left

Nothing in scope. Two pre-existing `canvas-jobs` tests share `canvas_queue`
and can race under parallel test threads; `--test-threads=1` is stable.
