# Wave 16: i18n-tail2 (slot 5)

Follow-up to `w16-i18n-tail`: applies Rails' same-second void-session rule everywhere (with the `files_toggle_spec` race fixed), enables RTL shell rendering (`ar`/`he`), ports locale date/time formats, section dates, profile access tokens, fresh course home `"course files"` root folder creation, localized/gated pronouns and `effective_locale` on user APIs/pages, and opts in **114 page handlers** across **64 files** (`132` `Ctx::localized` sites across `224` `page::render` sites on HEAD) for non-English + RTL locales. Gate script: `rust/scripts/i18n-tail2/diff.py <slot> [--rails-only|--base] [case-prefix ...]`.

## Commits

1. `38223cd97e6` — `selenium: avoid same-second logout race in files_toggle`
   - Travel `Timecop.travel(2.seconds.ago)` around logout and wait on `#login_form` in `spec/selenium/files_v2/files_toggle_spec.rb` (the only Ruby edit).
   - Gate: `files_toggle_spec.rb` 5/5 (30/30 examples, 0 failures) in both external and Rust modes.
2. `8b0ef202164` — `auth: void sessions refreshed in the logout's own second`
   - Removes the `same_second` exemption in `rust/crates/web/src/auth.rs`.
   - G1: `tail_diff.py 5 'voided*'` 17/17 identical (incl. `voided_same_second` 4/4, `voided_equal_second` 4/4).
   - G2: `files_toggle_spec` 30/30 both; `sign_in_page_spec` 11/11 both; `login_logout_spec` 10/11 both (identical line-105 in-process stub).
3. `79e61ca972c` — `i18n: locale dates, RTL shell, section dates, tokens`
   - Adds `i18n::strftime`, `date_format`, `date_string`, `time_string`, `datetime_string_event`, `datetime_string_verbose`, `rtl`, `direction`, `number_to_human_size`; RTL CSS bundles + `dir="rtl"` in `page/`; localized section start/end dates and profile access tokens.
   - G1: `diff.py 5 'section_dates_*' 'profile_tokens_*' 'rtl_*'` 37/37 identical; `tail_diff.py 5 'profile_*' 'section_*' 'login_*'` 42/42 identical; `english_pages` baseline 28/28 identical.
   - G2: `course_sections_spec` 19/19, `profile_spec` 51/51 check-suite (same 7 in-process stub failures, 2 pending), `sign_in_page_spec` 11/11 = 81/81 both.
   - G3: 476 `served="rust"`, 0 locale/section/profile/login fallbacks.
   - G4 (isolated `/scratch/cargo/w16-i18n-tail2-neg`): forcing `"en"` in `sections::friendly_datetime_html` broke `section_dates_es` 0/3; reverted and cleaned up.
4. `6ff994e0671` — `courses: ensure course files root folder on course home`
   - Calls `get_or_create_root_folder` for `"Course"` on fresh course home so `"course files"` appears in the dialog list.
   - G1: `course_home_fresh` 1/1 identical (HTML + `folders` table).
   - G2: `context_modules_teacher_homepage_spec` 13/13 both; G3: 168 `served="rust"`, 0 fallbacks.
5. `2714c412deb` — `i18n: opt in 17 page handlers for non-English locales` (Batch 4a)
   - 17 page handlers + `page/nav.rs` (`eportfolio_moderation`): `accessibility.rs`, `accounts/apps_page.rs`, `assignments/index_page.rs`, `dashboard/page_views.rs`, `discussions/{edit_page,group_edit,group_show}.rs`, `grading_config/pages.rs`, `inbox/page.rs`, `lti/finished.rs`, `migrations/{epub_exports,import_page}.rs`, `outcomes_rubrics/no_context.rs`, `pacing/index_page.rs`, `polls_ai/ai_experiences.rs`, `profile.rs`, `quizzes/index_page.rs`.
   - G1: `b4a_pages_*` (`en, es, en-GB, ca, de, ar`) 156/156 identical; `english_pages` baseline 28/28 identical.
   - G2: `all_courses_spec` 3/3, `grading_standards_spec` 9/9, `dashboard_teacher_spec` 16/16 = 28/28 both.
   - G3: Gate 1 152 `served="rust"` / 0 proxy; Gate 2 380 `served="rust"` / 0 proxy.
6. `9840890ccbc` — `i18n: localize pronouns and effective_locale on user routes` (Group 3b)
   - Localizes and feature-gates pronouns (`can_add_pronouns`) and `effective_locale` across user/profile APIs (`users/{profile_api,create,extra_actions}.rs`) and pages.
   - G1: `profile_pronouns_*` + `avatar_pronouns_*` 104/104 identical (HTML + JSON + `users` rows); `english_pages` baseline 28/28 identical.
   - G2: `profile_student_spec` 4/4 both; `admin_avatars_spec` 17/18 ext (CORS flake) & 18/18 rust.
   - G3: Gate 1 116 `served="rust"` / 0 proxy; Gate 2 144 `served="rust"` / 0 proxy.
