# w31 shard-users-accounts (slot 9)

Opus medium. Area: two-server shard parity for users, logins,
observers, user merge, account admin (admins, roles, sub-accounts,
terms), authentication providers and SIS imports, with users whose
home shard is not the account's. Login shard `w31-shard-users-accounts-login`
(shard 1, default) and remote shard `campus7` (shard 2) on the
`--internal` network `w31-shard-users-accounts-net`. Provider hosts are
`*.example.invalid`; nothing was sent to an external host.

## Landed

| SHA | What |
|-----|------|
| `6f44a3c3215` | Users and logins across shards: policy `check_accounts` and `:merge` read the default shard's logins and associations; logins are created, listed, counted and audited on the right shard; the account user search runs on the account's shard; observees read default-shard associations; custom colors and data keyed like Rails; auth provider settings |
| `53854309b57` | Account admin on a remote shard: no associations for a remote account user, destroy audit in the shard's partition with host and request id, term `stuck_sis_fields` on create, inherited custom roles from the default shard, admin links with the shard param |
| `64aa7f88998` | SIS imports for a remote account: `process_all_for_account` activates the account's shard (`canvas_jobs::worker::on_shard`), the SIS file takes the domain root's namespace, a newly active channel gets notification policies, `update_root_account_ids` looks on the default shard, tied batches list newest first |

## Why most of it is one rule

OSS Switchman's `User#associated_shards` is `[Shard.default]`. So
`pseudonyms.shard(user)`, `all_active_pseudonyms`,
`common_root_accounts_for`, `update_account_associations` and
`update_root_account_ids` read only the default shard, while
`user.pseudonyms` and `user.associated_accounts` read the user's home
shard. Rails therefore answers 403/404 for many cross-shard requests that
the Rust union views allowed (merges, observees, logins), and writes no
associations for a remote account user. The rest are writes that hit a
read view ("cannot insert into view") and now use `begin_translated`.

## Before and after

`two_server_w31.py`, 154 requests over 7 scenarios. Each compares status,
body and headers, then every table on both shards; `sis_imports` also
drains the jobs (Rails `Delayed::Testing.drain` vs `canvas-jobs drain`).

| Scenario | be1c10cb9fa | Final |
|----------|-------------|-------|
| users | 12 | 0 |
| logins | 13 | 0 |
| observees | 9 | 0 |
| user_merge | 11 | 0 |
| account_admin | 10 | 0 |
| auth_providers | 10 | 0 |
| sis_imports | 16 | 0 |
| Total | 81 | 0 |

Regressions on the merged tree (f8b22dddc8d + these changes): wave 29
shard scenarios calendar, modules_pages, outcomes_rubrics, groups_collab,
analytics and graphql 0; pass-4 domains 0 and enrollments 0.
`write-safety/check.py`: 0.

G4: the mutant drops the default-shard filter from
`common_root_account_ids` (`g4_mutation.diff`). Its gate fails observees
with the same 9 diffs as the baseline and passes the other 6 scenarios.

## Harness notes

- Normalized as environment, not behavior: tokens, crypted passwords and
  salts, `lti_guid`, auditor `hostname`/`pid`, error report backtrace,
  request context id, and the `request_id`, `hash` (Ruby's per-process
  `String#hash`) and `hostname` lines of its data.
- `job_ids` of `sis_batches` and `parallel_importers` are normalized:
  `Delayed::Testing.drain` runs without `Delayed::Worker.current_job`, so
  Rails appends no job id where a real worker (and Rust) does.
- logins case 21 (site admin adds a default-shard login for a remote user)
  is a 500 in Rails too (FK on `pseudonyms.user_id`, no shadow user). Rust
  matches it, error report included.
- SIS batches created in the same second come back in physical order,
  and Rails gave both orders across runs. The harness compares that list
  sorted by (created_at, id); Rust lists ties newest first.
- Rails renders a foreign user in a remote account's user search from the
  shadow row, stale after a rename. Rust does the same.

## Left

- The baseline 500 on `PUT users/:observer/observees/:remote_student`
  (FK on `user_observers.user_id`) is gone because the Rails 404 now comes
  first. The link insert itself was not changed, so a remote student who
  shares a default-shard root account with the observer may still hit it.
- The final gate ran on the build of f8b22dddc8d plus these changes
  without the last one (the `id DESC` tiebreak for SIS batches). The G4
  mutant has it and passed sis_imports; the commit guard built the landed
  tree.

## Gate files

`/scratch/wave31/shard-users-accounts/` (harness `two_server_w31.py` on
`two_server_wave29.py`, seed, `LOG.md`, logs `g_*.log`, `r6_*.log`,
`p4_*.log`, `g4_*.log`, `g4_mutation.diff`).
