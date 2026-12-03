# w16 files-a (slot 11)

2026-12-03 ~17:00 to ~21:30 UTC. Log: /scratch/wave16-leftovers/files-a/LOG.md.

**Fallback( sites in routes/files.rs, routes/files/*, file_store.rs and user_content.rs: 402 before
(`c5f1a63fe3e`), 386 after.** Two of the 386 are new, narrower reasons (stale enrollment state,
smart search logged out with a non-HTML Accept).

## What changed
- `ff8554b9b4f` files#index for users with more than one enrollment (was `user enrollments order`):
  - Rust issues Rails' own `Course Load` SQL (`.current.active_by_date`, no ORDER BY), so both read
    the heap's order. Rails lists a course with two matching enrollments once; Rust dedupes the same way.
  - `filter_visible_groups_for_user` is ported for course groups (currentish enrollments, not inactive or
    completed, admin or available course). A stale `enrollment_states` row falls back.
- `be1fc787a80` 14 flag sites (`policy flags`, `safe_files_jti flag`, horizon and study_assist flags,
  `estimated_duration_attributes` flag lookups) use `api::raised::db_err`: Rails' 500 and ErrorReport
  for a DB error, the flag's own reason for an unported flag.
- `e571a7ed2fb` account files: a missing, deleted or non-numeric account renders the RecordNotFound
  404 page (`plain_id`, `Account.active`). Smart search: a missing or non-numeric course renders the
  404 page (`page_course_id`). `require_user` now runs first (login redirect, or the plain 401
  `Unauthenticated` for an XHR via `fix_xhr_requests`). A logged-in XHR gets the plain 401
  `Unauthorized` with no-cache headers. The page no longer prints the head cookie-consent script.
- `2fa97834667` gate scripts in `rust/scripts/files-a/` (fuc-tail3 seed + `seed_extra.rb`).
- No shared-layer changes. db_err moved to `api/raised.rs` in 887fb607c24 (not mine).

## Gates
- Gate 1 (slot 11, HTTP + DB rows, logged-out/student/outsider cases):
  - files_index 12/12 three runs. Teacher has 4 enrollments (one course twice), s1 has 2 courses,
    and s2 has a completed course with a hidden group. ws_files_pages 12/12.
  - notfound 40/40 three runs: 36 served by Rust. The 4 proxied are smart search JSON (route-level).
- Gate 2 (check-suite ids, external vs rust): files_controller_api 144, folders_controller_api 132,
  new_files 39, new_files_student 9, new_files_folders 16, files_show 2, new_files_tools 1,
  files_v2 files 54, files_folders 19, files_student 9, files_toggle 6, files_tools 1,
  blueprint_files 8, user_profiles_api 12, smart_search_api 2. 0 failures in rust mode.
  External had 20 failures in files_v2/files_spec that are not check-suite ids.
- Gate 4 (/scratch/cargo/w16-files-a-neg, debug, dedupe removed): files_index drops to 10/12
  (teacher, both routes).
- write-safety check.py: 0 fallbacks after a write.

## Left, and why
- 386 sites, nearly all single-reason: media objects/tracks (Kaltura configured, special params,
  logged-out pages), user_content HTML rewrites, safe-files verifier cases, upload-via-url, rce_linked,
  download/show_relative not-found pages on Call-based routes (they need a page Req for the 404 page).
  Each needs its own Rails probe; this run did not reach them.
- `no site admin` (8) stays: Rails' `Account.site_admin` creates the account, which Rust would have
  to write first.
- `smart_search outside test mode (Bedrock)` is a test_mode branch that rule 6 says to replace with
  the real Bedrock call. Not done.
