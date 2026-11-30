# Wave 14: grading-lti-quizzes (slot 12)

2026-11-30 08:20 to 19:40 UTC, base `ff61a72521e`, last gates on `586d1171ebf` plus the module change. 8 commits; 19 cp13 proxied requests moved.

## Commits (cp13 requests moved)
- `cc20a843b8b` provisional_grades `select` via POST `_method=PUT` (1).
- `ba7093a4e58` (shared db, no behavior change: `assignment_versions::load_table_attrs`) and `e8aef7fdfce`: provisional publish tracks rubric outcomes (1): `OutcomeTracker` (plan before writing, then write) shared with `rubric_assessments#create`; each outcome result now gets its `simply_versioned` version (new: shared-timestamp YAML; update: Rails' lazy attribute order); published assessments insert `hide_points` false as `build` does.
- `081ddb56ad4` grade_summary score details graph as Rails draws it (1): title, legacy box ends at points possible, Ruby float positions, `I18n.n` stats, admin view with no `score_statistics` row.
- `fd989367787` lti: `assignment_launch`, the LTI 1.1 HTML launch for `content_tag_redirect` (outcome params, `lis_result_sourcedid`, assignment custom fields); the HTML param builder takes the resource link and an optional placement; OAuth params in Rails' order; tool JSON keys in Rails' `only:` order.
- `586d1171ebf` assignments#show external_tool page (11) and `homework_submission` tools for students (2): lti_header, launch iframe, rubric component, tool footer and right side, ENV.
- `c53aeea9324` lti `tag_launch` (any content tag; `assignment_launch` delegates) and `c3182963470`: modules `item_redirect` for `ContextExternalTool` items (3, coordinator follow-up): launch page, lock explanation, progression, tool access log; the lock page is shared with ExternalUrl items and now omits the head cookie-consent script as Rails does.

## Gates
1. Parity (`rust/scripts/grading-lti-quizzes/`): pg_select 5/5, pg_publish 7/7 (rows, LOR versions), gs_graph 4/4 (legacy and enhanced, teacher and student), xt 12/12 (teacher, student, new tab, described and due, unpublished, homework tools, outsider, anonymous), mt 8/8 (pages, must_view progression and access rows, locked tool and URL items). Masked: OAuth nonce, timestamp and signature, tool form id, wrapper uuid (random per request); whitespace collapsed. Not compared: RubricAssessment versions, which Rails writes and Rust's create and publish never did (pre-existing).
2. Check-suite ids, both modes, 0 failures in both: provisional_grades_api 60, speedgrader_anonymous_moderated_marking 11, moderate_submissions_with_graded_rubrics 1, speedgrader_rubrics 22, speedgrader_rubric 7, speedgrader 65, moderated_marking 30, peer_review_rubrics 11, speedgrader_moderated_grading 9, assignments_peer_reviews_student 54, assignments_rubrics 33, assignments_peer_reviews 30, speedgrader_teacher_submission 22; 13 grades files (226); assignments_external_tool 10, submission_types 8, assignments_quiz_lti 2, assignment_edit 44, assignments_create_edit_no_tray_assign_to 29, context_modules_student 93, assignments_submissions_student 36, assignments 118, assignments_student 35, external_tools_api 55, content_migrations 20, context_modules_progressions 21, context_modules 49, context_modules_teacher 66, course_modules2_items_teacher 43.
3. Served: provisional and rubric routes 139/139 rust; `/grades` 145/145; no `assignments#show` fallbacks in the homework run; module items 31 rust / 1 proxied (an LTI 1.3 tool) in the last run.
4. Negative control: score details "Mean:" changed to "Average:" fails `student_grades_page_assignment_details_spec.rb:78` and gs_graph 0/4. Reverted.

## Left (real blockers)
- `lti_apps` bookmarks (4): the bookmark carries `Canvas::ICU.collation_key(name)` bytes.
- `tool_proxies/:id/update` (4): CanvasHttp call to the tool and `ToolProxyService`.
- custom column `BadRequest` (2), `/api/lti/authorize` (2): ErrorReport with a Ruby backtrace.
- LTI 1.3 launches: `asset_processors/.../launch` (1), `resource_selection complex param` (1), assignment launch of a 1.3 tool (1): random nonce, state and signed JWTs.
- turnitin (2), canvadocs (2), lockdown browser (3), VeriCite/plagiarism (1): external services.
- originality report POST with a token (2): Rails' logged-out 404 page, page-shell's `page without a login`.
- `assignments#show` quiz_lti (2): referer-based return URL and New Quizzes helpers; not ported. `external_tool no matching tool` (Rails' flash and redirect) also still falls back.
- Not mine: `submissions/show_preview HTML template` (2) and `submission_json serializer` (1) live in `routes/eportfolios.rs` (files-eportfolios).

## Cost
Ruby covered: grading/LTI/quizzes area per route-groups.md. Rust +1,576 / -327 in `crates/` over my commits, plus 503 lines of parity scripts. Shared changes: `assignment_versions::load_table_attrs` (own commit), modules `lock_explanation_page` (extracted, plus `js_env_from_view`). No new dependencies. Slowed by 15-40 min release builds under load.
