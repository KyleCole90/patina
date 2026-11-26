# Wave 10: page-k5 (slot 1)

Moved **163** of 288 CP9 proxied requests across 8 commits (`daf3e4fe67d` base), plus **67** additional Gate 1/2/3-verified `observer links` requests archived ready-to-apply in `/scratch/wave10-leftovers/page-k5/observer/`.

## Targets done (commits & CP9 request counts)

### 1. K-5 subject course home page (`GET /courses/:id`, **159** CP9 `k5 user` reqs)
- Shared helpers (backwards-compatible, own small commits):
  - `324a0379712`: `page: add K-5 course shell and subject tab helpers` (`CourseShell::load_k5`, `page_k5_subject_home`, `page_with_k5_mode`, `k5_css_bundles`, `nav::elementary_course_nav_tabs`, `nav::course_subject_tabs_json`, `CourseEnv` K-5 fields, `layout.html` `#back_to_subject` / `.k5-heading-course-name`).
  - `41b6d1e2619` + `5a4dfa545b3`: `db: add K-5 subject course query helpers` (`crates/db/src/k5_rows.rs`).
  - `6e1c781d053`: `modules: add K-5 classic course home helper` (`course_home_classic_k5` in `routes/modules/{html_views,progression}.rs`).
- Handler & wiring:
  - `88a9d36deae` + `4b33525b15b`: `k5: add subject course home handler and fix blueprint query` (`crates/web/src/routes/k5_subject.rs`, blueprint join fix in `k5_rows.rs`, `mod k5_subject;`).
  - `f4787ddafd1`: `courses: serve K-5 subject course home pages in Rust` (`routes/courses/home_html.rs`, `rust/scripts/page-k5/{setup_subject.rb,subject_diff.py,subject_diff.sh}`).
- Ports `CoursesController#show` for `elementary_subject_course?`: `TABS` (`course_subject_tabs: true`), `course_overview` (front page body/url/`canEdit` with blueprint `content: true` check), `latest_announcement` (section + ungraded discussion student visibility + tie fallback), `outcome_proficiency` (`account_level_mastery_scales`), `GRADING_SCHEME`/`POINTS_BASED`/`SCALING_FACTOR`, `OBSERVED_USERS_LIST` + `k5_observed_user_for_<id>` cookie clearing, `self_enrollment`, `friendly_name` (`alt_name`) / nickname, `show_student_view`, and hidden classic modules (`course_home_classic_k5`).

### 2. Clean K-5 course tabs API, groups, and assignments index (**4** CP9 reqs)
- `9b20d952cd0`: `k5: serve K-5 course tabs API, groups, and assignments` (`routes/courses/tabs.rs` +1 `canvas for elementary tabs`, `routes/assignments/index_page.rs` +2 `k5 user`, `routes/groups_collab/pages.rs` +1 `k5 user`, `rust/scripts/page-k5/{setup_subpages.rb,subpages_diff.py,subpages_diff.sh}`). Includes `Course#nickname_for` `friendly_name` precedence on `crumbs[0].name` and K-5 heading.

### 3. Observer links (`GET /` 42 + `GET /courses/:id` 25 = **67** CP9 reqs) — verified, in leftovers
- Blocked during active coding on sibling commits in `page/shell.rs` (`a94e6e4c609`) and `routes/dashboard/page_views.rs` (`7903c37f442`), which landed after the 2.5h coding cutoff.
- Archived in `/scratch/wave10-leftovers/page-k5/observer/` with idempotent apply scripts (`apply_shell_observed.py`, `apply_observer_wiring.py`), commit messages, and Gate 1 parity scripts (`setup_observer.rb`, `observer_diff.{py,sh}`).

## Gate results
- **Target 1 (`k5_subject`)**:
  - Gate 1 (`subject_diff.sh`): **11/11 identical** (8/8 authorized `served="rust"`, 3/3 refused match Rails). Wave-8 regression (`http_diff.sh`): **24/24 identical**.
  - Gate 2 (`both-modes.sh`): `k5_course_dashboard_student_spec.rb` 24/0 vs 24/0; `k5_course_dashboard_teacher_spec.rb` 31/0 vs 31/0; `k5_course_grades_student_spec.rb` 21/0 vs 21/0.
  - Gate 3 (`/courses/:id` Rust logs): `served="rust": 83`, `proxy: 10` (`0` `k5 user` fallbacks).
  - Gate 4 (negative control): breaking `ENV.TABS` to `[]` failed `k5_course_dashboard_student_spec.rb:50` (`1 example, 1 failure`, `#tab-tab-home` missing); reverted. Unit tests: `k5_subject::tests` 2/2 passed; `table_tests` passed.
