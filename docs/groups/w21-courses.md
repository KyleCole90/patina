# w21 courses

Wave 21 owner of `routes/courses*` and `routes/enrollments*` (sections and
terms live in `routes/enrollments/`). Slot 9.

| | before (`be5a2440620`) | after (`d0ce1e07f9f`) | delta |
|---|---:|---:|---:|
| `Fallback(` in `routes/courses*` | 373 | 281 | -92 |
| `Fallback(` in `routes/enrollments*` | 55 | 26 | -29 |
| Total `Fallback(` in area | 428 | 307 | -121 |
| Unregistered Rails routes in area (`route-coverage.tsv`) | 7 | 0 | -7 |
| `cp20-rust` proxied in area | 0 | 0 | 0 |
| `cp20-proxied` hits in area | 3 | 0 | -3 |

## Landed commits

- `cb175e328df` — `db: add w21 courses and enrollments query helpers`
  - Auto-partitioning for `auditor_course_records`, optional viewer on
    `course_active_quizzes_opt`, `roster_user` section queries, offline web
    export and Horizon validation queries, `section_users_page`,
    `passback_status`, and `ensure_default_term_id`.
- `5e7ef24d942` — `page: include site_admin in course current_user_is_admin`
  - Includes `Account.site_admin` in `is_admin` on course shells to match
    `Course#account_membership_allows` (fixes `ENV.current_user_is_admin` for
    site admins viewing `context#roster_user`).
- `827dc58ef27` — `courses: close cp20 hits, 6 missing routes, and fallbacks`
  - Closed all area `cp20-proxied` hits: `roster_user` for account admin and
    site admin viewers (2 hits) and `courses#show` non-HTML format suffix on
    missing course (1 hit; shared 404 page formats closed in `581818940c2`).
  - Registered and ported 6 unregistered Rails routes:
    `POST /courses/:course_id/start_offline_web_export`,
    `POST /courses/:course_id/translate`,
    `POST /courses/:course_id/translate/feedback`,
    `POST /courses/:course_id/translate/paragraph`,
    `POST /courses/:course_id/canvas_career_conversion`, and
    `POST /courses/:course_id/canvas_career_reversion`.
  - Closed 44 `Fallback(` sites across course events from unexpected states
    (`offer`/`claim`/`unconclude`/`conclude` with `halted_because`, enrollment
    state recalculation, and audit records), `courses#locks` logged out,
    `courses#limit_user` HTML, `courses#permissions` built-in policy rights,
    `courses#show` `teacher_limit`, `move_enrollment`, `update_nav`,
    `settings`, `settings_html`, `self_enroll`, and `copy_course`.
- `97411339c5d` — `enrollments: add sections#users and close fallback sites`
  - Registered and ported the remaining unregistered area route:
    `GET /api/v1/sections/:id/users` (section-scoped `UserSearch` omitting
    SIS/login/email fields and search columns to match `CourseSection` rights).
  - Implemented `sections#show` `include[]=passback_status`, `RawRequest`
    validation on section/user `enrollments#index`, `override_sis_stickiness`
    on stuck terms, `ensure_default_term_id`, non-hash term overrides,
    non-numeric `account_id` on terms HTML, subaccount redirects, and
    `current_state` `StaleObjectError` retries.
- `3d6d60b9373` — `courses: sweep 48 more fallback sites across routes`
  - `courses/settings.rs` (19 -> 4): `default_discussion_settings`,
    `home_page_announcement_limit` ActiveRecord integer cast,
    `homeroom_course_id` Switchman FK cast, no-op `update_settings` skip,
    `engine_selected` merge, shared `decode_settings_yaml`, and Ruby-faithful
    `bool_setting`/`str_setting`/`resolve_inherited_*`/`param_to_bool`.
  - `courses/writes.rs` (78 -> 62): `grading_standard_title` and root
    `time_zone` fallback on web JSON, deduplicated `precheck_web_course_json`,
    duplicate `sis_source_id` validation error, non-scalar
    `default_wiki_editing_roles`, `update_nav` full tab hash / missing `id`
    skipping / non-object `NoMethodError`, and `invite_uninvited_students`
    row-missing guards.
  - `courses/w16_b2.rs`, `fuc_tail.rs`, `misc.rs`, `self_enroll.rs`,
    `w16_b2_more.rs`, `w16_routes.rs`, `invitation.rs`, `roster_user.rs`, and
    `courses.rs`: YouTube scan/conversion YAML results,
    `sections_hidden_on_roster_page?`, `self_enrollments#new` `just_created`,
    already-concluded `self_unenrollment`, `effective_due_dates` id overflow,
    `locks` non-string assets, and unreachable row-missing guards.
- `d0ce1e07f9f` — `enrollments: close 7 more fallback sites`
  - `pairings#destroy` without `created_by_id` returns 204 without writing;
    `last_attended` non-string `date` raises `TypeError`; replaced 5
    unreachable `enrollment row` / `section row` guards with `NOT_FOUND`.
