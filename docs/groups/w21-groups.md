# w21 groups: groups_collab, eportfolios, accessibility, microsoft_sync

Slot 14. Worktree based on rust-port `be5a2440620760740d68594e8191ee5924697518` (fast-forwarded to `581818940c235de669f8f79fa78e210a1b90a658`, then 3-way merged onto `rust-port` via `commit-paths.sh`).

## Counts

- **Area `Fallback(` sites**: **386 -> 276** (**-110 net**):

| File | Before | After | Delta |
|---|---:|---:|---:|
| `rust/crates/web/src/routes/accessibility.rs` | 50 | 12 | -38 |
| `rust/crates/web/src/routes/accessibility/extra.rs` | 0 | 2 | +2 |
| `rust/crates/web/src/routes/accessibility/rules.rs` | 0 | 0 | +0 |
| `rust/crates/web/src/routes/eportfolios.rs` | 24 | 13 | -11 |
| `rust/crates/web/src/routes/eportfolios/show_html.rs` | 35 | 15 | -20 |
| `rust/crates/web/src/routes/eportfolios/submission_html.rs` | 6 | 6 | +0 |
| `rust/crates/web/src/routes/eportfolios/tail.rs` | 6 | 0 | -6 |
| `rust/crates/web/src/routes/eportfolios/user_index_html.rs` | 4 | 2 | -2 |
| `rust/crates/web/src/routes/groups_collab.rs` | 4 | 4 | +0 |
| `rust/crates/web/src/routes/groups_collab/bbb.rs` | 3 | 3 | +0 |
| `rust/crates/web/src/routes/groups_collab/before.rs` | 1 | 1 | +0 |
| `rust/crates/web/src/routes/groups_collab/categories.rs` | 44 | 28 | -16 |
| `rust/crates/web/src/routes/groups_collab/collab_conf.rs` | 21 | 21 | +0 |
| `rust/crates/web/src/routes/groups_collab/collab_conf_html.rs` | 14 | 14 | +0 |
| `rust/crates/web/src/routes/groups_collab/collab_update.rs` | 16 | 16 | +0 |
| `rust/crates/web/src/routes/groups_collab/collab_writes.rs` | 8 | 11 | +3 |
| `rust/crates/web/src/routes/groups_collab/conf_extra.rs` | 22 | 17 | -5 |
| `rust/crates/web/src/routes/groups_collab/conf_join.rs` | 6 | 6 | +0 |
| `rust/crates/web/src/routes/groups_collab/conf_writes.rs` | 40 | 35 | -5 |
| `rust/crates/web/src/routes/groups_collab/groups.rs` | 37 | 28 | -9 |
| `rust/crates/web/src/routes/groups_collab/inflect.rs` | 0 | 0 | +0 |
| `rust/crates/web/src/routes/groups_collab/memberships.rs` | 8 | 8 | +0 |
| `rust/crates/web/src/routes/groups_collab/microsoft_sync.rs` | 0 | 0 | +0 |
| `rust/crates/web/src/routes/groups_collab/pages.rs` | 29 | 26 | -3 |
| `rust/crates/web/src/routes/groups_collab/web_extra.rs` | 8 | 8 | +0 |
| **Total** | **386** | **276** | **-110** |

- **cp20 proxied hits in area**:
  - `cp20-rust`: **0 -> 0**.
  - `cp20-proxied`: **4 -> 0**:
    - `spec/integration/content_zipper_spec.rb` (2 hits: `non-HTML format` on `GET /eportfolios/:id/export.json`): fixed by registering `/eportfolios/{eportfolio_id}/export.{json,html,zip}` and dispatching `export.*` out of `html_named_category`.
    - `spec/integration/conferences_spec.rb` (1 hit: `active conference notice without started_at`): ported in `groups_collab/pages.rs`.
    - `spec/integration/collaborations_spec.rb` (1 hit: `collaborations create`): ported EtherPad `collaborations#create` in `groups_collab/collab_writes.rs`.
