# Wave 11: courses (slot 9)

Moved ~173 cp10 proxied requests across 5 landed commits (4 route commits + 1 backwards-compatible shared-layer commit); 1 more verified target (10 reqs) archived due to `page/{mod,layout}.rs` contention.

## Landed commits & cp10 counts
1. `dab3d031826` — `courses: port home dynamic sidebar & quizzes_next` (43 reqs: student dynamic sidebar 25, `registration_success` 8, `modules quizzes_next` 10).
2. `9e28b4bffb4` — `courses: port copy POST, unenroll/conclude, test student` (30 reqs: `copy_course` POST 8, `unenroll`/`conclude`/`unconclude_user` 13, Test Student creation 9; fixed `StudentViewEnrollment` role to `"StudentEnrollment"`).
3. `a16d88f1f58` — `courses: port home views, V2 student, observer & locale` (59 reqs: non-feed syllabus/assignments views 17, modules V2 student 9, observer 7, tag converter 3, trailing `/courses/:id/` & `/courses/:id/users/` 7, `course locale` `"en"` + any-locale `/settings` + `writes.rs` `"en"` 16).
4. `81cc1657763` (shared) + `f44d2b18ddf` — `serializers: course_json a11y, quota, gp, syllabus, gid` + `courses: enable new course_json includes & SIS filters` (41 reqs: `courses_api`/`courses_for_user` unported includes 24, `syllabus_versions` 7, `grading_periods` 4, `by_subaccounts`/`by_teachers` SIS/`bad_id` 5, `global_id` 1, plus `no_avatar_fallback` & `accounts_rows` `workflow_state <> 'deleted'` fix).

## Gates (1, 2, 3, 4)
- **Commit 1 (`dab3d031826`)**: G1 `w11-home` 11/11; G2 `courses_spec` 11/11 both, `courses_original_spec` 27/27 ext vs 27/1 rust (known Chrome `fixDialogButtons` flake `:149`, rerun 1/1); G3 19 `served="rust"`.
- **Commit 2 (`9e28b4bffb4`)**: G1 `w11-copy-post` 4/4, `w11-unenroll` 6/6, `student_view_student` 2/2; G2 `course_copy` (9) + `student_view_toggle` (7) + `people_settings` (20) = 36/36 both modes; G3 66 `served="rust"` (0 test-student fallbacks).
- **Commit 3 (`a16d88f1f58`)**: G1 `w11-home-views` 9/9, `w11-locale` 9/9; G2 `courses_original` (26) + `assignments_index_assign_to` (20) + `course_settings:411` (1) + `course_modules2_student` (10) = 57/57 rust (ext baselines 0 fail); G3 33+43 `served="rust"`.
- **Commits 4+5 (`81cc1657763` + `f44d2b18ddf`)**: G1 `w11-courses-api` 12/12; G2 `accounts_api` + `courses_api` 16/16 both modes (46s ext, 31s rust); G3 16 `served="rust"`, 1 intentional `"is"` locale proxy.
- **Gate 4 (negative control)**: Flipped `enable_alerts = false` in `settings_html.rs`, rebuilt, ran `rcs/alerts_spec.rb[1:2:1:1]` in rust mode -> FAILED (`Failure/Error: f("#tab-alerts").click`, 1 example, 1 failure); reverted cleanly.

## Archived leftover & remaining fallbacks
- **Archived** (`/scratch/wave11-leftovers/courses/enable-alerts/`): `courses#settings enable_alerts` (10 reqs) + `Page.{raw_env_keys,flash_now}` patch (`patch_page.py`) — passed G1 (`w11-alerts` 7/7), G2 (`alerts_spec` 22/22 rust vs 22/1 ext), G3 (20/20 `served="rust"`), G4; held back due to `page/{mod,layout}.rs` contention (`deferred_js_bundles` in queue). Also unlocks `?for_reload=1` (2 reqs).
- **Remaining fallbacks**: `context#roster_user` HTML (15), `context#roster` group HTML (12, waited on `GroupShell`), `course update complex field` non-locale fields (~11), `manageable_courses` verbose datetime (8), `courses#destroy` with enrollments (5), non-`en` localized responses.

## Cost
| Wall-clock (UTC) | Rust LOC added (`crates/`) | Shared-layer commits | Blockers / slowdowns |
|---|---|---|---|
| `08:53Z` – `11:19Z` | `+2,059 / -140` | `81cc1657763` (`serializer_course_rows.rs`, `serializers/src/{lib,course}.rs`) | Shared `commit.lock` contention (~35m on Commit 2); `page/{mod,layout}.rs` contention across slots; transient Postgres restart at `10:27Z`; 4.5m RSpec TRUNCATE avoided via `clean_db.rb` |