- Gate kit & report commit: `rust/docs/groups/w21-courses.md` and
  `rust/scripts/w21-courses/{run.sh,gate2.sh,seed.rb,diff.py,cases.py,compare_gate2.py}`.

## Gates

- **Gate 1 (`SLOT=9 rust/scripts/w21-courses/run.sh`, HTTP + full DB row diff)**:
  - Initial 12 sets (`all`, 154 cases): 141/154 strict byte-for-byte identical;
    154/154 semantic HTTP + DB parity (`show_format` 7/7, `locks` 8/8,
    `translation` 30/30, `horizon` 12/12, `sections_users` 17/17,
    `offline_export` 8/8, `course_events` 13/13, `courses_misc` 16/16,
    `enrollments_sweep` 11/11, `batch5` 14/14, `limit_user` 5/5,
    `roster_user` 13/13 with only 4 single-space `<div> <a` vs `<div><a` HTML
    diffs and 2 `PASSWORD_POLICIES` JSON key-order diffs).
  - Wave C+D set (`wave_c`, 15 cases): 10/15 strict identical; remaining 5
    have 0 semantic/body diffs (2 pre-existing `courses.settings` `NULL` vs
    `'--- {}\n'` on column-only update, 1 pre-existing `cache_buster` header on
    non-XHR `update_nav` JSON, 2 expected `ErrorReport` proxy-header diffs on
    500 cases).
- **Gate 2 (`SLOT=9 rust/scripts/w21-courses/gate2.sh`, external vs rust, 0 regressions)**:

  | Spec file | Mode | External | Rust | Status |
  |---|---|---:|---:|---|
  | `spec/apis/v1/courses_api_spec.rb` | check-suite | 427 / 0 | 427 / 0 | OK |
  | `spec/apis/v1/enrollments_api_spec.rb` | check-suite | 221 / 0 | 221 / 0 | OK |
  | `spec/apis/v1/sections_api_spec.rb` | check-suite | 79 / 0 | 79 / 0 | OK |
  | `spec/apis/v1/terms_api_spec.rb` | check-suite | 47 / 0 | 47 / 0 | OK |
  | `spec/apis/v1/course_json_spec.rb` | check-suite | 43 / 0 | 43 / 0 | OK |
  | `spec/apis/v1/course_audit_api_spec.rb` | check-suite | 9 / 0 | 9 / 0 | OK |
  | `spec/controllers/grading_schemes_json_controller_spec.rb` | `ALL=1` | 41 / 0 | 41 / 0 | OK |
  | `spec/controllers/horizon_controller_spec.rb` | `ALL=1` | 15 / 15 | 15 / 15 | OK |
  | `spec/controllers/translation_controller_spec.rb` | `ALL=1` | 6 / 3 | 6 / 3 | OK |
  | `spec/controllers/terms_api_controller_spec.rb` | `ALL=1` | 13 / 13 | 13 / 13 | OK |
  | `spec/controllers/terms_controller_spec.rb` | `ALL=1` | 6 / 6 | 6 / 6 | OK |
  | `spec/integration/application_spec.rb` | `ALL=1` | 25 / 8 | 25 / 8 | OK |
  | `spec/integration/security_spec.rb` | `ALL=1` | 40 / 9 | 40 / 9 | OK |
  | `spec/selenium/courses/course_settings_spec.rb` | check-suite | 54 / 0 | 54 / 0 | OK |
  | `spec/selenium/courses/course_sections_spec.rb` | check-suite | 19 / 0 | 19 / 0 | OK |
  | `spec/selenium/courses/courses_spec.rb` | check-suite | 11 / 0 | 11 / 0 | OK |
  | `spec/selenium/courses/cross_listing_spec.rb` | check-suite | 5 / 0 | 5 / 0 | OK |
  | `spec/selenium/sections/sections_teacher_spec.rb` | check-suite | 3 / 0 | 3 / 0 | OK |
  | `spec/selenium/enrollment/self_enrollment_spec.rb` | check-suite | 20 / 0 | 20 / 0 | OK |
  | `spec/selenium/content_migrations/course_copy_spec.rb` | check-suite | 9 / 0 | 9 / 0 | OK |
  | `spec/selenium/content_migrations/new_course_copy_spec.rb` | check-suite | 8 / 0 | 8 / 0 | OK |
  | `spec/selenium/people/people_spec.rb` | check-suite | 75 / 0 | 75 / 0 | OK |

- **Gate 4 (`rust/scripts/gate4.sh`)**: mutant omitting `delayed_jobs` enqueue
  in `courses#start_offline_web_export` left HTTP 302 identical while Gate 1's
  full DB row diff caught the missing `delayed_jobs` row across all 3 write
  cases (5/8 vs 8/8 identical), then reverted and rebuilt cleanly.
- **Write safety (`rust/scripts/write-safety/check.py`)**: 0 fallbacks after a
  write across `routes/courses*` and `routes/enrollments*`.
