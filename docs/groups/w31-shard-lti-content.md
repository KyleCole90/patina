# w31 shard-lti-content

Slot 10, Opus. Deep two-server shard parity for LTI 1.1 and 1.3 and for
cross-shard content (copy, export, blueprint). Harness:
`/scratch/wave31/shard-lti-content/` (copied from w30 shards-tail,
containers `w31-shard-lti-content-*` on an `--internal` network, no
outside sends). Gate: `two_server_w31.py`, scenarios `devkeys`, `lti13`,
`lti11`, `content`. Every case compares Rails and Rust from the same DB
snapshot: status, body, DB rows on both shards, and side effects. The
content scenario drains jobs with Rails `Delayed::Testing.drain` and with
`canvas-jobs drain` under `RUST_JOBS_ONLY=1`.

## Result

| Gate | Before | After |
|---|---|---|
| devkeys (15 cases) | 6 | 0 |
| lti13 (17 cases) | 36 | 1 |
| lti11 (12 cases) | 32 | 0 |
| content (9 cases + drain + 16 after) | 43 | 32 |
| G4 mutation control | - | lti13 2 -> 11 |

`write-safety/check.py`: 0 fallbacks after a write.

## Landed

| SHA | What |
|---|---|
| ec62ab7dd94 | Cross-shard LTI parity (see below). |

## What was wrong, and the fixes

**Writes into the read views.** A request that names a remote id reads
through `pg_temp` UNION views, which can't be written. Content migration,
content export, progress, migration issue, child subscription, master
migration and master content tag writes, the AGS `lti_results` insert,
the course update transaction (blueprint template), and the AGS mapped
assignment update all wrote raw. They now run in
`shards::begin_translated` on the owning record's shard.

**`shard * IDS_PER_SHARD + id`.** 105 sites in web-lti and web-core's LTI
routes built global ids this way. A remote row's login-relative id is
already global, so this made `3e13+1` from `2e13+1`. They use
`shards::global_id` now (a sweep, `tools/global_sweep.py`).

**Shard.current reads.** Rails runs a plain `Model.where` on
`Shard.current` (the domain root's shard), and an association scope on
the owner's shard. Rust reads every shard through the views. Matched:

- `deployment_ids_for_context` outside a shard activation: the
  external tools index without `include_parents`, and the deep-linking
  tool lookup (`ToolFinder.from_context`, which Rust didn't filter by
  controls at all). `ContextToolFinder` (AGS, `include_parents`) reads
  the context's shard and stays unrestricted.
- The AGS `lti_id` user lookup (`User.active.where(lti_id:)`): a remote
  student is "not found in course" (422) from the login domain.
- The AGS results index (`Lti::Result.active.where(line_item:)`).
- `user.roles(root_account)` (the 1.1 instrole): `user.enrollments` spans
  `associated_shards`, only the default shard in OSS, as w30 found for
  `user_associated_accounts`.

**Ids as stored.** Rails orders on the course's shard by the ids it
stores (NRPS members, the submissions index), builds `asset_string`s and
`asset_group_code`s from local ids, `content_tag_<local id>` opaque ids
(`lti_1_1_id`, resource link ids), and sourcedids relative to the tool's
shard. URLs use `to_param` (`2~1`): launch redirects, return and outcome
URLs, crumbs, course nav tabs, Link headers.

**Other.** `lti_context_controls.path` is translated in the shard views
(each `a`/`c` token to a login-relative id). The AGS line item
`client_id` check compares global ids. Legacy and encrypted sourcedids
decode to login-relative ids. Binding an LTI key in the registration's
own account runs the registration binding service
(`run_account_binding_tx`, moved to web-core), not the API key path.
`ctx` finds a remote test domain root on its shard. `nav_tabs` placement
aggregation no longer groups over a view. The 1.1 sessionless launch
saves the user's `lti_context_id` like `prepare_tool_launch`.

## Rails oracle quirks (cases dropped or kept)

Rails OSS in test mode does not activate the domain root's shard, so
these cross-shard writes fail upstream, and the gate drops them:
remote developer key create, registration and binding create, and AGS
line item create (FK violations with `Shard.current` = login). The lti13
setup builds the production state with FK checks off
(`session_replication_role = replica`). Kept as oracle: both cross-shard
course copies end `failed` in Rails (local file store reads the
global-id partition path), and the blueprint sync ends `exports_failed`
(FK violation on `child_subscription_id`).

## G4

`tool_owns` (AGS line item ownership) reverted to the raw
`li.client_id == dk_global` compare: lti13 went from 2 to 11 failures
(case 8 show and case 9 update: Rails 200, Rust 412 "Tool does not
have permission to view line_item", plus 9 DB diffs). Reverted; the
clean binary is back at 2.

## Regression gates

On the rebased clean binary: the w29 shards-tail set (calendar,
modules_pages, outcomes_rubrics, groups_collab, analytics, graphql) all
PASS (graphql was FAIL 9 at the w30 baseline). The pass-4 domains and
enrollments gates are at 0 except one noise diff: pass-4 runs show a quizzes
`versions.yaml` diff. It was harness noise: each server generates its
own random `lti_context_id`, Psych quotes one that starts with `09`
(the invalid-octal rule, which the Rust emitter also has), and the
harness normalizer only replaces unquoted uuids. It came up on the
Rails side in one run and on the Rust side in another.

## Left

- content (33): the Rust drain does not run the remote-shard export,
  copy, and blueprint jobs the requests queue, so exports stay `created`
  and migrations unfinished. The blueprint course update answers
  `blueprint: true` where Rails answers false. Content migration JSON
  `id_prepender` and `progress_url` use login-relative ids.
- lti13 `asset_user_accesses.display_name` for the tool launch: Rails
  looks the asset up by local id on the login shard and finds the site
  admin's tool with the same local id.
- The inherited-template LTI binding (`bind_inherited_lti_key`) is not
  ported; it still binds like an API key.
- `course_` / `account_` / `user_` opaque ids in 1.1 launches use global
  ids; Rails' `context_id_for` uses `asset_string` under the tool's
  shard. The harness normalizes `lti_context_id`, so no gate covers it.
