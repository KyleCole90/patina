# Wave 23 courses, enrollments and sections


- ad94d1215f1 registers course media MP4 and handles missing Kaltura configuration.
  The Rails integration mock is process-local and fails against both external servers.
- 2dbbc6ebfd6 shares current enrollment state and role ranking, including optimistic
  saves for missing and stale state. Temporary expiration callbacks remain.
- Literal `Fallback(` in courses 270 → 270, enrollments 22 → 20, combined 292 → 290.
  No net change in touched shared files. No missing controller inventory rows.
- cp22 in-suite proxy hits 0 → 0. Of two out-of-suite hits, media now runs
  in Rust. Anonymous course home remains on Rails in the landed version (2 → 1).
  Cross-root roster was already served by 22c0dbe7b9d.

Gate 1 on the combined candidate served 105/105 without proxy, full DB rows
matched, 20/20 primary HTTP and 75/85 expanded HTTP identical. Ten markup
differences had identical parsed DOMs. Gate 4 caught the anonymous-viewer
mutation. Gate 2 covered course index, temporary enrollment, profile and
related files in both modes. Browser failures passed on full-file reruns.
Write safety found only the three existing bookmarks warnings.


`/scratch/wave23/courses/left.patch` against a9aa8c831af plus 2dbbc6ebfd6
preserves the candidate (201 sites). Course home, settings, syllabus, sections,
signup and roster need rechecking after upstream module and login changes.
Enrollment pagination lacked its final Rust batch. Create, batch and enroll
writes compiled after correcting HTTP and audit differences, pending rerun.
Remaining dependencies include notifications (calendar-dash), LTI navigation
(lti-tools), K5 (pages-k5), roster auth (users), grading and pace callbacks
(grading), as well as course and enrollment lifecycle work (courses).
