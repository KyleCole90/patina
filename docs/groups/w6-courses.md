# Wave 6: courses (slot 7)

Gemini's run was cut off by a quota error after about 3.5h, with roughly 2,600 lines left uncommitted. Opus took over at 08:59 UTC and finished at 13:03 UTC. The porting box ended at about 11:00 UTC; after that I only ran gates.

## Leftovers
- Kept (API side, verified): users search, roles, sections, user_ids/uuids, limit and user_id paging, log_api_asset_access. Also course update fields, destroy (delete and conclude), POST /api/v1/courses/:id/settings, include[]=observed_users and include[]=permissions, CourseProgress, and bulk_user_progress.
- Fixed: home_html did not compile (`latest_progress_for_context`); the permissions include skipped DiscussionTopic's `read_forum && moderate_forum` create grant. That case now falls back.
- Discarded (saved in /scratch/wave6-cancelled/courses/): the home_html.rs and extra_actions.rs HTML ports (classic modules/assignments/wiki home views, copy form, POST `_method` unenroll), plus the unregistered settings_html.rs (/courses/:id/settings) and create_and_web.rs (courses#create). I could not verify their HTML parity or selenium behavior within the time box.
- Security: authorization runs before work in update, destroy, users, and copy. The CSRF token is masked. The kept code has no redirects.

## Gates (HEAD ae9c91b1096 + this work, binary canvas-server-2)
1. HTTP parity: 180 of 180 identical (124 reads, 39 writes, 17 HTML). The cases include refused student writes.
2. courses_api_spec, 427 check-suite ids: external 427/0, rust 427/0. tabs_api_spec 30/30 in both modes. Rust mode only, check-suite ids: token_scoping, submissions_api (403), people, differentiation_tag_management, courses_original, account_admin_settings, sub_accounts/settings, analytics_2 (x2), gradebook_history, grade_override all 0 failures. gradebook_grade_detail failed 6 of 84 in the full run, but those 6 pass in both modes when run alone (cp5 had 7 flaky failures in this file too).
3. Served by Rust, courses_api_spec: 211 proxied at cp5, 143 now. Courses routes: 123 of 200 served. Moved to 0: log_api_asset_access (39), UserSearch (14), users params (6+1), destroy (5), observed_users (4), bulk_user_progress (4), permissions (3), update_settings (1). "course update complex field" went from 39 to 22.
4. Negative control: changing the search_term error message failed courses_api_spec.rb:3817 (got "BROKEN"). Reverted.

## Remaining fallbacks
- courses#show non-empty classic modules (93), /courses/:id/settings HTML (124), courses#create (36). The Gemini drafts exist but are unverified.
- course update complex field (22), group_weighting recompute (4), syllabus_versions (7), CourseProgress missing evaluation (3). These need score recompute or version rows.

## Shared code
None. The table_tests passed. Commit: 4e62a9abaa3.
