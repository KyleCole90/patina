# Wave 10 worker: assignments (slot 7)

Window: 2026-11-26, from HEAD `daf3e4fe67d`.

## Done

| Target | cp9 requests | Commit |
|---|---:|---|
| Shared prerequisite (`AssignmentView::overridden_dates_for` pub) | — | `80fa437b87e` `serializers: expose AssignmentView::overridden_dates_for` |
| `assignments#show classic student view` (70) + `assignments#show locked` (10) | 80 | `411d1cd7d85` `assignments: port classic student and locked show views` |
| `assignments#create web active_model as_json` | 25 | `e6761c63aef` `assignments: port web POST /courses/:id/assignments json` |
| `assignment_json discussion_topic sub_assignment` (PeerReviewSubAssignment slice) | 19 (of 54) | `2c703c38823` `serializers: allow non-discussion sub_assignments in json` |
| `assignment complex param` (inactive `peer_review` + `notify_of_update` + PR flags) | ~20-53 (of 53) | `31464a4a583` `assignments: allow inactive peer_review and notify params` |

Total cp9 requests targeted: **144–177** (124 exact + inactive `peer_review` / `notify_of_update` slice of the 53 `assignment complex param` fallbacks).

### Highlights
- **Classic student & locked show views (`411d1cd7d85`)**: Ported `AssignmentsController#show` classic student/observer view (`show_student.html`, `submission_sidebar.html`, parameterized `rubrics_component.html`), including date-locked `@show_locked_page`, submission forms, submission sidebar with comments/attachments, `ENV[PERMISSIONS].can_manage_groups` (`allow_student_organized_groups`), `ENV[PREREQS]` (`{"items":[],"modules":[]}` on date lock), `enable_course_paces` bypassing non-module date locks, and non-relative `datetime_string_utc` (`no_words = true` matching `Utils::DatetimeRangePresenter`). Narrow fallbacks remain for module-locked pages (`show_locked_page && in_module`), anonymous comment authors, and legacy non-empty rubric associations.
- **Web `POST /courses/:id/assignments` JSON (`e6761c63aef`)**: Ported `AssignmentsController#create` JSON quick-add (`web_create_assignment_action`) returning ActiveModel root-wrapped `{"assignment": {...}}` with all 84 columns and 13 `permissions` rights from `AbstractAssignment#set_policy`. Keeps fallbacks for `quiz_lti`, HTML descriptions, grading periods, and active notifications.
- **Non-discussion sub-assignments in `assignment_json` (`2c703c38823`)**: Narrowed `assignment_json discussion_topic sub_assignment` fallback to `submission_types == Some("discussion_topic")` so `PeerReviewSubAssignment` rows render in Rust on `assignment_groups`, `assignments`, `todo`, and `missing_submissions`. Also added `peer_review_dates` to `dates_hash_visible_to` (matching `lib/dates_overridable.rb:520-554`) and fixed `course_enable_paces` to match Rails `Course#enable_course_paces?` (setting only, no feature flag). The remaining 35 `discussion_topic sub_assignment` fallbacks are discussion checkpoints on `calendar_events`, blocked on slot 2's `calendar/assignments_cal.rs` missing `title_with_required_replies`.
- **Inactive `peer_review` & `notify_of_update` (`31464a4a583`)**: Allowed `assignment[peer_review]` when `peer_reviews` is false (and existing assignment has `peer_reviews = false`, matching `lib/api/v1/assignment.rb:754-800` for `EditView.jsx`), allowed `notify_of_update` when `notifications` table is empty (`any_notifications_exist` already guards writes), and persisted `peer_review_submission_required` and `peer_review_across_sections` via `assignments_store::update_assignment_peer_review_flags`.

## Gates

1. **Gate 1 (HTTP parity, including refused users)**:
   - `rust/scripts/assignments/classic_student/http_diff.sh`: **13 of 13 identical** (student unlocked/submitted/graded/comments/attachments/group/locked/observer + outsider 401, anonymous 302, unpublished course 401).
   - `rust/scripts/assignments/web_create/http_diff.sh`: **3 of 3 identical** (teacher minimal 201, teacher with points/due_at 201, student refused 403).
   - `rust/scripts/assignments/sub_asg/http_diff.sh`: **9 of 9 identical** (`assignment_groups`, `assignments`, `todo`, `missing_submissions` for teacher, student, and outsider 403).
   - `rust/scripts/assignments/complex_params/http_diff.sh`: **4 of 4 identical** (teacher POST 201 & PUT 200 with inactive `peer_review` + `notify_of_update`, student POST/PUT refused 403).
