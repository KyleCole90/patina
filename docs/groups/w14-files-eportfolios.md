# w14 files-eportfolios (slot 11)

| Start UTC | End UTC | Rust added (crates) | Commits |
|---|---|---|---|
| 2026-11-30T08:31Z | 2026-11-30T17:25Z | +850 / -103 | `66cf5c4b056`, `6a2c738451f`, `bd039c8c42a`, `0620636ab33`, `4e24ae910ee` |

**Ported** (cp13 requests moved):
- `66cf5c4b056` (15): the accessibility page's 401 through `render_course_unauthorized` (2); `/files/` (2). Eportfolios: the shared-link `verifier` writes `session[:eportfolio_ids]`, which the read right then reads (2); anonymous page views; `recent_submissions` through `submission_json` (1); submission sections (1); an empty category gets its "New Page" (1); `export` queues `ContentZipper` (1); the HTML form delete (1). `files#show`: the 404 page in the course context (1) and the unsandboxed iframe (1). A new course's syllabus gets attachment associations (1).
- `6a2c738451f` (1): POST `_method=delete` on page comments (in discussions' `pages.rs`; an XHR skips `cache_buster`).
- `bd039c8c42a` (2): `file_session/clear` (1). A void session goes to Rails, which redirects (the other 2 cp13 requests). Module-item file views log the AssetUserAccess, and a previewable file in a module marks the module read (1).
- `0620636ab33` + `4e24ae910ee` (2): the `file_preview` media page (`layout: false`) through a new `Page::bare_body` hook, followed by the module read and the access log.

**Gates** (final builds on HEAD `668547b1119` plus these changes)
1. Parity (`rust/scripts/files-eportfolios/run.sh <setup> <diff>`): a11y 7/7, ep 20/20, fs 6/6, cc 1/1 (associations SAME), fsc 4/4, fsv 1/1 (real cookie, logout), mi 4/4 (AUA rows SAME), fp 4/4 (AUA and progression SAME). Allowed differences: per-user ENV keys in mi/fp, because each server gets its own student; new row ids are normalized. A repeat module view bumps the progression's `lock_version` once more in Rust. That comes from the shared `module_action` helper; the first view matches.
2. Rust mode, all passing: accessibility_checker_app 22, eportfolios 16, eportfolios_content 5, new_files 39, courses_api 427, files_show 2, rce_next 38, context_modules_progressions 21, application 2, auth 1, files_toggle 6, login_logout 10, files_v2 54, registration_landing 8. External mode on the same files also passed, except files_toggle:85 once. files_v2 hit the stale Chrome frame failure once; it passed after a Chrome restart.
3. Served on the eportfolio run: 863 Rust, 4 proxied (`submissions/show_preview`, slot 12). All 19 `file_preview` requests were served by Rust.
4. Negative control: setting `assignment_name` wrong in recent_submissions fails eportfolios_spec:157. Reverted.

**Left**
- Blockers: `inline_view` POST 422 (4): Rails writes an ErrorReport whose backtrace is Ruby's. Kaltura `startSession` (2) and the media info that follows the media preview.
- Other owners: `no site admin` (3, `shared_brand_configs` in accounts.rs), `submissions_zip_upload` (2, gradebook), `show_preview` (2, slot 12).
- Not done: `file_preview` for a user's own media (no cp13 request).

**Shared changes**: `page/` `bare_body` (additive, own commit); `pages/html.rs` POST override (own commit). Note for page-shell: Rails compares the cookie's whole-second refresh time to the exact `last_logged_out`, and `auth.rs` truncates it. I fixed that, but it made files_toggle:85 fail every time: Rust is fast enough that a logout and the next request fall in the same second. I reverted the fix.
**Slowed by**: rebuilds under load, and bisecting files_toggle:85. I ran `git stash` once in my worktree before the coordinator's rule; the stash and pop were one command.