- **Unregistered Rails routes in area (`rust_registered=no` in `rust/oracle/route-coverage.tsv`)**: **13 -> 0** (all 13 registered and ported):
  - `GET /eportfolios/:eportfolio_id/entries/:id/edit` (`eportfolio_entries#edit`)
  - `PUT /courses/:course_id/accessibility_issues/:id` (`accessibility_issues#update`)
  - `POST /courses/:course_id/accessibility/issues` (`accessibility/issues#create`)
  - `PATCH /courses/:course_id/accessibility/issues` (`accessibility/issues#update`)
  - `PUT /courses/:course_id/accessibility/issues` (`accessibility/issues#update`)
  - `POST /courses/:course_id/accessibility/generate/alt_text` (`accessibility/generate#create_image_alt_text`)
  - `POST /courses/:course_id/accessibility/generate/table_caption` (`accessibility/generate#create_table_caption`)
  - `POST /api/v1/users/:user_id/educator_accessibility_course_scan` (`accessibility_course_scans#create`)
  - `GET /api/v1/users/:user_id/educator_accessibility_course_statistics` (`accessibility_course_statistics#index`)
  - `GET /api/v1/courses/:course_id/microsoft_sync/group` (`microsoft_sync/groups#show`)
  - `POST /api/v1/courses/:course_id/microsoft_sync/group` (`microsoft_sync/groups#create`)
  - `DELETE /api/v1/courses/:course_id/microsoft_sync/group` (`microsoft_sync/groups#destroy`)
  - `POST /api/v1/courses/:course_id/microsoft_sync/schedule_sync` (`microsoft_sync/groups#sync`)

## What changed (landed commits)

- **1B+3** `67ceae94d9d` — `groups_collab_store.rs`, `groups_collab.rs`, `groups_collab/{pages,collab_writes,conf_writes,conf_extra,categories,groups,microsoft_sync}.rs`: communities `membership_pending`, active conference notice without `started_at` + locale/tz, EtherPad `collaborations#create`, group & update conference invitation notifications, conference/category/group/`bulk_manage` validation sweeps, all 4 `microsoft_sync/groups` endpoints, and `render_unauthorized_no_context_wrap`.
- **Harness** `90fdc884aa8` — `rust/scripts/w21-groups/{run.sh,diff.py,seed_extra.rb,cases.py}`: 143 Gate 1 HTTP + DB row diff cases across 5 sets.
- **S1** `0e2300a82d6` — `chrome.rs`, `error_pages.rs` (shared): `routing_not_found_legacy_math_route` (404 with `legacy_math: true`), `render_unprocessable` (unreported 422 `500_message` / XHR JSON with `"422 Unprocessable Content"`), `render_missing_template_at` (unreported 500 for `render status: :forbidden` -> `ActionView::MissingTemplate`).
- **1A** `1d10bd50cf9` — `eportfolios.rs`, `eportfolios/{tail,user_index_html,show_html}.rs`: `export.{json,html,zip}` + `web_export` (incl. `.zip` 401/302, local zip streaming, stale cleanup, `touch_eportfolio`), `eportfolio_entries#edit`, `entry_update` HTML & 422, `entry_attachment` HTML 401/404, `deprecation_notice`, spam banners, admin moderation forms, anonymous comment login link, `ruby_inspect_yaml`, `public_feed` non-atom 404, `reorder_*` non-string `order`.
- **2** `4141d2b5b09` — `accessibility_scans.rs`, `accessibility.rs`, `accessibility/extra.rs`: all 8 unregistered accessibility routes, `resource_scan_close_issues` reopen (`close: false`), `fromDate`/`toDate` filters, `Sanitize.clean`, invalid/nested/scalar filter & preview/issue edge cases, `render status: :forbidden` missing-template 500s.

## Gates