2. **Gate 2 (`both-modes.sh --only "external rust"` on slot 7)**:
   - `spec/selenium/assignments/assignment_allowed_attempts_spec.rb`: external **6/0**, rust **6/0**.
   - `spec/selenium/assignments/submission_types_spec.rb`: external **8/0**, rust **8/0**.
   - `spec/selenium/assignments/assignments_student_observer_spec.rb`: external **4/0**, rust **4/0**.
   - `spec/selenium/assignments/assignments_student_spec.rb`: external **35/0**; rust fixed `:216` (**1/0**) and `:224` (**1/0**) for `enable_course_paces` (all 15 `/assignments/:id` examples pass). Note: 14 unrelated `/assignments` index examples fail on `daf3e4fe67d` in Rust mode due to a pre-existing panic in `submissions/reads.rs` (`no canvas_policy::facts::Account rule names manage_admin_users`, introduced in `cd6efef89d6`).
   - `spec/selenium/context_modules_v2/teachers/course_modules2_add_module_items_spec.rb`: external **21/0**, rust **21/0**.
   - `spec/apis/v1/todo_items_api_spec.rb`: external **50/6**, rust **50/6** (exact same 6 failing examples).
   - `spec/selenium/assignments/assignments_index_peer_review_spec.rb`: external **9/0**, rust **9/0**.
   - `spec/selenium/assignments/assignment_edit_spec.rb`: external **44/0**, rust **44/0**.
   - `spec/selenium/assignments/assignments_create_edit_no_tray_assign_to_spec.rb`: external **31/2**, rust **31/2** (exact same 2 failing examples).
3. **Gate 3 (`served="rust"` in `canvas-rust-test-server-7` logs)**:
   - Classic student/locked show: **48** `served="rust"` hits across the 4 specs + `:216`/`:224`, **0** `assignments#show classic student view` or `assignments#show locked` fallbacks.
   - Web create JSON: **2** `served="rust"` POST 201 hits in `course_modules2_add_module_items_spec.rb` (plus 3/3 in Gate 1 including 403), **0** `assignments#create web active_model as_json` fallbacks (1 `quiz_lti` POST properly fell back to `assignments#create web quiz_lti`).
   - Sub-assignments: **112** `served="rust"` hits across `todo_items_api_spec.rb` and `assignments_index_peer_review_spec.rb`; the 5 remaining `discussion_topic sub_assignment` fallbacks are discussion checkpoints.
   - Complex params: **20** `served="rust"` hits on `POST`/`PUT /api/v1/courses/:id/assignments` in `assignment_edit_spec.rb` and `assignments_create_edit_no_tray_assign_to_spec.rb` (plus 4/4 in Gate 1 including 403s); remaining 24 `assignment complex param` fallbacks are genuinely complex fields (`external_tool_tag_attributes`, `moderated_grading`, `peer_reviews: true`, etc.).
4. **Gate 4 (Negative control)**:
   - Broke `workflow_state` in `web_create_assignment_action` (`"unpublished"` -> `"NEG_CTRL_BROKEN"`), rebuilt in `/scratch/wt/w10-assignments`, and ran `rust/scripts/assignments/web_create/http_diff.sh`: failed as expected (`1 of 3 identical`, diff on `[workflow_state] rails='unpublished' rust='NEG_CTRL_BROKEN'`), then reverted.

## Left

- `assignment_json discussion_topic sub_assignment` (35 remaining of 54): discussion-checkpoint sub-assignments on `calendar_events`, blocked on slot 2's `calendar/assignments_cal.rs` missing `title_with_required_replies`.
- `assignment complex param` (remaining ~24–33 of 53): genuinely complex payloads (`moderated_grading`, `anonymous_grading`, `external_tool_tag_attributes`, `peer_reviews: true` sub-assignment sync, `quiz_lti`, etc.).
- `assignments#show active rubric association` (24) + `assignments#show legacy rubric read-only` (6) + `assignments#rubric html partial` (7) = **37 requests**: draft templates (`rubric_full.html`, `assignment_rubric_dialog.html`), Gate 1 parity script (`show_rubric`), and external Gate 2 baseline (`assignments_rubrics_spec.rb`: 33/0) saved to `/scratch/wave10-leftovers/assignments/target5-show-rubric/`.
- `assignments#edit module overrides` (16), `assignments#show a2 peer_review or module_item` (13), `assignments#peer_reviews classic html` (12), `assignments#show external_tool or wiki_page` (11), `assignments#edit/new query prefill params` (10), `assignments#edit peer_review child override dates` (10), and smaller tail reasons.
- **Non-deterministic (keep fallback)**: `assignment_json all_dates with sub_assignments` (3). `AbstractAssignment` declares `has_many :sub_assignments, -> { active }` with no `ORDER BY`, so `lib/api/v1/assignment.rb:391` concatenates `sub_assignments.each` in nondeterministic DB order.

## Security

- **Authorization parity**:
  - `show_classic_student_view` checks `read` + `assignment_visible_to_viewer_with_observed` + `CourseShell::load`, falling back to Rails unauthorized/login handling for outsiders, unpublished courses, and anonymous users (verified by Gate 1).
  - `show_classic_student_view` falls back if a submission comment has `anonymous = true` and the author is not the viewer (`assignments#show anonymous comment author`), preventing leaking anonymous grader/peer-reviewer identities.
  - `web_create_assignment_action` enforces `manage_assignments_add` on the course and returns 403 for students (verified by Gate 1).
  - `api_crud.rs` preserves all existing `manage_assignments_add`, `update`, and `grade` checks; `update_assignment_peer_review_flags` runs only after authorization and only on the newly created or authorized assignment ID.
  - No HTML descriptions are rendered unescaped unless sanitized/plain; `show_student.html` falls back on non-plain descriptions or delegates to the existing safe description path.
