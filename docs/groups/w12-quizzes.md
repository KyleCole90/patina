# Wave 12 — quizzes (slot 12)

| Start UTC | End UTC | Commits | Rankings |
|---|---|---|---|
| `2026-11-27T15:20Z` | `2026-11-29T07:11Z` | 59 (pass 2 adds 8, pass 3 adds 5; 7 shared) | `rust/oracle/checkpoints/cp11-ids/` |

Scope: every fallback reason and unregistered route in `routes/quizzes*` from the cp11
rankings, largest first, then the tail. Each commit passed its gates before landing.

## Commits and the cp11 requests they moved

| Commit | What | cp11 reqs |
|---|---|---|
| `ff74c7097c0` | submissions: quiz completion grade save (shared, `submissions_grading.rs`) | (with next) |
| `da211ac612b` | web quiz submit `POST /courses/:id/quizzes/:id/submissions` | 26 |
| `f3aa2fd8883` | take access-code quizzes | 17 |
| `c28bdccab87` | date-only API quiz dates | 3 |
| `394c5e15941` | previews (take/show/backup/submit `?preview`), module items, score updates, retake, blueprint, jsonapi, not-visible, edit with submissions | ~60 |
| `51295db49b6` | results for fill-in-blanks and file upload, API complete | 9 |
| `4be94672052` | module prerequisite locks (show lock info, API create 400) | 2 |
| `3b88f039f31` | quiz statistics aggregate (student + item analysis) | 10 |
| `b84acb18783` | edit page Sync to SIS option | 8 |
| `97ecce2f8a8` | edit blueprint-locked quizzes | 7 |
| `01cb903d078` | access code form (GET + POST) | 6 |
| `fa6eda2d0ab` | show `?preview=1` results | 4 |
| `047cf04aba7` | classic update of graded quiz dates | 4 |
| `ccf1c50940a` | regraded show and results | 3 |
| `525ea468a9a` | outstanding submissions `grade_by_ids` | 2 |
| `3c58d9d8a10` | show not-visible notice, unauthorized edit | 7 |
| `4ad940bec62` | history `mark_read`, unpublished take denied | 2 |
| `7b8907fadbd` | API module locks; HTML descriptions on create/update | 4 |
| `9e01aa571b9` | `quizzes#new` with dates; events with no `started_at` | 3 |
| `d4bd3464fa2` | API retry an attempt | 1 |
| `e00ce5f6459` | API preview create | 1 |
| `9e38db96e7e` | show blueprint-locked quizzes | 6 |
| `7ec411315e9` | API publish with questions | 1 |
| `65f058d9831` | edit with question bank groups | 1 |
| `ac2f02e1bdf` | logged-out backup (401) | 2 |
| `b153a127eba` | web destroy with a linked assignment | 3 |
| `0793c224a6b` | show with module overrides (teacher dates table) | 3 |
| `337fd398d09` | index with New Quizzes | 2 |
| `943289cd623` | question update with `regrade_option` | 1 |
| `d855eca4802` | classic update with `quiz[assignment_overrides]` | 2 |
| `9a2c281b440` | question list `api_user_content` rewrite | 6 |
| `5cd0dc9dd55` | SIS due-date check on override saves | 2 (sweep) |
| `389e77fbb45` | `managed_quiz_data` (unregistered) | 2 |
| `5b4700da8a5` | `question_banks#update` with alignments | 3 |
| `fdbcf5834a2` | page: `Page.legacy_math`, `Page.user_current_context` (shared) | (with next) |
| `c196fdc457e` | user bookmarked banks page; bank 401 pages | 4 |
| `8c08e37fc81` | version times as TimeWithZone (events for earlier attempts) | 2 |
| `73a9b2d4e5a` | course/user links in question HTML | 2 (sweep, non-file part) |
| `3c41e0b9478` | `formatted_answer` for non-numeric input | 1 |
| `2c444b3144a` | student differentiation-tag override dates | 1 |
| `b14033efd38` | edit past `QUIZ_QUESTIONS_DETAIL_LIMIT` (teasers) | 2 |
| `0a636d7372d` | quizzes in unpublished modules | (part of 1) |
| `e44e46e3646` | file links in API quiz descriptions | 2 |
| `2415b8ad48f` | edit fill-in-multiple-blanks questions | 1 |
| `eb812e2a3b0` | `submission_users/message` (unregistered) | 2 |
| `77dbf40782d` | edit page `prefetch_assignment_external_tools` | 0 (fidelity gap) |
| `911a4b042b6` | web: `remote_ip` like Rails `request.remote_ip` (shared) | (with next) |
| `e3870d7cad4` | take POST with `ip_filter` | 1 |
| `9da2e193c5a` | modules: `gated_tag_locks_including_pending` (shared) | (with next) |
| `b9baceb25eb` | quizzes in modules waiting on `unlock_at` | 1 |
| `141fe97cab5` | serializers: `online_quiz` submission status (shared) | 1 |
| `151a8c77245` | user-content: youtube overlay only for native apps (shared) | 2 |
| `e547f50a567` | abort a generated quiz report (`destroy_permanently_plus`) | 1 |
| `4b9aeadc5df` | file links on question update | 1 |
| `ab44579b3e4` | assignments: `create_quizzes2_assignment`, jsonb `settings` in version yaml (shared) | (with next) |
| `192cdbf8ac4` | migrations: `quizzes2_build_assignment`, `migrated_quiz`/`migrated_assignment` includes (shared) | 2 |
| `b184081f528` | files: `clone_attachment_into` (`Attachment#clone_for`, shared) | (with next) |
| `4be44a3d6ce` | file links on question create (`translate_links`) | 1 |
| `9a09e0621ac` | edit calculated, multiple dropdowns, missing word questions | 1 |

