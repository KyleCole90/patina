# Wave 11 worker: assignments (slot 7)

Window: 2026-11-27T08:53:11Z – 2026-11-27T11:18:00Z, from HEAD `25e3c0eef70`.

## Done

| Target | cp10 requests | Commit |
|---|---:|---|
| `assignment complex param` (`peer_review` CRUD + `peer_review_overrides` + `group_category_id` + destroy; ~39 of 51) + `assignments#edit peer_review child override dates` (10) + `assignments#edit non_collaborative group override` (5) + `assignment update complex existing assignment` (5) | ~59 | `d9a53e55f57` `assignments: port peer_review CRUD & edit override dates` |
| Shared prerequisite (`calendar/assignments_cal.rs`: `reply_to_topic` & `reply_to_entry` titles) | — | `a888636fcd0` `calendar: format sub_assignment titles with replies` |
| Shared prerequisite (`db/dashboard_rows.rs`: `AND a.type = 'Assignment'` STI filter on `missing_submissions`) | — | `2fb788cd7cb` `db: filter missing_submissions to type = Assignment` |
| `assignment_json discussion_topic sub_assignment` (checkpoint discussion sub-assignments) | 43 | `15b15f4ef0c` `assignments: serialize discussion_topic on sub_assignments` |
| `assignments#show active rubric association` (28) + `assignments#rubric html partial` (7) + `assignments#show legacy rubric read-only` (6) + `assignments#edit module overrides` (16) + `assignments#edit/new query prefill params` (10) + `assignments#show a2 peer_review or module_item` (13) | 80 | `7df35dbfcdc` `assignments: port rubrics, edit prefill, A2 peer review` |

Total cp10 requests moved: **~182** (143 exact + ~39 peer_review/group_category slice of `assignment complex param`).

### Highlights
- **Peer review CRUD & edit override dates (`d9a53e55f57`)**: Added `peer_review_crud.rs` to create, update, and destroy `PeerReviewSubAssignment` rows and sync `peer_review_overrides` in `api_crud.rs`, persisted `group_category_id`, rendered `peer_review_dates` in `assignments#edit`, and supported readable `non_collaborative` group overrides.
- **Shared calendar & dashboard prerequisites (`a888636fcd0`, `2fb788cd7cb`)**: Formatted `reply_to_topic` (`"{title} Reply to Topic"`) and `reply_to_entry` (`"{title} Required Replies ({required_replies})"`) titles in `calendar/assignments_cal.rs`, and added `AND a.type = 'Assignment'` to `missing_submissions_count` and `missing_submissions_assignment_ids_with_gp` in `db/dashboard_rows.rs` (matching Rails `Submission.missing` `joins(:assignment)` STI scope; caught by Gate 1).
- **Discussion sub-assignments in `assignment_json` (`15b15f4ef0c`)**: Loaded parent `discussion_topic` rows for `discussion_topic` `SubAssignment`s in `AssignmentRows::load` and removed the `assignment_json discussion_topic sub_assignment` fallback.
- **Show rubrics, edit module overrides/prefill, A2 peer review (`7df35dbfcdc`)**:
  - Added `rubric_views.rs` and templates (`rubric_full.html`, `assignment_rubric_dialog.html`, `rubric_dialog.html`, `rubric_criterion_dialog.html`, `rubric_empty.html`), wired active rubrics and enhanced rubrics ENV into classic teacher/student `#show` and `GET /courses/:id/assignments/:id/rubric`, fixed `data-assignment-points-possible` Ruby float formatting and `mastery_points` blank-vs-nil rendering.
  - Added `context_module` overrides (`context_module_id` / `context_module_name`) and `#new`/`#edit` query prefill params (`title`/`name` via `normalize_title_param`, `due_at`, `points_possible`, `submission_types`, `assignment_group_id`, `suppress_assignment`, `post_to_sis`) plus `discussion_topic` redirect.
  - Added A2 student view support for `reviewee_id`, `anonymous_asset_id`, `peer_review_mode_enabled`, `peer_review_available`, `peer_display_name`, `REVIEWER_SUBMISSION_ID`, `SUBMISSION_ID`, and `module_item_id` (`CONTEXT_MODULE_ITEM`).

## Gates

1. **Gate 1 (HTTP parity, including refused users)**:
   - `rust/scripts/assignments/peer_review_crud/http_diff.sh`: **8 of 8 identical** (teacher POST/PUT/edit + student edit 401 and student POST/PUT 403).
   - `rust/scripts/assignments/discussion_sub_asg/http_diff.sh`: **5 of 5 identical** (`calendar_events` teacher/student/outsider 403, `todo`, `missing_submissions`; all `served="rust"`).
   - `rust/scripts/assignments/show_rubric/http_diff.sh`: **7 of 7 identical** (teacher classic/enhanced `#show`, student `#show`, teacher/student `#rubric` partial all `served="rust"`; outsider `#show` and `#rubric` refused 401).
   - `rust/scripts/assignments/edit_mod_prefill/http_diff.sh`: **7 of 7 identical** (module overrides, `#new` prefill with `title=` and `name=`, `#edit` prefill, `discussion_topic` 302 redirect all `served="rust"`; student `#edit` and outsider `#new` refused 401).
   - `rust/scripts/assignments/a2_peer_review/http_diff.sh`: **4 of 4 identical** (A2 student `reviewee_id` and `anonymous_asset_id` `served="rust"`; module item and outsider 401 identical).
