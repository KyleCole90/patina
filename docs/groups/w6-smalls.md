# Wave 6 smalls (slot 14)

Gemini's run was cut off by a quota error with nothing committed and ~3,240 uncommitted lines in 19 files. Opus (medium) took over at 08:59 UTC and ended at 12:06 UTC. Copy of the leftovers: `/scratch/wave6-cancelled/smalls/leftover-0900.patch`.

## Commits
- `f9690afaf3e` groups, blueprint: POST with a Rack `_method` override (form param or `X-HTTP-Method-Override`) to `/api/v1/groups/:id`, `.../memberships/:id`, `.../users/:id`, `blueprint_templates/:id/restrict_item`. These POSTs reuse the existing update/destroy actions, so authorization is unchanged. Any other POST falls back.
- `e31573110fe` accessibility: `GET /accounts/:id/accessibility` and `/api/v1/accounts/:id/accessibility_issue_summary(.json)`. They make the `read` and `can_see_accessibility_tab` checks before any query, as Rails does.
- No shared-code commits, and no new dependencies.

## Gates (build of HEAD `e31573110fe`, `/health_check` 200)
1. Parity: groups-collab `http_diff.sh` **466/466** identical, including 6 new override writes (one from a student who must be refused) and DB snapshots. Accessibility `http_diff.py` **786/786** identical, 363 served by Rust. Account summary has 5 ids × 4 users, plus term filters. HTML pages are compared on **status only**. Both scripts were extended in the commits above.
2. Check suite in rust mode: groups_student 22/22, manage_new_groups 7/7, groups_teacher 42/43, blueprint_lock 10/12. The `groups_teacher:567` clone-modal example is flaky: it passes alone twice in rust mode and once in external, and it passed the earlier full run. The 2 blueprint_lock failures (`:149`, `:161`) fail the same way in external mode. `admin_dashboard_spec` (accessibility) is not in the check suite; it fails 20/20 in both modes.
3. Served (override POSTs in those spec files): cp5 had **22 proxied**. Now **16 Rust, 5 proxied** through existing in-action fallbacks (`membership destroy triggers SubmissionLifecycleManager` 3, `group update with members or sis stickiness` 2). Accessibility account routes: 40 proxied in cp5. They are now Rust-served in parity; no check-suite spec covers them.
4. Negative control: I made the summary report `active + 1`. The accessibility parity check then reported 2 body diffs. Reverted.

## Discarded leftovers (unverified in the 2h box; patch saved)
- `groups/:id` HTML (`pages.rs`) broke the edit-group flow: the UI sent `PUT /api/v1/groups/undefined` (groups_student 1:1:1).
- Also discarded: files HTML, file_preview, and uploads (`files.rs` +1.4k), the content_migrations HTML index, eportfolio sanitize, inbox async batch, epub_exports HTML, and grade_change audit. They compiled, but the box ran out before I could run parity or both modes on them. Remaining fallbacks: collaborations (45), conferences (44), groups files (42), uploads (67), `media_attachments_iframe` (53), content_migrations (69), eportfolios, and dev keys.

## scopes_api_controller_spec (3 failures): not fixable by regenerating
Running `rake doc:api` regenerates `lib/api_scope_mapper.rb` byte-identical, so the file is not stale. The spec expects the fallback mapper, which is used only when that gitignored file is **absent** (`resource_name "oauth2"`). With the file moved aside, external mode passes 4/4. But `account_admin_developer_keys_spec [1:1:9:*]` (10 ids) needs the file **present**, per `groups/nav.md`. I restored the file. The parent must pick one state; there is nothing to commit.

## Environment notes
- `/scratch` was 100% full (Postgres hit DiskFull). I deleted only my `/scratch/cargo/smalls` (16G) and built in `~/.cache/cargo-smalls` and the worktree `~/.cache/wt-smalls`.
- I chowned `public/doc` (root-owned) to kyle so `doc:api` could run.
- The commit security-review hook flagged `discussions/topics.rs` and `serializers/discussion.rs`. Those belong to another worker; I didn't touch them.