- **Write-safety**: `python3 rust/scripts/write-safety/check.py` -> `0 fallback(s) after a write`.
- **Table tests**: `table_tests::route_table_builds` + `introspection::tests` pass via `commit-guard.sh` on all landed commits.
- **Gate 1 (`rust/scripts/w21-groups/run.sh`, HTTP + full DB row diff on slot 14)**: **129 / 143 identical** (138 / 143 HTTP identical; 100% of targeted routes served by `(rust)`):
  - `ms_sync_w21`: **22 / 22 identical** (22/22 `(rust)`).
  - `groups_sweep`: **32 / 33 identical** (33/33 HTTP identical; 1 DB-only diff is `HTTP_X_FORWARDED_FOR` in `error_reports` on proxied `Fallback::raised`).
  - `eportfolio_w21`: **30 / 31 identical** (31/31 HTTP identical, 31/31 `(rust)`; 1 DB-only diff was `sender_is_object` in `delayed_jobs.handler`, resolved on `rust-port` via 3-way merge of `ba27566707a` into `eportfolios.rs`).
  - `a11y_w21`: **30 / 38 identical** (1 HTTP diff is unordered `assignments` map key order in `legacy issues create teacher`; 3 DB-only diffs are pre-existing w20 `versions_0` on `update_wiki_page_body`; 4 DB-only diffs are `HTTP_X_FORWARDED_FOR` in `error_reports` on proxied `Fallback::raised`).
  - `groups_w21`: **15 / 19 identical** (2 `membership_pending` mobile-header parent account link, 1 `collab create` JSON `collaborator_ids` `""` vs `"2"`, 1 unauthenticated 401 `cache-control` header).
  - **w20 regression (`rust/scripts/w20-groups/run.sh`)**: `a11y` **61 / 61**, `a11y_refused` **50 / 50**, `eportfolio` **16 / 17** (1 pre-existing whitespace diff in private portfolio copy), `conf_create` **29 / 30** (pre-existing `user_ids` order), `people_join` **24 / 28** & `group_conf` **8 / 10** (pre-existing `group` ENV key order, Rails differs from itself).
- **Gate 2 (`both-modes.sh` on slot 14, external Rails vs Rust)**: **36 check-suite spec files, 752 examples, 0 Rust-only failures** (plus `admin_dashboard_spec.rb` which failed 20/20 on Rails alone):
  - Integration (4): `content_zipper_spec.rb` (7/0), `conferences_spec.rb` (5/4/1p, same 4 failures as Rails), `collaborations_spec.rb` (1/0), `groups_spec.rb` (3/0).
  - API (6): `eportfolios_api_spec.rb` (29/0), `collaborations_api_spec.rb` (18/0), `collaboration_json_spec.rb` (3/0), `conferences_api_spec.rb` (25/3/6p, same 3 failures as Rails), `group_categories_api_spec.rb` (70/0), `groups_api_spec.rb` (124/5/1p vs 6 on Rails).
  - Selenium (26): `eportfolios_spec.rb` (16/0), `eportfolios_content_spec.rb` (5/0), `course_scan_spec.rb` (26/0), `accessibility_checker_app_spec.rb` (22/0), `conference_spec.rb` (6/0), `big_blue_button_conference_spec.rb` (17/0), `collaborations_teacher_spec.rb` (11/4 vs 6 on Rails), `collaborations_student_spec.rb` (8/2 vs 4 on Rails), `collaborations_form_teacher_spec.rb` (11/1 vs 8 on Rails), `collaborations_form_student_spec.rb` (10/0 vs 7 on Rails), `groups_admin_spec.rb` (1/0), `groups_navigation_spec.rb` (4/0), `groups_student_as_teacher_spec.rb` (8/0), `manage_new_groups_spec.rb` (7/0), `groups_student_spec.rb` (22/0), `groups_teacher_spec.rb` (43/0/2p vs 1 on Rails), `groups_pages_student_spec.rb` (71/1/5p, same 1 failure as Rails), `groups_pages_teacher_spec.rb` (53/0/5p), `accessibility_assignments_spec.rb` (1/0), `wiki_page_accessibility_spec.rb` (22/0/3p), `adjacent_links_spec.rb` (6/0), `alt_text_rules_spec.rb` (13/0), `contrast_rules_spec.rb` (14/0), `heading_rules_spec.rb` (22/0), `list_structure_spec.rb` (7/0), `table_rules_spec.rb` (21/0).
