# w19 tooling

Tooling fixes for problems that slowed wave 18 down. No Fallback sites were
ported: `Fallback(` count in the touched files is 0 before and 0 after, and
no proxied counts changed.

## Changes

| SHA | What |
|-----|------|
| c91db259875 | `rust/scripts/gate_db.py`: shared public-only `snapshot`, `restore`, `tables` and `pg_dump`. 25 gate diff scripts now call it. `group-worker.md` says to run each `commit-paths.sh` call as its own command. |
| 34c4c352d47 | Policy differential recordings: `rust/scripts/policy/frozen.rb` freezes Rails' clock; the 7 tests read `policy_clock`; all 7 DBs re-recorded. |
| 58070adf10a | `both-modes.sh` resets the Rails server's caches after the specs. |

## 1. commit-paths exit code

The script already exits 1 when it refuses a request. A sandbox repo showed
exit 1 for a 3-way conflict, exit 1 for a failed guard, and exit 0 for a
request that landed. Wave 18's "exit 0" had a different cause. Its command
was `set -e`, then two `commit-paths.sh` calls, then `git log`, all in one
multi-line command. The agent's Bash tool runs a multi-line command to the
end even under `set -e` (checked here), so the final `git log` set the
exit code. The script is unchanged. `group-worker.md` now says to run each
call as its own command and to confirm the commit with `git log`.

## 2. Gate DB diffs

`gate_db.py` adds `--schema=public` to every dump, keeps the standard
excludes, and strips empty COPY blocks. Changes to the copies:
- The 18 copies of the `diff.py` template, plus `hits-auth/flows.py` and
  `session-cookies/gate1.py`, now delegate `snapshot_db`, `restore_db` and
  `dump_tables` to it. The two symlinked copies (`accounts-a`,
  `shared-errors`) follow their targets.
- The 4 `dump_db` variants call `gate_db.pg_dump`: `timeparse`,
  `params-a`, `routes-unreg-b` and `routes-calendar-groups-comms`.
- Left unchanged, because they already cannot reach a `*_snap` schema:
  `accounts-lazy` and `siteadmin-a` already dump public only. The
  `migrations` and `sis-jobs` `db.sh` scripts dump named tables with
  unqualified `-t`, which matches only tables on the search path.

No copy was deleted, because each one is still run by its own `run.sh` and
cited in a group doc.

Gate on `canvas_test_5`, with a planted `zz_snap.users` table of 200k rows:
- Old code: a 21.6 MB dump that included `zz_snap`.
- `gate_db`: 88 KB, byte-identical to the dump without the schema. This
  compare ignores pg_dump's random `\restrict` key lines.
- `restore` brings back a mutated seed. `tables()` equals the old
  `dump_tables()`. The old and new `dump_db` output is identical.
- `zz_snap` was dropped afterwards.

## 3. Policy differential tests

Before: 4 of 7 tests failed. Coursework had 44 mismatches, groups 34, files
12 and wiki 8. When each test's `now` was set to its recording time (the
DB's newest `created_at`), all 7 passed with 0 mismatches. Rust was right.
The worlds set dates relative to the wall clock (`2.days.ago`, `days(n)`),
and the tests compared those dates with today's clock.

The fix:
- `frozen.rb` runs ahead of every world and recorder script. It freezes
  Rails at 2026-05-04 12:00 UTC and records that instant in
  `policy_clock`.
- The tests use `policy_clock` as `now`.
- The scripts go to `rails runner -` over stdin, through the shared
  checkout's compose project, so a worktree's copies are the ones that run.
- `world_outcomes_rubrics.sh` and `files/policy_diff.sh` copy the schema
  from `canvas_test` instead of slot 9 and slot 8.

Freezing in May needed that month's date partitions. Without them,
canvas_partman opened a second connection inside the caller's transaction,
and the run died with `async_exec for nil`. `frozen.rb` runs the 4 Canvas
partitioners after freezing.

After: all 7 DBs were re-recorded and all 7 tests pass. Mutating
`course.rs:466` (`end < now` changed to `>`) gave 46 mismatches in
`differential.rs`, and the mutation was reverted. Re-recording replaced
`canvas_policy_files`, which also removed its old `ep_snap` schema.

## 4. Rails test server 500s after gate 2

Reproduced on slot 5:
1. Run `section_paces_spec` in external mode with `both-modes.sh`.
2. Seed with `hits-auth/pace_seed.rb` through the server container.
3. Send `GET /api/v1/courses/1/sections/2/pace` without
   `X-Canvas-Test-Reset`.

The request returned 500. Its ErrorReport was `NoMethodError` because
`Account.site_admin` was nil in `load_pseudonym_from_access_token`. The
server had cached the special-account ids from the spec run, and the
seed's `TRUNCATE ... RESTART IDENTITY` had recreated those accounts under
other ids. One reset request cleared the 500. About 55 gate-1 drivers
never send the reset header (hits-auth `flows.py` is one of them).

The fix: `both-modes.sh` ends with one reset request to `/health_check`.
That action loads no account, so the cache refills from the seeded rows.
Running the same steps with that request added returned 200.

## Left

- The ~55 gate drivers without `X-Canvas-Test-Reset` still go stale if
  something other than `both-modes.sh` changes account ids under a running
  server, for example running specs by hand. Restart the server, or send a
  reset request, before gate 1.
- `cargo fmt --check` already reported drift in `canvas-policy` (src and
  tests) before this wave. These commits did not reformat it.
