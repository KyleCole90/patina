# w15 files-submissions-lti (slot 8)

| Start UTC | End UTC | Rust added (crates) | Commits |
|---|---|---|---|
| 2026-11-30T21:20Z | 2026-12-01T00:33Z | +276 / -19 | `bcc23c9290c`, `c20b9da705c`, `54e2113c69e`, `814a4eb9631` |

**Ported** (cp14 requests moved):
- `c20b9da705c` (2): `GET /courses/:id/search` (`smart_search#show`). Test servers have no Bedrock client, so Rails always answers `render_unauthorized_action`. Rust serves that page for logged-in users (default course unauthorized opts).
- `bcc23c9290c` (shared, own commit): `page/context.rs` no longer falls back on the course `smart_search` flag in test mode. The search tab also needs Bedrock, so there the flag changes no tab.
- `54e2113c69e` (2): `submissions_zip_upload` as the reupload dialog sends it: a urlencoded form with the `attachment_id` of a zip already uploaded through the files API. It finds the attachment with `user.attachments.find_by`, then creates the Progress and the `generate_comments_from_files` job. An attachment the user doesn't own still goes to Rails, before any write.
- `814a4eb9631` (2): `eportfolio_entries#submission`, the `submissions/show_preview` page in the eportfolio layout (RCE env, no headers, `context-course_N`). Rust renders the URL and no-submission shapes; a nil URL links to the current path, as `link_to nil` does. Text, uploads, quizzes, media, discussions and URL snapshots still go to Rails (`previews.rs` gains `render_preview_body`).

**Gates** (final build on `38ffd87b3f0` plus these changes)
1. Parity (`rust/scripts/files-submissions-lti/run.sh <setup> <diff>`): zip 6/6 (redirects, CSRF and refusals, plus Progress and job rows with ids normalized), search 7/7, sp 10/10 (student, teacher and outsider refused, anonymous, public portfolio, missing submission).
2. Check-suite ids, external and rust: eportfolios 16/16 in both. gradebook 54: rust failed `[1:2:8:5]` "ungraded as 0", which cp14 lists in `external-only.txt` (a flake) and which passed on rerun. course_smart_search (not in the check suite) fails 2/2 in both modes: the spec stubs Bedrock in its own process.
3. Served: every zip-upload request in the gradebook run went to Rust (6). In the parity runs every logged-in search and eportfolio request that isn't a named fallback went to Rust.
4. Negative control: with the job enqueue dropped from the `attachment_id` path, both gradebook reupload examples (`[1:1:15:1]`, `[1:2:15:1]`) fail with "We are currently processing your files". Reverted.

**Left**
- `due_at for an observer` (2): I ported it for an observer of one student (parity 3/3) but reverted it. Serving the course page exposes an empty Coming Up list for the spec's observer (`da_calendar_dashboard_spec:138` fails in rust mode): `page_views.rs` clears `upcoming_asg_ids` unless `course_user_has_active_by_date_enrollment`. That code belongs to the dashboard owner. My unconfirmed guess is that the spec's enrollment_state row is stale and Rails recalculates it. The fallback stays until that is fixed. With the revert, da_calendar passes 16/16 in rust mode.
- Blockers: `file_session session near a logout` (Rails compares sub-second times), `inline_view` POST, `insufficient scopes on access token` and custom column `BadRequest` (each writes an ErrorReport), `resource_selection` and the LTI 1.3 launches (nonces, signed JWTs), `lti_apps` bookmarks (ICU collation), canvadocs, turnitin, lockdown browser.
- Other owners: `api_user_content` (1) sits in `serializers/assignment.rs` (slot 3), and the full rewriter is in the web crate, which serializers can't call.

**Shared changes**: `page/context.rs` (own commit); `submissions/previews` became `pub(crate)` (in the eportfolio commit). No new dependencies.
**Slowed by**: 15-25 min release builds under load; the observer detour.
