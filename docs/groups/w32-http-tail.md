# w32 http-tail (slot 5)

Opus medium. Four HTTP tails left after w31: the layout branches the 404
page doesn't reach, course_paces with an enrollment or section context,
users#admin_merge 401, and the unordered audit and visibility lists. Every
run was on slot 5 (canvas_test_5). Nothing was sent to an external host.

## Result

| Gate | Before (base binary) | After |
|------|----------------------|-------|
| API replay (1440 cases with the new ones) | 1367 identical, 38 unordered, 13 known, **16 differ** | 1407 identical, 20 unordered, 13 known, **0 differ** |
| HTML harness (`http-diff-html/run.sh`) | 87/87 | 87/87 |
| Layout bytes (`http-diff-html/layout_bytes.py`, new) | **10 differ** of 10 | **0 differ** of 10 |
| Fallbacks after a write | 0 | 0 |

The 13 known rows have the same causes as at w31. The DB end state differs
only on the two diffs that were already there at w31: the
context_module_progressions id swap, and error_reports backtraces.

G4: a mutant that dropped CourseSection from `PageViewSlot::set_context`
and one blank line in the footer gave 7 differ in the extra/course_pacing
replay family (all section cases) and 4 differ in the layout harness (the
dashboard footer for 3 roles, and the masquerade dashboard). The source
was then restored and rebuilt. The numbers above come from the clean
binary.

## What changed

- Layout (`layout.html`, the eportfolio `wizard_box` and left side, the
  modules keyboard nav, the 401 page's content) now matches the ERB byte
  for byte in the footer, term subtitle, crumbs gap and wizard. The new
  layout harness compares the head (up to `<div id="content"`) and the
  tail (from the last `</aside>`) for: the dashboard footer as admin,
  teacher and student; masquerade on a 404, the dashboard and course home;
  student view on a 404 and course home; and the eportfolio wizard as its
  owner and as a viewer. The CSRF token is masked.
- course_paces with `enrollment_id` or `course_section_id`: the Enrollment
  or CourseSection stays as the context (`PageViewSlot::own_context`). It
  reaches the meta header `t=`/`i=`, while page-view rows keep only
  PageView::CONTEXT_TYPES. No enrollment activity is recorded. The HTML
  index gives Rails' answers: the empty 500 with two error reports for an
  enrollment, the empty 404 (UrlGenerationError) for an unpaced section,
  the section's 401 for a student, and the 500 for a paced section.
- users#admin_merge: the refusal has no context. JSON gets Rails' 403
  body, a CSP header and `Vary: Accept`. A response with no layout from an
  action that ran now gets set_response_headers' CSP
  (`request_context.rs`).
- Grade change `linked.users` and grouped `for_students` submissions now
  send Rails' exact unordered SQL, ids in Rails' order, so Postgres picks
  the same plan.

## Unordered lists

Both lists come from queries with no ORDER BY, so Postgres returns them
in whatever order the plan and heap give. A Rails-against-Rails replay
(the same seed run twice on Rails) showed 20 of 72 grade_change cases and
1 assignment_groups case with a different order between the two Rails
runs. The order is unstable in Rails, so replay.py's `UNORDERED` rules
compare these as sets:

- `/api/v1/audit/grade_change`: `linked.users`. Rust sends Rails' exact
  statement.
- `/api/v1/courses/:id/assignment_groups`:
  `*.assignments.*.assignment_visibility`. Rust still uses its own SQL
  here.

## What's left

- admin_merge JSON for an authorized admin: Rails answers 500
  (MissingTemplate); Rust answers 406.
- assignment_visibility doesn't send Rails' SQL (compared as a set).
- error_reports can't be compared (backtraces).
- Only the layout head and tail are byte-checked; page bodies outside the
  layout are checked by page-parity.
- Not exercised: pages that provide keyboard_navigation as "true", the
  opensource linkback footer and the ONETRUST footer.
- One run (b4) showed a group sections order diff that didn't come back
  in later runs. Not investigated.