- **Target 2 (`tabs` API, `groups`, `assignments#index`)**:
  - Gate 1 (`subpages_diff.sh`): **20/21 identical** (`k5_tabs_api_*`, `k5_asg_index_*`, `k5_groups_teacher`, `k5_groups_outsider_refused` all pass and `served="rust"`; `k5_groups_student` has a pre-existing `groups_collab` `CANVAS_COOKIE_CONSENT_STATE`/`Object.assign(ENV, {})` diff because Rails calls `js_env` inside `context_groups.html.erb`).
  - Gate 2 & 3: `tabs_api_spec.rb` 32/2 vs 32/2 (same 2 pre-existing failures `:293`, `:964`; `served="rust": 25`, `0` `canvas for elementary tabs`); `k5_course_dashboard_teacher_spec.rb:284` 1/0 (`served="rust"` on `/courses/:id/groups`); `assignments_spec.rb:1081` & `:1089` (friendly name) 1/0 + 1/0 both modes (`served="rust"`).
- **Observer links leftover** (verified on combined build):
  - Gate 1 (`observer_diff.sh`): **11/11 identical** (10/10 authorized `served="rust"`, exact `Set-Cookie` clearing, outsider 401).
  - Gate 2 & 3: `k5_important_dates_observer_spec.rb` 20/0 vs 20/0; `k5_dashboard_observer_spec.rb` 42/1 external (Rails flake `[1:7:1:4:1]`) vs 42/0 rust; `GET /` `served="rust": 48` (`0` proxy), `GET /courses/:id` `served="rust": 29`, `proxy: 1` (`not authorized`, `0` `observer links`).

## Remaining in `page-k5` (125 of 288 CP9 reqs)
- `observer links` (**67**: `/` 42, `/courses/:id` 25): ready to apply & commit from `/scratch/wave10-leftovers/page-k5/observer/` now that `page/shell.rs` and `dashboard/page_views.rs` have landed.
- K-5 subpages in files held by sibling edits during wave 10 (**29**): `GET /calendar` (4) + `/calendar2` (1) (`calendar/pages.rs`, needs `Shell::load_k5`), `GET /accounts/:id/settings` (2, `accounts/settings_page.rs`, needs `Shell::load_k5`), `GET /courses/:id/discussion_topics/*` (12, `discussions/{pages,edit_page}.rs`, needs `CourseShell::load_k5` + `page_with_k5_mode` + homeroom redirect in announcements), `GET /courses/:id/assignments/:id*` + syllabus (10, `assignments/pages.rs`, needs `CourseShell::load_k5` + `page_with_k5_mode` + `"Important Info"` syllabus crumb).
- `GET /courses/:id/settings` (**17**: 10 `k5 user` + 7 `k5 course`): K-5 settings/navigation view branches in `courses/settings_html.rs`.
- `k5 account with course creation settings` (**12**: `/` 7, `/courses` 3, `/courses/:id/settings` 2): blocked on slot 9 (`courses#index` `CREATE_COURSES_PERMISSIONS`) and slot 2 (`create_courses_right` for concluded enrollments); diff in `/scratch/wave9-leftovers/page-k5/shell-creation-guard.diff`.

## Cost table
| Field | Value |
|---|---|
| Wall-clock (UTC) | `2026-11-26T19:34:19Z` – `2026-11-26T23:30Z` (~2.5h active work + commit-lock queue drain) |
| Rust/template lines added | `+2122 / -77` across 8 commits (`+2663 / -77` incl. Gate 1 scripts) |
| Shared-layer changes | `page/{mod,env,layout,nav,context}.rs`, `templates/layout.html` (`324a0379712`); `db/src/k5_rows.rs` (`41b6d1e2619`, `5a4dfa545b3`, `88a9d36deae`); `routes/modules/{html_views,progression}.rs` (`6e1c781d053`) |
| What slowed us | Shared `/scratch/wt/commit.lock` queue peaked at 45 commits (~1.5–6 min each); sibling uncommitted edits in `page/shell.rs`, `dashboard/page_views.rs`, and K-5 subpage files |

## Security & determinism notes
- Authorization matches Rails strictly: `CourseShell::load_k5` + `ctx.can("read")` on `courses#show`, blueprint `content: true` restriction on front-page `canEdit`, section-specific & ungraded-discussion student visibility on `latest_announcement`, `tabs.rs` `rights["read"]` -> 404 for outsiders, and `k5_observed_user_for_<id>` cookie clearing only for the authenticated user when matching `uids.first()`.
- Non-deterministic query kept as fallback: `k5_latest_announcement_candidates` falls back (`k5 latest announcement tie`) if the top two announcements tie on `COALESCE(delayed_post_at, posted_at)` (Rails has no tiebreaker). GETs with DB write side effects (`k5 create default outcome proficiency`, `k5 self enrollment generate code`, `k5 course overview temp front page`) stay fallbacks.
- No new crate dependencies added.
