# w16 page-parity2 (slot 3)

Start 2026-12-03T07:00Z at 62d7e29d671.

## Commits
- 164e294cdc0 shared: scoped tool tabs (`ToolScope`, `scope_tool_tabs`), `LoadOpts.defer_badge` + `CourseShell::set_badge`, horizon reorder tabs, DB rows (participant `show_pinned_entries`, unfiled folder `locked` NULL + touch, `course.submissions` grade summary, account-user helper)
- 4fa1b21d321 tabs API: course/account/group/user tools from every scope; removes the LTI 1.3, placement options, sub-account and user admin tool fallbacks
- 9863c17d291 courses#show: modules menu tools / MODULE_TOOLS in Rust; badge only once authorized
- 2d351ff4b0d page fixes: 401 cookie scripts, csrf/utf8 inputs, quiz edit blank values and `unanswered`, rubric/outcome markup, outcomes and speed_grader AUA, grading settings root ids, SIS input
- 30bf9f34332 page gate: 826 cases (ap, sap, tp, tap, sp, op, anon x course/user/account families, plus K-5 and horizon courses)

## Gates
- Gate 1 (`pages_diff.py`, HTTP + full DB rows): TOOLS=1 780/826 identical (470 served by Rust), TOOLS=0 770/826 (503 by Rust). Start of work: 700/826.
- Gate 2 (both-modes, 11 files, 257 check-suite examples): rust 0 failures; external 2 failures (courses_spec, course_settings_spec), not ours. Rubric, quiz edit, banks and tabs rerun after final fixes: 69/69.
- Gate 4: `tools.clear()` in course tabs (own target dir) fails tabs_api_spec.rb:234.
- Mask added: users rows whose only change is updated_at. Rails' `touch_context` uses `@@skip_touch_context ||=`, so one skipped save stops touches for the whole process. Two Rails runs differ here.

## Left (38 Rust-served diffs at TOOLS=1), and why
- quiz edit, all roles: more markup gaps, plus the 401 ENV (new_math_equation_handling, JWT)
- rubric show: further markup gaps
- K-5 course c6 home: TABS order and wiki creation
- sap/op 401 cookie script on course users, announcements, and group users/files/announcements: the per-action js_env order isn't modeled yet
- grades order (op/sp): heap order after earlier writes differs between the sides
- /profile/communication: Rails writes `preferences` "--- {}\n"
- dashboard-sidebar for observer and anon
- discussion new/edit for student and observer
- anon sub-account authentication_providers: Location
- Proxied: calendar/calendar2 (score rows), K-5/horizon settings