2. **Gate 2 (`both-modes.sh` on slot 7)**:
   - `spec/selenium/assignments/assignments_peer_review_override_dates_spec.rb`: external **10/0**, rust **10/0**.
   - `spec/selenium/assignments/assignment_edit_spec.rb`: external **44/0**, rust **44/0**.
   - `spec/apis/v1/calendar_events_api_spec.rb:4864`: external **23/0**, rust **23/0** (46s vs 395s).
   - `spec/selenium/dashboard/planner/student_planner_sub_assignments_spec.rb`: external **6/0**, rust **6/0** (22s vs 33s).
   - `spec/apis/v1/todo_items_api_spec.rb`: external **50/6**, rust **50/6** (exact same 6 pre-existing failures: lines 143, 261, 274, 286, 355, 592).
   - `spec/selenium/assignments/assignments_rubrics_spec.rb`: external **33/0** (134s), rust **33/0** (98s).
   - `spec/selenium/assignments/assignments_index_peer_review_spec.rb`: external **9/0**, rust **9/0**.
   - `spec/selenium/assignments/assignments_quick_add_spec.rb`: external **9/0 (1 pending)**, rust **9/0 (1 pending)** (caught missing `params[:name]` fallback, fixed and verified).
   - `spec/selenium/assignments/assignments_create_edit_no_tray_assign_to_spec.rb`: external **31/2**, rust **31/2** (exact same 2 pre-existing differentiation tag failures: `[1:3:1:1:5:1]` and `[1:3:2:1:5:1]`).
3. **Gate 3 (`served="rust"` in `canvas-rust-test-server-7` logs)**:
   - Target 1: `46 rust GET /assignments/:id/edit` (0 proxy), `44 rust GET /date_details` (0 proxy), `39 rust GET /assignments/:id`, `27 rust GET /assignments/new` (0 proxy), `21 rust PUT /assignments/:id`, `20 rust POST /assignments` (0 proxy); 0 target fallbacks.
   - Target 2: `33 rust GET /api/v1/planner/items` (0 proxy), `31 rust GET /api/v1/users/self/todo`, `25 rust GET /api/v1/calendar_events` (0 proxy), `12 rust GET /api/v1/courses/:id/todo`; 0 `assignment_json discussion_topic sub_assignment` or `title_with_required_replies` fallbacks.
   - Targets 3–5: `40 rust GET /assignments/:id/edit` (0 proxy), `39 rust GET /date_details` (0 proxy), `27 rust GET /assignments/:id`, `17 rust GET /assignments`, `12 rust GET /assignments/new` (0 proxy), `2 rust GET /assignments/:id/rubric`; 0 `assignments#show active rubric association`, `assignments#show legacy rubric read-only`, `assignments#edit module overrides`, `assignments#edit/new query prefill params`, or `assignments#show a2 peer_review or module_item` fallbacks.
4. **Gate 4 (Negative control)**:
   - Injected a `"NEGCTL_"` prefix into `format_rubric_num` in `rust/crates/web/src/routes/assignments/rubric_views.rs`, rebuilt `canvas-server`, restarted `canvas-rust-test-server-7`, and ran `rust/scripts/assignments/show_rubric/http_diff.sh`: failed with exit code 1 (`2 of 7 identical`, failing all 5 Rust-served rubric cases with `rails=<span class="points">10</span>` vs `rust=<span class="points">NEGCTL_10</span>`), then reverted cleanly and verified byte-identical restoration.

## Left

- `assignments#peer_reviews classic html` (12 cp10): unwired draft templates (`peer_reviews.html`, `peer_reviews_sidebar.html`) and Gate 1 parity script (`peer_reviews_page/*`) archived to `/scratch/wave11-leftovers/assignments/target6-peer-reviews-html/`.
- `assignment complex param` (~12 remaining of 51): `moderated_grading`, `anonymous_grading`, `external_tool_tag_attributes`, `quiz_lti`.
- `assignments#show external_tool or wiki_page` (11), `assignments#show module progression` / `module overrides`, `assignments#show cross-context rubric`, `legacy rubric outcome long_description sanitize`, and smaller tail fallbacks.
- **Non-deterministic (keep fallback)**: `assignment_json all_dates with sub_assignments` (3).

## Security

- **Authorization parity**: All new paths enforce the same Canvas policy checks as Rails (`read`, `update`, `manage_assignments_add`, `manage_assignments_edit`, `manage_rubrics`, `participate_as_student`). Refused users (outsiders and students on teacher routes) were verified with 401/403 parity in every Gate 1 script.
- **Preserved security fallbacks**: Cross-context rubrics (`assignments#show cross-context rubric`), learning outcome HTML descriptions requiring `Sanitize.clean` (`legacy rubric outcome long_description sanitize`), outcome friendly descriptions (`legacy rubric outcome friendly description`), `non_collaborative` group read checks on overrides, and `in_module && !is_admin` progression side effects all preserve their narrow Rails fallbacks.
- **STI scoping**: Added `AND a.type = 'Assignment'` to `dashboard_rows.rs` `missing_submissions` queries so `SubAssignment` rows are never leaked in `missing_submissions`.
