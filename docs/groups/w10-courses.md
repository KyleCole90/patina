# Wave 10: courses (slot 9)

Moved 125 cp9 proxied requests across 6 landed commits,
plus 76 additional Gate 1/2-verified requests archived in
`/scratch/wave10-leftovers/courses/`.

## Targets done (commits & cp9 request counts)
1. `5298dfcded9` — `serializers: course_json column includes & safe syllabus` (14 reqs; shared layer, backwards-compatible): added 6 column includes (`conclude_at`, `allow_wiki_comments`, `allow_student_forum_attachments`, `open_enrollment`, `self_enrollment`, `restrict_enrollments_to_course_dates`) and switched `syllabus_body` to `crate::assignment::api_user_content`.
2. `aea0d66c14b` — `courses: port POST /api/v1/accounts/:id/courses` (36 reqs): sub-accounts, SIS reactivation, template copy migration, `enroll_me`, `offer`, K-5 homeroom sync, post policies, default assignment group, and `auditor_course_records`.
3. `00946cd8b17` — `courses: port copy HTML page and student_view toggle` (26 reqs): `GET /courses/:id/copy` (InstUI + classic forms, export warnings, New Quizzes ENV, 16 reqs) and `POST`/`DELETE /courses/:id/student_view` (`_method=post`/`delete`, masquerade session cookie, 10 reqs).
4. `160a27a2159` — `courses: port complex update fields and web form update` (45 reqs): shared `run_course_update` for API + HTML web form (`POST /courses/:id` 302 + flash), `self_enrollment` + code generation, `is_public`/`is_public_to_auth_users` + `touch_course_public_content`, `course_visibility`/`custom_course_visibility`, `friendly_name` (`settings[:alt_name]`), `career_learning_library_only`, `horizon_course`, `homeroom_course`/`enable_course_paces` checks.
5. `1d03ed0adb6` — `courses: port blueprint and concluded course roster HTML` (4 reqs): `context#roster` blueprint courses (`manage_students` false, Student/Observer non-addable) and date-restricted non-concluded courses.
6. `bb341301d38` — `courses: fix storage_quota_mb decimal megabytes in settings`: fixed `settings_html.rs` dividing by `1_048_576` instead of Rails' `1.decimal_megabytes` (`1_000_000`, default `500_000_000`), caught by Gate 2 on `courses_original_spec.rb:149`.

