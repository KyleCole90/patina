# Wave 29: gaps-shard pass 5 (slot 7)

Area: multi-shard completeness. Two Postgres servers on slot 7
(`w29-login-7:public` + `w29-postgres-7:campus7`, Redis DB 8,
`--internal` network `w29-shard-7`, no external sends). Started as a
Gemini worker, finished on Opus after the wave 29 pause.

## Landed

| SHA | What |
|---|---|
| `73bf8fb9d48` | WriteScope helpers in 22 `canvas-db` files map `RETURNING` ids back with `scope.returned`, bind `scope.stored` ids, and move the last raw pool writes in those helpers onto `WriteScope`. |
| `99564fb99ef` | 95 call sites in 67 files that built global ids as `shard * 10^13 + id` (or `* IDS_PER_SHARD`) now call `canvas_db::shards::global_id`, which does not double-shift ids that are already global. Includes a stale `Cargo.lock` entry (`canvas-serializers` -> `canvas-core`). |
| `03ae32fcfdd` | `web-core/src/shard.rs` picks the request shard from GraphQL camelCase `*Id`/`*Ids`/`contextCode(s)` args, Relay global ids, JSON-string `variables`, and inline id literals in `query`. |

Counts: manual `* 10_000_000_000_000` sites in Rust crates are now 0
outside `web-graphql` (graphql-docs owns those two) and one test
fixture example (`jobs/examples/ruby_enqueue_fixture.rs`). Fallback
sites: +0 / -0.

## Verification

- Pass-4 regression, non-enrollment domains (`p4_two_server_domains.py`):
  10/10 domains, 68 HTTP requests + jobs, `TOTAL FAILURES: 0`.
- Pass-4 regression, enrollments (`p4_two_server_enrollments.py`):
  40/40 requests, 0 HTTP diffs. The one DB diff is the known pass-4
  fixture row `settings.encryption_key_hash` in `reverse` (identical
  in pass 4's run 6).
- Negative control: `shards::global_id` mutated to double-shift
  already-global ids failed the domains gate with 12 failures across
  assignments, submissions, grading, quizzes, discussions and lti.
  Source and binary restored afterwards.
- `cargo test -p canvas-web-core shard::`: 2/2 pass.
- `write-safety/check.py`: 0 fallbacks after a write.

## Not done: 6 new two-server domains

The harness `/scratch/wave29/gaps-shard-5/two_server_wave29.py` covers
calendar, modules_pages, outcomes_rubrics, groups_collab, analytics and
graphql. All six Rails oracles pass (`RAILS_ONLY=1`). Against Rust, all
six fail on first contact (calendar 22, modules_pages 21,
outcomes_rubrics 21, groups_collab 17, analytics 10, graphql 9).
Nothing was gated for these domains, so no fixes for them landed.
I stopped here because Claude weekly usage reached 90%.

The dominant root cause is raw writes through the request pool. That
pool's search path resolves `courses`, `wiki_pages`, etc. to
cross-shard UNION views, so the first write of each scenario raises
`cannot insert into/update view`, and the 404s that follow cascade
from it. First failing write per domain (from the Rust `error_reports`):

- calendar: `calendar_rows::touch_context` (`UPDATE {table}` on
  `pool`). Also `insert_appointment_group` scopes by `row.id` (0 for
  a new row, so the default shard); Rails creates the group on its
  first context course's shard. Context codes (`course_<id>`,
  `appointment_group_<id>`, `effective_context_code`) are stored
  global; Rails stores them relative to the row's shard. That needs
  a `WriteScope` helper to localize asset strings.
- modules_pages: insert into `wiki_pages`, update of `context_modules`,
  and update of `content_tags` on the raw pool (the route files
  listed below).
- outcomes_rubrics: `root_outcome_group` inserts
  `learning_outcome_groups` on the raw pool. The rubric create then
  hits `RowNotFound`.
- groups_collab: insert into `group_categories` on the raw pool.
- analytics: insert into `account_reports` on the raw pool
  (`provisioning_csv`).
- graphql: `updateDiscussionTopic` updates `discussion_topics` on the
  raw pool (web-graphql, owned by graphql-docs).

Route files that still write through `pool.begin()` or raw `pool`
(from the pass-5 audit): `web-groups/src/routes/groups_collab/{categories,groups,memberships,collab_writes,conf_writes,conf_join,conf_extra,web_extra,microsoft_sync}.rs`,
`web-modules/src/routes/modules/{api_modules,api_modules_writes,api_items_writes,add_item,update_item,overrides_and_rules,web_writes}.rs`,
`web-modules/src/routes/pages/api_handlers.rs`,
`web-core/src/routes/modules/{api_items,duplicate_content,module_action}.rs`,
`web-grading/src/routes/outcomes_rubrics/{outcome_groups,outcome_results/jobs}.rs`.

Harness notes for the next pass:
- calendar case 12 (manager reserves for a remote student) returns
  400 `ineligible participant` on Rails. This is OSS
  `User#associated_shards` again, so it is kept as the oracle.
- graphql drops `setCoursePostPolicy` and `createSubmissionDraft`.
  On Rails OSS both insert into `public` with a remote `course_id`
  and fail with `PG::ForeignKeyViolation` (upstream Switchman bug).
  `setAssignmentPostPolicy` still covers remote `post_policies`.
- `p4_two_server_enrollments.py` needs
  `CANVAS_RUST_SERVER_NAME=w29-rust-7`, or every response counts as
  Rails-served.
- `canvas-jobs` is a bin of `canvas-server`
  (`-p canvas-server --bin canvas-jobs`).
- Slot setup: `/scratch/wave29/gaps-shard-5/setup_slot7.sh`. Per-domain
  runner: `run.sh <scenario> <log>`. Rust error reports: `errs.sh`.

## Cleanup

Removed the slot 7 containers and network, the target
`/scratch/cargo/w29-gaps-shard-5`, and the worktree. Harness, seed and
logs are kept in `/scratch/wave29/gaps-shard-5/`.
