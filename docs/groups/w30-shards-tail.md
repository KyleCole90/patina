# w30 shards-tail

Slot 7, Opus. Covers the cp29 part-4 shard rows except GraphQL, the 15
examples that failed in both modes at cp29, and the web-core shard tests.
Harness: `/scratch/wave30/shards-tail/` (copied from w29 gaps-shard-6).

## Result

| Gate | Before (cp29) | After |
|---|---|---|
| calendar | 0 | 0 |
| modules_pages | 0 | 0 |
| outcomes_rubrics | 0 | 0 |
| groups_collab | 0 | 0 |
| analytics | 1 | 0 |
| graphql | 9 | 9 (graphql-coverage owns it) |
| pass-4 domains (10 scenarios + jobs) | 0 | 0 |
| pass-4 enrollments | 1 | 0 |
| `cargo test -p canvas-web-core shard::` | 2/2 | 2/2 |

`write-safety/check.py`: 0 fallbacks after a write.

## Landed

| SHA | What |
|---|---|
| 742e3b56c70 | `db::user_associated_accounts` reads only login-shard associations. |

## Analytics page_views (fixed)

`PageView.for_user` filters a viewer's rows with
`user.associated_accounts.shard(user)`. Switchman expands a record
argument to `user.associated_shards`, and OSS returns only
`[Shard.default]`. For a remote student the query therefore runs on the
login shard, finds no associations, and keeps only `account_id IS NULL`
rows. A runner probe on the slot confirmed this: `associated_accounts`
returned 2 accounts, and `.shard(rs)` returned 0. Rust read every shard
through the request views. The fix is at the helper (`uaa.id <
IDS_PER_SHARD` on the request views), not at a permission check. Its other
caller is the admin merge page, whose Rails code is
`associated_accounts.shard(Shard.current)`. Shard.current is also the
login shard there. The CSV and JSON page_views paths both go through
this helper.

## Enrollments `reverse` settings.encryption_key_hash (harness)

Rails' `config/initializers/canvas_security.rb` writes
`encryption_key_hash` when a process boots and the row is missing. The
`reverse` scenario runs a Rails-only `rails runner`
(`rails_only_shadow_ruby`) after the before-snapshot. That boot wrote
the row on the Rails side only. No request writes it. The harness base
`login_base.sql` now carries the row (and `settings_id_seq` 3), as every
booted deployment does. Rust's server does not run this boot check.
`canvas-migrate` (installer `check_key`) and `canvas-cli` setup write
and verify the hash instead.

Other harness fixes, which live only in `/scratch/wave30/shards-tail`:
the jobs drain mounts the harness `database.yml`, because a fresh
worktree's `config/database.yml` is an empty root-owned mountpoint. Runs
use `SERVED_MISS_WAIT=2`, because with 0.3 s one Rust-served PUT was
counted as Rails-served (the Rust log has `served="rust"` for it). A
fresh worktree also needs the untracked `Gemfile.rails80.plugins.lock`
and `config/domain.yml` copied in, or Rails won't boot (bundler) or
returns 500s (`Missing host to link to`).

## The 15 examples that failed in both modes at cp29

All 15 are artifacts of the run environment, not Rust or Rails bugs.
Twelve passed at cp28, which had open network access. The three scopes
examples have failed in Rails mode since cp2 for another reason.

| Examples | Cause |
|---|---|
| account_admin_statistics x6, sub_accounts/statistics x2 | `accounts/statistics.html.erb` loads `//www.google.com/jsapi`; offline `google` is undefined. |
| rce_next_toolbar 13:4, 13:5 (math) | MathJax comes from cdnjs (`packages/canvas-rce/src/enhance-user-content/mathml.js`). |
| wiki_pages_media 1:1 | The example itself checks `https://s3.amazonaws.com/arc-qa/caption_video.mp4`. |
| discussions_reply_attachment 1:1 | It counts any `ERR_NAME_NOT_RESOLVED`, not only the XSS target. A Chromium on the slot's internal network, run against Rails (`tools/xss_probe.py`), showed no google.com request. Patch below. |
| scopes_api_controller 1:1:1:1-3 | The spec stubs `ApiScopeMapper` with the fallback in the spec process. External and Rust modes answer from another process. The checkout has the generated `lib/api_scope_mapper.rb` (gitignored, since 11-25), whose resource name is "OAuth 2". Passed at cp1-ext before that file existed. Stock mode only. |

Patch for the coordinator (not committed):
`/scratch/wave30/shards-tail/reply_attachment_xss_host.patch`. It counts
only unresolved loads of the XSS target (`google.com`). That is a real spec
bug that both modes share on any network without outside DNS. It is not a
timing mask.

## Left

- graphql two-server domain (9): graphql-coverage owns it.
- Rust's server boot does not check the encryption key against
  `encryption_key_hash` the way a Rails boot does. The operator tools do
  check it.
- `user_associated_accounts` still filters `workflow_state = 'active'`, and
  neither Rails caller does. No gate covers a deleted associated account.