## Gates

Each commit's LOG entry (`/scratch/wave12-leftovers/quizzes/LOG.md`, archived) records its
four gates. In short:

- **Gate 1, twin diffs.** `rust/scripts/quizzes/w12/*_diff.py` seed Rails twins and compare
  replies and the rows each request writes, byte for byte after id/time normalization. Every
  commit's own diff ended identical, and the older diffs it could affect were rerun.
- **Gate 2, specs in rust mode.** The spec files behind each reason ran with `--only rust`.
  Every failure left matched external mode or a known non-blocker: RCE-api JS errors
  (`quizzes_question_creation_spec` 19/19, `quizzes_create_quiz_teacher_spec` 4), in-process
  stubs (`quizzes_api_spec` 4, `quiz_questions_api_spec` :51, `quiz_statistics_api_spec` :88,
  `quiz_submission_questions_api_spec` :188/:642), lockdown browser
  (`quiz_submissions_api_spec` 2), `quizzes_log_auditing_spec` :103 (flaky).
- **Gate 3, `served="rust"`.** Counted in `docker logs canvas-rust-test-server-12` for each
  target. The final sweep at `77dbf40782d` ran the 48 cp11 spec files behind every quiz
  reason in rust mode: 6250 requests served by Rust, 28 proxied. All the quiz-area proxies left
  are the blockers below (lockdown browser 3, question file links 2, take `ip_filter` 1, report
  abort 1, module waiting on `unlock_at` 1), plus `quizzes2_build_assignment` (2, migrations
  area) and the submission serializer's `online_quiz` status (1, grading area). The other 15
  belong to other areas. The first sweep at `d855eca4802` had proxied 52.
- **Gate 4, negative controls.** A `NEG=1` mode, or the pre-fix diff, failed the gate for each
  port (for example `managed_diff`, `bank_align_diff`, `upd_ovs_diff`, `anon_backup_diff`).

## Shared code changed

- Pass 3: `db/assignment_versions.rs` (jsonb `settings` now versioned instead of falling
  back), `db/assignments_store.rs` and `assignments/api_crud.rs` (new
  `prepare/create_quizzes2_assignment`, `assignment_api_json`, group lookup),
  `migrations/content_exports.rs` (the quizzes2 path and includes; other export types
  unchanged), `db/files_store.rs` (new `clone_attachment_into`).

- `page/mod.rs`, `page/layout.rs` (`fdbcf5834a2`): `Page.legacy_math` and
  `Page.user_current_context`, both off by default.
- `assignments/date_details.rs`, `assignments/overrides.rs`, `assignments.rs`,
  `db/assignments_store.rs` (`d855eca4802`, `5cd0dc9dd55`, `b153a127eba`): the
  `prepare_quiz_override_batch` / `apply_quiz_override_batch` facade, `QuizOverrideBatch::sis_due_dates_ok`,
  RFC 2822 override dates, `stamp_override_versions`, `assignment_has_links_besides_quiz`,
  `assignment_has_blank_due_override`, and `all_day_interpretation` made `pub(crate)`. Existing
  callers behave as before.
- `submissions_grading.rs` (`ff74c7097c0`): quiz completion grade save.

## Blockers left

Pass 2 ported take `ip_filter`, the `unlock_at` module, `online_quiz` status, the youtube
overlay, report abort, and file links on question update. Pass 3 ported
`quizzes2_build_assignment`, file links on question create, and the edit page's calculated,
dropdown and missing word questions. Left:

- **Lockdown browser** (3). The plugin isn't in the test setup.
- **Alignment order in `question_banks#update`**: the `has_many` read has no ORDER BY, so in
  Rails too the order depends on heap order. Rust uses the same query shape.

Still falling back by design, outside cp11 traffic: `quizzes2_build_assignment` with a quiz
LTI tool, SIS grade export, `failed_assignment_id`, grading periods or a non-UTC course;
`translate_links` for user files, media attachments, course file paths, inst-fs files, and a
non-text-only update that would create a new assessment question.

## Known gaps, not cp11 traffic

- Edit page markup outside the questions tab: ERB comments (`<!-- OQAAT -->` and others),
  `value=""` on the show/hide correct-answer date inputs.
- display_question/display_answer attribute style: `style='display:none;'` quoting, blank
  interpolation spaces, and `&#39;` in titles. Cosmetic.
- Matching answers lack `matching_answer_title` on the edit page.
- The shared layout template HTML-escapes `/` in crumb hrefs (`&#x2f;`) on every Rust page.
  Owned by layout.
- `GET /courses/:id/quizzes/:id/fonts/KaTeX_Main-Regular.woff2` (1, unregistered) is a
  relative font URL resolved against the quiz path. Rails answers it with a routing 404.
