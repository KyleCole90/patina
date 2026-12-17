# w29 gaps-shard-6

Six two-server gates (`two_server_wave29.py`, Rails vs Rust, login shard
plus a remote shard on a second Postgres server). Slot 7, Opus.

## Result

| Domain | Start | End |
|---|---|---|
| calendar | 22 | 0 |
| modules_pages | 21 | 0 |
| outcomes_rubrics | 21 | 0 |
| groups_collab | 17 | 0 |
| analytics | 10 | 1 (page_views, below) |
| graphql | 9 | 9 (left to graphql-coverage, below) |

- Pass-4 regressions: `p4_two_server_domains.py` 0 failures (all 10
  scenarios, jobs included). `p4_two_server_enrollments.py`: 1 failure,
  `reverse` settings row `encryption_key_hash`, which Rails writes. It
  fails the same way in gaps-shard-5's run, so it predates this work.
- Negative control: one mutant build (`begin_translated` always
  `begin_write`, and no stream-item shard scope). calendar 18, modules 20,
  outcomes 21, groups_collab 16 and analytics 7 failures. Mutants reverted.
- Write safety: 0 fallbacks after a write. `cargo test -p canvas-core -p
  canvas-db --lib`: pass.

## Landed

| SHA | What |
|---|---|
| 4adb308734d | The lever: `shards::begin_translated` (below), signed id translation, versions inside a translated tx. |
| 9a61b93bef0 | Calendar. |
| 3dcc3554f45 | Modules and pages. |
| 6ec3698791a | Outcomes, rubrics, rubric assessments. |
| 60988d5e2fd | Groups, memberships, categories, conferences, collaborations. |
| 461c5d11b37 | Analytics: activity stream, statistics, quiz statistics URLs, account reports. |

## The lever: translated write transactions

Request reads go through `pg_temp` UNION views over the shards, and they
are read-only. WriteScope works but needs every key bound through
`stored()`/`returned()`. `begin_translated(pool, parent)` opens a write tx
on the parent's shard where each sharded table is a temp view showing keys
the way the read views do (login-relative). An `INSTEAD OF` trigger stores
them shard-relative. Asset strings (`context_code` etc.) and id arrays
(`root_account_ids`) read raw, as Switchman leaves them, and are localized
on write. So code written against request ids writes a remote shard
unchanged. The views are built once per connection, tagged by
`canvas.write_views`. On the login shard it is `begin_write`.

- `load_row_attrs` and `insert_typed_version` notice a translated tx and
  run on the shard's own tables with the shard-relative id. A version's YAML
  then has `id: 1`, as Rails serializes it.
- A translated tx must not enqueue jobs or write unsharded tables: they
  would land in the remote schema. Those sites stay on `pool.begin()`.
- Read views and write helpers translate negative ids too (Switchman's
  `signed_id_operation`). Rails renders quiz `grader_id` -1 on shard 2 as
  `-20000000000001`.

## Rails quirks matched

- Context codes are stored local. Calendar JSON computes them as Rails does.
  The `POST appointment_groups` response renders under the group's shard.
- Url helpers on records use `to_param` (`2~1`). Raw-id helpers keep the raw
  id. So Link bases are fixed per route, not in `Api.paginate`.
- `GroupCategory.where(context:)` and `users_not_in_groups` run on the
  current (login) shard. A remote course's categories never list, and its
  unassigned count is 0.
- Bare-integer `user_id` assignment stores the login-local id on the remote
  shard (wiki pages).
- `validate_completion_requirements` runs under the module's shard, so
  global-form tag ids drop.
- Rubric models have no `root_account` association, so `root_account_id`
  renders as stored. Version-loaded submissions keep their stored keys.
- `RubricAssessment` lives on its association's shard, not the root
  account's.
- `ContextModule#destroy`'s `save!` invalidates and re-evaluates
  progressions (`lock_version` +2).
- `cache_buster` skips `/api/` paths and adds no-store on the web
  `statistics/over_time`.
- Rubric criterion ids are `rand(10_000)` in Rails, unseeded. The gate
  normalizes the suffix.

## Left

- analytics `GET users/:remote_student/page_views` (sub-admin of the remote
  root account): Rails finds no account the viewer may see among the user's
  associated accounts. It queries only `account_id IS NULL`, so it returns
  0 rows. Rust grants `view_statistics` through the remote root account's
  admin and returns 1. This is a permission evaluation of a remote account
  for a login-shard admin. It needs its own look.
- graphql (9): `updateDiscussionTopic` does a raw `UPDATE discussion_topics`
  through the request pool, `setAssignmentPostPolicy` hits "no known
  document fits", and the mutations stamp wall-clock `updated_at`.
  web-graphql was under active change by graphql-coverage, so I left it
  untouched. `begin_translated` is the tool for the raw updates.

## Gate files

`/scratch/wave29/gaps-shard-6/` (harness, seed, `LOG.md`, logs `d_*.log`,
`p4_*.log`, `gate_neg.out`).