- **Gate 3 (served by Rust across all 36 Gate 2 specs)**: **6,350 / 6,350 requests `served="rust"` (100.0%), 0 `served="proxy"`** (integration+API: 331/331, core Selenium: 1,545/1,545, groups+rules Selenium: 4,474/4,474).
- **Gate 4 (`rust/scripts/gate4.sh` negative control)**: mutated `groups_collab/microsoft_sync.rs` (`StatusCode::CREATED` -> `StatusCode::OK`), rebuilt mutant incrementally, reverted cleanly; `w21-groups/run.sh ms_sync_w21` caught `DIFF ms create new teacher [201 ] (rust): status 201 vs 200` (`0 of 1 identical`).

## Left (by owner)

Remaining 276 `Fallback(` sites grouped by owner:

- **`lti-tools` (24)**: `conference_selection_lti_placement enabled` (8), `lti_collaborations unauthorized or tab disabled` (2), `conference show external_url` (2), `collaborations HTML page / LTI redirect` (2), `collaborator_json lti_id or avatar_image_url` (1), `external tool collaboration HTML item` (1), `conference recording_ready` plugin/JWT/type/recipients (4), `conference update dates or lti_settings` (1), `calendar web_conference lti_settings` / `LTI` (2), `student_context_card LTI tool` (1).
- **`calendar-notify` (28)**: calendar-event conference creation/update/zone/params (15), `groups#show upcoming events` (2), `conference update calendar_event` (1), `calendar event conference type` (1), broadcast notifications (`web_conference invitation notification` in calendar paths 2, `collaborations create invitation notification` 1, `conference join invitation notification` 1, `assign_unassigned_members` notifications 2, `group create with invitees (notification)` 1, `UserList email invite and notifications` 1, `accept_invitation notification` 1).
- **`accounts-shell` (23)**: `session eportfolio_ids` (3), `conferences#for_user bookmarked page param` / multi-line (4), `bookmarked pagination on self groups` (1), `multi-shard` queries (2), `CSRF token` (2), `browser_locale save` (1), `require_confirmed_email` (1), `eportfolios load_canvas_career` / `horizon course group validation` (2), `pseudonym` context checks (2), `course crumb/enrollment state` (2), `account user feed code` (1), `ms_office` / `unauthorized referer` / `return_to` (3).
- **`groups` external integrations (20)**: BigBlueButton secret/API/preload_recordings/long_running active? / plugins / avatarURL (12), Google Drive config/secret/OAuth token refresh/Google Docs create/delete (8).
- **`assignments` (12)**: differentiation-tag `assignment_overrides` recompute / active override guards (8), `cached due dates` / `audits due dates` (3), `graded discussion topic fix` (1).
- **`submissions` (10)**: `eportfolio` submission preview HTML & `recent_submissions` attachments/rows (9), `membership change triggers LatePolicyApplicator` (1).
- **`users` (9)**: `groups/index HTML view` (5), `groups#show` stream items / non-English welcome (2), `group roster with avatars enabled` (1), `address_book known_user check` (1).
- **`files` (6)**: `eportfolio export` local zip missing / no filename (2), `eportfolio owner folder lock` (1), image/icon assets missing (3).
- **`discussions` (3)**: `group create refreshes group discussion subtopics` (2), `syllabus versioning` (1).
- **`groups` a11y/canvas_a11y (11)**: `canvas_a11y` `Unsupported` (`u.0`) rules/sanitizer edge cases (6), `checker off` (1), `unsupported accessibility issue resource` (1), `non-scalar accessibility param/id` (2), `why` (1).
- **`groups` remaining in-area edge cases (130)**: group/category SIS stickiness & invitees/memberships (15), `web_conference` param/settings/user_settings/start_at/observers/delayed invitees (18), `collaborations` web update/HTML/student-view/author-row/contentItems (13), `eportfolio` page section HTML/empty-category/legacy-math/HTML-forms/spam-keyword (16), `group_categories` non-JSON/export/CSV-import/assign_unassigned_members/clone (19), tab-disabled & require_config HTML/JSON edges (9), miscellaneous param-shape/context/error-page edges (40).