7. `5d0bcf5718c` — `i18n: opt in 20 page handlers for non-English locales` (Batch 4b)
   - 20 page handlers across 23 files (`i18n.rs`, `page/{mod,layout}.rs`, `chrome.rs`, `discussions/pages.rs` unauth, `groups_collab/pages.rs` unauth, `context_pages.rs`, `registration/{public,plugins}.rs`, `calendar/feed.rs`, `sis_jobs/jobs_v1.rs`, `eportfolios/{user_index_html,submission_html}.rs`, `submissions/previews.rs` + `show_preview.html`, `files.rs`, `files/{user_files_html,show_html}.rs`, `migrations/exports_page.rs`, `pages/{html,group_html}.rs`, `courses/{html,self_enroll}.rs`).
   - G1: `b4b_pages_*` (`en, es, en-GB, ca, de, ar`) 180/180 identical; `english_pages` baseline 28/28 identical.
   - G2: `files_toggle_spec` 6/6, `self_enrollment_spec` 20/26 (same 6 pre-existing failures), `content_exports_spec` 3/3, `course_wiki_page_student_spec` 2/2, `people_spec` 75/75 ext / 73/75 + 2/2 rerun rust, `eportfolios_spec` 16/16.
   - G3: Gate 1 180/180 `served="rust"` / 0 proxy; Gate 2 701 `served="rust"` / 0 proxy.
8. `0c7fad30eaf` — `i18n: opt in 39 page handlers for non-English locales` (Batch 4c)
   - 39 page handlers across 9 files (`accounts/brand_configs.rs`, `accounts/pages.rs`, `gradebook/pages.rs`, `gradebook/uploads.rs`, `outcomes_rubrics/html.rs`, `calendar/pages.rs`, `users/pages.rs`, `discussions/pages.rs`, `groups_collab/pages.rs`).
   - G1: `b4c_pages_*` (`en, es, en-GB, ca, de, ar`) 240/240 identical; `english_pages` baseline 28/28 identical.
   - G2: `admin_sub_accounts_spec`, `gradebook_history_spec`, `outcome_student_spec`, `calendar2_agenda_spec`, `discussions_index_page_student_v2_spec`, `groups_navigation_spec` — 45/48 both (same 3 pre-existing `outcome_student_spec` failures).
   - G3: Gate 1 235/240 `served="rust"` (5 intentional `groups#show` non-English welcome/stream fallbacks); Gate 2 956 `served="rust"` / 0 proxy.
9. `892a79bf725` — `i18n: opt in 18 page handlers for non-English locales` (Batch 4d)
   - 18 page handlers across 11 files (`accounts/rate_limiting.rs`, `release_notes.rs`, `sis_jobs/jobs_v2.rs`, `context_pages/undelete.rs`, `migrations/user_exports_page.rs`, `grading_content.rs`, `info.rs`, `enrollments/terms.rs`, `courses/extra_actions.rs`, `modules/item_tail.rs`, `modules/html_views.rs`).
   - G1: `b4d_pages_*` (`en, es, en-GB, ca, de, ar`) 114/114 identical; `english_pages` baseline 28/28 identical.
   - G2: `account_admin_terms_spec`, `course_statistics_spec`, `context_modules_progressions_spec`, `course_copy_spec` — 39/39 both.
   - G3: Gate 1 115 `served="rust"` / 0 proxy; Gate 2 404 `served="rust"` / 2 unrelated `files/...` 400 proxy.
10. `3f907828599` — `i18n: opt in 16 page handlers for non-English locales` (Batch 4e)
    - 16 page handlers across 11 files (`i18n.rs` `mt`/`wrap_html_first`, `page/nav.rs` plugin tab translation on `/groups/`, `page/layout.rs` bundle deduplication, `users/w16_routes.rs`, `auth/oauth2.rs`, `auth/login.rs`, `auth/login_pages.rs`, `files/media_objects.rs`, `groups_collab/collab_conf_html.rs`, `eportfolios/show_html.rs`, `courses/home_html.rs`).
    - G1: `b4e_pages_*` (`en, es, en-GB, ca, de, ar`) 114/114 identical; `english_pages` baseline 28/28 identical.
    - G2: `all_courses_spec`, `conference_spec`, `eportfolios_spec`, `oauth_spec` — 36/36 ext, 35/36 + 1/1 rerun (`oauth_spec.rb:115`) = 36/36 rust.
    - G3: Gate 1 115 `served="rust"` / 0 proxy; Gate 2 279 `served="rust"` / 2 unrelated `/courses/:id` proxy.
