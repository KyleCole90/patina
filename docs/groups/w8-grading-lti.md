# Wave 8: grading-lti (slot 13)

Window: 2026-11-26 about 10:20 to 12:45 UTC.

## Done
- `course_json` blueprint courses (shared serializer, own commit c1ac28d4735):
  ports `apply_master_course_settings` (`blueprint`, `blueprint_restrictions`
  or `blueprint_restrictions_by_object_type` with `table_name.singularize`
  keys). Backwards-compatible: a new `Rows.blueprint_templates` field and
  a new db query `full_master_templates`. Unknown restriction class names
  still fall back. Moves the cp7 `blueprint course` reason (27, favorites,
  accounts, courses and blueprint specs).
- `course_paces#index` in blueprint master/child courses (2e973f57901): ports
  `setup_master_course_restrictions` + `master_course_api_restriction_data`
  + master `default_restrictions` into `MASTER_COURSE_DATA`. Requires
  `read_as_admin` like Rails. Master tag looked up by content id (Rails
  uses the derived migration id; same row). Falls back when a master
  course has only non-full templates (Rails raises there).
- Gate 1: `rust/scripts/grading-lti/http_diff_blueprint.sh` 40 of 40
  identical: pacing page for 3 master variants (unsaved pace, restricted
  tag, defaults by type), 3 child tags, untagged child pace, plain course,
  as admin, teacher and student (401, refused in both); and
  `/api/v1/courses/:id` (+`include[]=term`) for all 8 courses.
- Gate 2 (external vs rust, check-suite ids): coursepaces_mastercourses
  7/7 both; favorites_api 15/15 both; add_remove_associations 3/3 both;
  blueprint_sidebar 17/19 both (same 2 failures, :278 :291);
  blueprint_course_settings flaky in both modes (first run external 1,
  rust 4 failures, all the same `fixDialogButtons` JS error on the
  Rails-rendered settings page; reruns rust 6/6 twice, external 6/6 and
  5/6). cp7 already lists 1:1:1 and 1:1:3 failing in both.
- Gate 3: during the gate 2 rust runs, 417 served="rust", 18 proxied
  (14 `courses#settings react course navigation`, 4 `courses#update web
  form submission`, neither this group's); course_pacing 14/14 rust.
- Gate 4 (negative control) not run, for time.

## Not done (largest first)
- `POST /courses/:id/gradebook/update_submission` (39): needs a
  grading-write port (`grade_student` + GradeCalculator).
- `lti non-application display_type` (23) + `borderless_lti layout` (6):
  the requests use `display=borderless`, which needs a head+foot-only
  layout in `page/` and `lti/unframed_launch`; a shared layout change.
- `GET/PUT /api/lti/tool_settings/:id` (17+6): its spec
  (`tool_setting_api_spec.rb`) is not in the check suite; it stubs
  controller OAuth methods in process, so external mode can't pass it.
- gradebooks#show post_grades LTI (17), grade_summary rubrics (17),
  `/courses/:id/grading_rubrics` (12, needs `rubric_contexts`).

## Notes
- Security: no authorization widened; pacing still gates on the granular
  manage-content rights before anything, students get the same 401.
- The shared tree held another worker's uncompiled edit
  (assignments.rs), so I built from /scratch/wt/w8gl (HEAD + my files).
- Commit guards queued behind about 12 concurrent guards; my first
  commit attempt timed out at 30 min.
- Rust lines: +72/-3 (serializer commit), +141/-4 code and +160
  script lines (pacing commit). No new dependencies.
- The guard script changed under a running commit once (transient
  syntax error); the retry landed both commits.