## Gate results
- **`w10-create` (`aea0d66c14b`)**: Gate 1 `w10-create/http_diff.sh` 13/13 identical (incl. refused teacher/student/outsider/unauth). Gate 2: `courses_api_spec.rb:1228` (17/17 check-suite), `new_course_search_spec.rb` (15/15), `new_course_copy_spec.rb` (8/8 check-suite), `k5_dashboard_admin_spec.rb` (10/10) — identical external vs rust. Gate 3: `served="rust"` on all create calls.
- **`w10-copy` + `w10-student-view`**: Gate 1 `w10-copy/http_diff.sh` 8/8 identical, `w10-student-view/http_diff.sh` 6/6 identical. Gate 2: `course_copy_spec.rb` 9/9 both modes (Gate 3: 7/9 `GET /copy` `served="rust"`, 2 `page-shell` fallbacks); `student_view_toggle_spec.rb` 7/7 both modes (Gate 3: repeat/leave `served="rust"`; first-time Test Student creation falls back unless leftover #1 below is applied).
- **`w10-update` + `settings_html.rs` quota fix**: Gate 1 `w10-update/http_diff.sh` 11/11 identical (`served="rust"` on all API + HTML form updates; non-API JSON cleanly falls back). Gate 2: `courses_api_spec.rb:1656` (54 examples, identical 3 pre-existing failures in both modes), `course_settings_spec.rb` (58 examples, all update cases pass; 2 Chrome `fixDialogButtons` flakes in both modes + 1 Selenium stale-click retry + 1 unrelated link_validator), `courses_original_spec.rb:149` 1/1 both modes after quota fix. Gate 3: 43 `served="rust"` (`PUT`/`POST` updates).
- **`w10-roster`**: Gate 1 `w10-roster/http_diff.sh` 8/8 identical (`served="rust"` on blueprint & date-restricted courses; concluded courses keep fallback). Gate 2: `people_settings_spec.rb` 20/20 both modes (19/20 `GET /users` `served="rust"`), `blueprint_setting_spec.rb` 7/7 rust vs 7/1 external (`GET /users` `served="rust"`).

## Verified leftovers in `/scratch/wave10-leftovers/courses/`
1. **`copy-post-unenroll-sv/` (21+ reqs, ready to apply after `w10-copy`/`w10-student-view` lands)**: `POST /courses/:id/copy` (8 reqs; Gate 1 4/4, Gate 2 `course_copy_spec.rb` 9/9, Gate 3 5/8 `served="rust"`), `DELETE/POST unenroll_user/conclude_user/unconclude_user` (13 reqs; Gate 1 6/6, Gate 2 `people_settings_spec.rb` 20/20, Gate 3 `served="rust"`), and Test Student creation in `student_view`.
2. **`home-show/` (45 reqs, blocked on K-5 slot 1's uncommitted `home_html.rs`)**: `courses#show` dynamic student sidebar (25 reqs), `registration_success` param (10 reqs), and `modules quizzes_next` ENV (10 reqs). Gate 1 `w10-home/http_diff.sh` 11/11 identical (`served="rust"`).
3. **`enable-alerts/` (10 reqs, blocked on `page/layout.rs` `stringify_ids`)**: `courses#settings enable_alerts`. Gate 2 `alerts_spec.rb` 11/11 both modes (5/5 `served="rust"`); Gate 1 5/7 identical (2/7 differ only on string vs int IDs in `ENV.ALERTS.data`, needing `Page.raw_env`).

## Remaining & blocked targets (cp9)
- `courses#show non-feed home view` (17): syllabus/assignments/announcements views (`assignments/pages.rs` already has syllabus template).
- `context#roster group HTML view` (12) + `group user_services` (2): blocked on `GroupShell` (slot 14 `files-smalls`).
- `courses#show modules student progression` (9), `context#roster_user` (8), `courses#show observer enrollment` (7), `course_json syllabus_versions` (7) / `grading_periods` (4), `courses#destroy` with enrollments (5), `course update invalidate enrollment states` (kept as fallback — synchronous state recalculation in test mode), and smaller long-tail items (<4 reqs each).

## Security
- Every Gate 1 parity script tests refused users (student/outsider/unauthenticated).
- `courses#create` checks `create_courses` on target account + `manage_storage_quotas` / `manage_sis` / `manage_courses_admin` before setting restricted fields.
- `courses#update` preserves `prevent_course_availability_editing_by_teachers`, `manage_storage_quotas`, and `horizon` account/flag checks; HTML unauthorized requests fall back to Rails' 401/302 flow.
- `courses#copy` authorizes both course `read_as_admin` and target/manually-created-courses account `create_courses`; `student_view` checks `use_student_view` and sanitizes `Referer` via `clean_return_to` + `crate::redirect::found`.
- Blueprint `context#roster` disables `manage_students` and Student/Observer enrollment addition; concluded courses fall back rather than widen access.

## Cost
| Item | Value |
|---|---|
| Wall-clock (UTC) | `19:35Z` – `22:57Z` (incl. commit-lock drain) |
| Rust lines added (6 commits) | ~2,979 insertions / 161 deletions across 9 Rust files + 4 Gate 1 suites |
| Shared-layer commits | `5298dfcded9` (`serializers/src/course.rs`, backwards-compatible) |
| Blockers / slowdowns | `home_html.rs` dirty (K-5 slot 1), `page/` dirty (`enable_alerts` integer IDs), `GroupShell` (slot 14), heavy `commit.lock` queue (~35–43 commits, ~4–7m each) |