11. `0a64c3d6490` — `i18n: opt in course home, k5 homeroom, and usage pages` (Batch 4f)
    - 4 page handlers across 3 files: `courses/home_html.rs::course_show_page` (`GET /courses/:id` feed, wiki, assignments, `modules_v2`, unauthorized 401), `k5_subject.rs::course_show_k5_homeroom`, and `context_pages/extra.rs` (`group_roster_user_page`, `course_usage_html`, `group_usage_html`).
    - G1: `b4f_pages_*` (`en, es, en-GB, ca, de, ar`) 84/84 identical; `english_pages` baseline 28/28 identical.
    - G2: `courses_spec`, `context_modules_teacher_homepage_spec` — 24/24 external, 24/24 rust.
    - G3: Gate 1 84/84 `served="rust"` / 0 proxy; Gate 2 270 `served="rust"` / 0 proxy.

## Shared i18n and page fixes learned along the way
- `i18n::mt` mirrors Rails' `mt` markdown helper (`**bold**`, `*em*`, `[label](url)`, `  \n` -> `<br />`, `\*` -> `*`, `\"` -> `&amp;quot;`, paragraph wrapping); `i18n::wrap_html_first` handles single-wrapper `*...*` translations without double-escaping existing HTML tags.
- Rails `_html`-suffixed i18n keys (e.g. `editor.switch_editor_html`) are `html_safe` and do not escape `'` (matters for Catalan `Editor d'HTML`).
- `ActionController::RoutingError` (`not_found`, e.g. `media_objects#immersive_view` 404) is rescued outside `around_action :set_locale` and always renders in English, whereas `ActiveRecord::RecordNotFound` (e.g. `release_notes` 404) is rescued inside `set_locale` and renders in the user's locale. Both rescue 404s omit `<link rel="preload" ... translations/...json>` and emit `SENTRY_BOOT_MESSAGE`.
- `page/nav.rs` translates plugin-named `conferences` tabs (`BigBlueButton`, `Wimba`) on both `/courses/` and `/groups/`.
- `page/layout.rs` preserves `deferred_js_bundles` before `js_bundles` (needed by `profile`) while switching to `js_bundles`-first deduplication when a bundle appears in both (needed by `eportfolios`).

## What's left and why

Every remaining non-English fallback falls into one of five buckets:

1. **Large legacy ERB / minijinja templates** (hundreds of inline strings, date/grade/rubric partials, and complex pluralization):
   - `accounts/settings_page.rs` (3,381 lines)
   - `assignments/pages.rs` (13 renders, 6,402 lines), `assignments/web_actions.rs` (1,430 lines)
   - `auth/auth_providers_page.rs` (1,183 lines)
   - `courses/settings_html.rs` (2,717 lines)
   - `gradebook/grade_summary.rs` (3,022 lines)
   - `modules/html_views.rs::index_page` & `lock_explanation_page` (classic modules HTML; `progressions_page` and `show_page` are opted in)
   - `outcomes_rubrics/outcomes_html_extra.rs` (1,624 lines), `outcomes_rubrics/rubrics_upload_tail.rs` (468 lines), and legacy non-enhanced rubrics in `outcomes_rubrics/html.rs`
   - `quizzes/{edit_page,extra_pages,history_page,question_banks,show_page,tail_pages,take_page}.rs` (7 files, ~14k lines; `quizzes/index_page.rs` is opted in)
   - `speedgrader/page.rs` (4 large minijinja templates, 1,407 lines)
   - `submissions/show.rs` (2,334 lines; `submissions/previews.rs` is opted in)
2. **`I18nTimeZone` / English-only `timezones.json` dropdowns** (Rails renders translated timezone option labels from `i18n_timezones`):
   - `courses/roster_user.rs`, `registration.rs`, `users/show_page.rs`
3. **LTI launch iframe form pages** (share `render_launch_iframe_html` in `lti/launches.rs`, which had 99 lines of concurrent HEAD edits):
   - `lti/launches.rs`, `lti/launches/eula.rs`, `lti/launches/report_review.rs`, `modules/html_views/tool_item.rs`, `assignments/pages/tool_page.rs`
4. **Dumped English HTML fixtures or custom bare-HTML builders**:
   - `accounts/brand_configs.rs::preview_page`
   - `accounts/pages.rs::{permissions_page,theme_editor_page,reports_tab_page}` (7 other handlers in `accounts/pages.rs` are opted in)
   - `auth/login_pages.rs` `new_login_ui` bare HTML builder
   - `info.rs` 422 `error_form` template (404 / health / other pages are opted in)
5. **Heavy sub-renderers guarded in otherwise-localized pages, plus newly added HEAD files**:
   - `courses/home_html.rs::course_show_page` guards classic modules, syllabus, non-empty stream, teacher todo/coming-up, conferences, public license, invitations, and non-empty recent feedback when `locale != "en"`.
   - `k5_subject.rs::course_show_k5_subject` embeds classic modules HTML (guarded for `locale != "en"`; `course_show_k5_homeroom` is opted in).
   - `groups_collab/pages.rs::group_show_page` guards welcome/stream items when `locale != "en"`.
   - Files added on `HEAD` after this worktree's base: `accounts/accounts_extra.rs`, `courses/w16_b2.rs`, `users/w16_b2.rs`.
