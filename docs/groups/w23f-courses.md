# Wave 23 finisher: courses (slot 9)

Landed the wave 23 courses leftover (`/scratch/wave23/courses/left.patch`)
in one request, since its pieces share helpers and were gated together.

- 27504965fa6 serves the logged-out public course home (the last
  out-of-suite course proxy, `integration/course_spec` GET /courses/:id),
  course settings, index, syllabus, self-enrollment, roster and section
  pages, and account course create, batch update and enroll_users writes.
  Shared changes: `RubyValue::UInt` in canvas_core::yaml, numeric/SIS ids
  in api::find and db api_find, the horizon-account check in
  page::context (inherited setting plus `horizon_course_setting`), the
  WebZipExport type in modules_html_rows.

## Counts

- Literal `Fallback(`: courses 270 → 184, enrollments 20 → 17,
  combined 290 → 201. The commit adds no `Fallback(` outside these files.
- cp22 proxied: in suite 0 → 0. Out of suite 2 → 0 (media landed in
  ad94d1215f1; the anonymous course home now runs in Rust).

## Gates

- Gate 1 (both servers, full DB rows): course_home 20/20 identical,
  course_writes 28/28 identical, course_flags 69/85 identical; 133/133
  served by Rust, 0 row diffs, 0 panics. The 16 flags diffs are markup
  whitespace (same parsed DOM) or tie order that Rails leaves to the
  database or to Ruby's unstable `sort_by!`: SECTION_LIST on module homes
  (Rails runs an unordered query; `page_env_store::active_course_sections`
  orders by id), two sections both named "Alpha" on settings, and
  accessibility-sorted course index ties. The wave 23 run had Rails
  returning id order for the same cases.
- Gate 2, Rust mode, check-suite ids of the 89 spec files plus
  write3.specs (Rails-only baseline from the wave 23 run, same Rails code):
  3,295 examples. Failures: people_settings_spec:369 (stale element,
  20/20 on rerun) and course_modules2_selective_release_item_assign_to
  (one focus example per run, a different one each time; client-side).
  Integration course_spec + users_controller_spec: the same 4 failures as
  Rails alone. The last batch's Rust log: 24,378 served by Rust, 0 proxied.
- Gate 4: `viewer = Some(me)` on the anonymous home was caught (public
  home leaked OBSERVER_OPTIONS); the reverted build is byte-identical to
  the gated binary.
- Write safety: only the 3 existing bookmarks warnings.

## Left

Nothing from the patch; no leftover patch. The 201 remaining sites are
the ones wave 23 listed: notifications (calendar-dash), LTI navigation
(lti-tools), K5 (pages-k5), roster auth (users), grading and pace
callbacks (grading), and course and enrollment lifecycle work (courses).
