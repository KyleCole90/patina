# Wave 28 Switchman shard routing (pass 4)

Closed the cross-shard read/join audit and two-server non-enrollment
parity items from `w28-gaps-shard-3.md`:

- `80981b14a06`: expanded `shard_views.sql` to project all 300
  sharded base tables in one round-trip (excluding unsharded tables
  and shadow copies), removed 6,173 explicit `public.` read lines
  (6,172 static + 1 dynamic `INNER JOIN public.` in
  `accounts_rows.rs:794`) and all 6 non-test `ORDER BY ctid` sites
  across `canvas-db` and `canvas-console`, added `BASE_WRITE_POOL`
  (swapping only when `canvas.read_shards` is set so explicit shard
  pools like `&active.pool` stay on their owning shard),
  `GlobalId::to_param`, and shard-relative ID helpers, and fixed
  cross-shard writes and reads across assignments, submissions,
  grading, quizzes, discussions, files, inbox, LTI, and user
  merge/split.
- `cca03e986ef`: added `canvas-core` dependency for
  `canvas-serializers` in `rust/Cargo.lock`.
- `dfd93cd8e7d`: bound `BASE_WRITE_POOL` per sharded HTTP request,
  formatted foreign URLs with `to_param`, localized override
  `student_ids` and version YAML snapshots, and matched Rails
  Switchman shard scoping across all 9 non-enrollment HTTP domains.
- `6a2e30b63e6`: extended `canvas-jobs` worker claiming and
  execution across all registered Switchman shards, respecting
  `switchman_shards.jobs_held` and per-shard connections for
  `Progress::Work` and `Delayed::PerformableMethod` jobs.

## Cross-shard read/join inventory

- Scanned all 9,127 non-test `sqlx::query*` sites across
  `rust/crates/` (`db`: 7,517; `web`: 1,246; `jobs`: 187; `policy`:
  78; `cli`: 36; `console`: 25; `web-grading`: 19; `migrate`: 18;
  `server`: 1).
- Generalized `rust/crates/db/src/shard_views.sql` from its small
  hardcoded table list to dynamically project all 300 sharded base
  tables from `pg_catalog` (keeping unsharded `public.settings`,
  `public.notifications`, `public.delayed_jobs`, `public.failed_jobs`,
  and `public.switchman_shards` unprojected).
- Removed 6,173 explicit `public.` read lines across 245 files
  (`db`: 6,086 across 152 files; `web`: 69 across 35 files;
  `web-grading`: 8; `jobs`: 7; `console`: 2; `policy`: 1) so
  cross-shard reads and joins resolve through the request's
  `pg_temp` shard views; 0 sharded `public.<table>` references
  remain in runtime server/worker SQL (only unsharded global tables,
  Postgres extension operators/types, and single-DB `cli/src/audit.rs`).
- Removed all 6 non-test `ORDER BY ctid` queries (PostgreSQL views
  have no `ctid` system column).
- Aligned OSS Switchman `associated_shards` (`[Shard.default]`)
  read/write semantics where Rails intentionally scopes to the
  default shard (`user_index_enrollments`, `UserMergeData`,
  `User#conversation_context_codes`, `ScheduledSmartAlert` cleanup,
  `AbstractAssignment#enrollment_active_for_assignment?`) and dual-shard
  `ConversationParticipant` replication (`conversation.shard` +
  `user.shard`).

## Verification

- Two-server non-enrollment parity gate (slot 7, PostgreSQL 14
  `w28-login-7:public` + `w28-postgres-7:campus7`, Redis DB 8,
  `--internal` network `w28-shard-7`, no external sends):
  10/10 domains passed (`TOTAL FAILURES: 0`), 68/68 HTTP requests +
  4 cross-shard jobs + 3 held-shard jobs, 0 proxies (`served="rust"`),
  0 DB diffs across both PG servers, 0 rows leaked to `remote:public`:
  `assignments` (9/9), `submissions` (7/7 forward + reverse),
  `grading` (7/7 forward + reverse), `quizzes` (9/9), `discussions`
  (8/8), `files` (9/9), `inbox` (6/6), `lti` (7/7), `user_merge`
  (6/6), and `jobs` (4 cross-shard jobs drained identically +
  `jobs_held`: shard 1 drained, 3 held shard 2 jobs untouched).
- Pass-3 enrollment regression gate (`two_server_enrollments.py` on
  slot 7): caught and fixed a real regression in `shards.rs::begin_write`
  where `BASE_WRITE_POOL` had overridden explicit `&active.pool`
  connections; after fixing `begin_write` to swap only when
  `canvas.read_shards` is set, all 40/40 HTTP requests passed with
  0 proxies (`served="rust"`) and 0 DB diffs across `admin` (13/13),
  `observers` (6/6), `observers_reverse` (6/6), `bulk` (3/3),
  `notifications` (2/2), `notifications_summary` (2/2), and `reverse`
  (8/8 HTTP + all enrollment/user/shadow/job tables identical; only
  a fixture-baseline `settings.encryption_key_hash` row inserted by
  Rails during its post-snapshot `save_shadow_record` runner because
  pass 4's `login_base.sql` predated first `attr_encrypted` access).
- Gate 4 negative control: mutating `web-lti` `external_tools.rs`
  `create_action` from `WriteScope::for_parent(e.pool, ctx.id())` to
  `WriteScope::for_shard(e.pool, 0)` failed `SCENARIO=lti` with 8
  failures (exit code 1): 5 HTTP diffs (`POST`/list returned `id=1`
  instead of `20000000000001` and wrong `deployment_id`; `GET`/`PUT`/
  `DELETE` returned `404` instead of `200`) and 3 DB diffs (row leaked
  to shard 1 `public.context_external_tools`, missing
  `remote_context_external_tools` row, `delayed_jobs` count 9 vs 10).
  Reverting restored clean worktree and binary.
- Write-safety audit: `python3 rust/scripts/write-safety/check.py`
  reported `0 fallback(s) after a write`; `0` new `Fallback(` sites
  (`+0 / -0` across touched files).
- Unit tests (3/3 passed): `canvas-core::id::tests::splits_and_parses`,
  `canvas-db::shards::shard_gate::switchman_keys_follow_the_active_shard`,
  `canvas-web-core::shard::tests::nested_ids_select_shards_but_free_text_does_not`.

## Remaining

- Static audit of untested `WriteScope` paths outside the 10-domain
  two-server suite identified ~27 `canvas-db` helpers with
  `RETURNING id` that do not yet convert returned IDs through
  `scope.returned(...)` (e.g. `create_assignment_group`,
  `create_late_policy`, `find_or_create_usage_rights`,
  `start_preview_quiz_submission`, `insert_rubric_assessment`,
  `assign_peer_review_request`).
- Static audit also flagged ~45 remaining manual
  `default_shard * 10_000_000_000_000 + id` expressions across
  `web-modules`, `web-groups`, `web-grading`, `web-users`,
  `web-accounts`, `migrate`, and two serializer helpers
  (`attachment.rs:1302`, `course.rs:287`) that should migrate to
  `canvas_db::shards::global_id` so foreign IDs are never
  double-shifted.
- Additional subdomains not yet covered by two-server HTTP+DB
  parity fixtures: calendar/appointment groups, modules/pages,
  outcomes/rubrics, groups/collaborations, analytics, and GraphQL
  cross-shard mutations.