- **Unit tests (`cargo test -p canvas-web --lib table_tests`)**: 1 passed, 0
  failed.

## Left, and why

307 `Fallback(` sites remain across the area (281 in `routes/courses*`, 26 in
`routes/enrollments*`), none hit by check-suite or `cp20-proxied` traffic.

### Outside-area dependencies (named owners)

- **Page shell / K5 / Horizon / Global announcements / Observer links** (~45
  sites across `courses/home_html.rs`, `courses/settings_html.rs`,
  `courses/tabs.rs`, `courses/self_enroll.rs`): K5/Horizon layout & dashboard
  modes, global announcements banners, observer links, and K6 default tab
  configuration. Owner: `accounts-shell` / `page`.
- **LTI 2 / External tools / Custom nav menu links / Turnitin / Plagiarism**
  (~25 sites across `courses/tabs.rs`, `courses/settings_html.rs`,
  `courses/home_html.rs`, `courses/writes.rs`): LTI 2 tool placements,
  `NavMenuLink` create/delete sync, Turnitin settings, and custom tool icons.
  Owner: `lti-tools` / `lti-reg`.
- **Course paces / Grading periods / Mastery paths / Selective release /
  Module overrides** (~25 sites across `courses/writes.rs`, `courses/misc.rs`,
  `courses/home_html.rs`, `courses/settings.rs`, `enrollments/sections.rs`,
  `enrollments/terms.rs`): republishing course paces on course/section/term
  date changes, grading periods on syllabus/assignments/effective_due_dates,
  conditional release / mastery paths sync, and module-override
  `CourseProgress`. Owner: `modules` / `pacing` / `assignments`.
- **Users / Auth / Avatars / Password policy / SSO / Captcha / Services /
  Recent messages** (~20 sites across `courses/roster_user.rs`,
  `courses/self_enroll.rs`, `courses/extra_actions.rs`,
  `courses/home_html.rs`): avatar attachments/Gravatar, password policies,
  delegated login/SSO/captcha/MFA reset, user services, and recent
  conversations. Owner: `users` / `auth` / `files`.
- **Notifications / Broadcasts / Enrollment write callbacks** (~25 sites
  across `enrollments/api.rs`, `courses/extra_actions.rs`,
  `courses/invitation.rs`, `courses/writes.rs`, `courses/w16_routes.rs`):
  invitation and enrollment notifications, observers/conferences/favorites/
  scores callbacks on enroll/accept/reject/destroy/reactivate, and test student
  cascade destroy. Owner: `notifications` / `enrollments`.
- **Attachments / Media / Syllabus rich views / Block editor** (~15 sites
  across `courses/settings.rs`, `courses/writes.rs`, `courses/home_html.rs`,
  `courses/extra_actions.rs`): course/banner image attachments, syllabus rich
  body rewrites, wiki block editor, and quiz/media statistics. Owner: `files` /
  `pages`.

### Remaining in-area edge cases (~152 sites)

- `courses/home_html.rs` (73 total; ~35 in-area): non-English locales on
  activity stream/todo/syllabus/invitations, non-feed/sort/accessibility
  variants on `courses#index`, prior users pagination, and unpublished/pending
  401 edge pages.
- `courses/writes.rs` (61 total; ~35 in-area): `reset_content` callback/default
  options (11), `courses#create` complex params / sub-account lookup / short
  time zone / non-empty locale (8), `courses#update` `account_id` /
  `root_account_id` / `override_sis_stickiness` / `update_default_pages` /
  mixed event+fields / syllabus version YAML (12), `courses#destroy` delete
  with new associations / conclude with enrollments (3), external
  `continue_to` and `batch_update` Bignum/non-SIS ids (4).
- `courses/extra_actions.rs` (36 total; ~20 in-area): `enroll_users` custom
  roles / `user_list` / token ids / default section creation / concluded course
  (14), `copy_course` date-shift options (3), test student creation &
  multi-section sync (6), `unconclude_user` date-restricted state (1).
- `courses/settings_html.rs` (27 total; ~12 in-area): crosslisted sections,
  section-limited roster, equal-name section tie-break, multiple student term
  overrides, sortable tabs, and alert recipient shapes.
- `courses/fuc_tail.rs` (5) & `courses/locks.rs` (3): YouTube scan update YAML
  merge & convert enqueue (3), `start_offline_web_export` with active modules
  (`MustViewModuleProgressor`, 1), `locks` `created_at`/topic order ties and
  `touch_on_unlock` / quiz overrides (4).
- `enrollments/*` (26 total; ~14 in-area): cross-root trusted accounts,
  `pagination_override_key_list`, temporary enrollment bookmark/expiry,
  `sections#users` complex includes / page past i64, `sections#show` non-plain
  id, `sections` destroy/crosslist with enrollments/assignments, and
  `terms_api#index` multi-page HTML.
