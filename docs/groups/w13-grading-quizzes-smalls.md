# Wave 13: grading-quizzes-smalls (slot 8)

2026-11-29 17:00 to 22:40 UTC, base `fa927d34cd4`, final gates on `9916d87ce21` plus my changes. 4 commits, about 24 cp12 proxied requests moved.

## Commits (cp12 requests moved)
- `675397acfaf` shared `session.rs`: `rewritten()` edits and reseals the session cookie; `without_flash` now uses it (same output).
- `9ae8cef4e8e` + `dfac91ca719` new `routes/microfrontends.rs`: `release_tag_override` set (GET) and clear (DELETE, or POST `_method=delete` from `button_to`) on an existing session (1 of 4 in specs; see below). `dfac91ca719` adds the `mod` and `merge` lines to `routes/mod.rs` with `commit-paths.sh`, not `register-line.sh`: that script runs `git commit -- file` in the shared checkout, whose index and working tree are stale, so it would have committed an old `mod.rs`.
- `c683bc38db1` area: `gradebook_csvs#create` JSON params (6); lti_apps `launch_definitions` while masquerading (3); `resource_selection` homework launch with `assignment_id` (2), with Rails' literal `$Canvas.assignment.pointsPossible` for nil points; submission comment `media_comment` in API reads (3); `peer_reviews#allocate` lock messages in UTC (2); rubric peer review runs `PeerReview::SubmissionCreatorService` (2); anonymous grading period reads get `require_user`'s 401 (2); sessionless assessment launch 404s an id `api_find` can't match, `""` included (1). Public and email_only tools in `resource_selection` now fall back: their email, `user_image` and api domain were wrong before.

## Gates
1. Parity (`rust/scripts/grading-quizzes-smalls/`), final build: gradebook_csv 11/11, resource_selection 19/19, media_comment 13/13, allocate_lock 10/10, rubric_pr 10/10 (rows: requests, peer review submission, versions), mfe 7/7 (each server's cookie rendered on Rails), gp_anon 11/11, sessionless 10/10. The refused cases are included (outsider, unassigned reviewer, teacher, anonymous).
2. Specs, check-suite ids, external vs rust, 0 failures in both modes: submissions_api 403, peer_reviews_api 58, assignments_peer_reviews_student 54, assignments_admin 4, quizzes_teacher_students 2, assignments_submissions_teacher 7, assignments_submissions_student 36, k5_course_dashboard_teacher 30, gradebook 54, gradebook_a11y 70, external_tools_api 55, grading_periods_api 5, microfrontends_release_tag_override 3. gradebook_grade_detail 84: external 0, rust 2 (`[1:1:1:9]`, `[1:1:4:1]`, grid cell not found; same requests as passing neighbors), 3/3 green on rerun.
3. Served: first run 2993 rust / 21 proxy. In those runs Rust served every request to my routes (csv 6, launch_definitions 36, allocate 57, rubric 2, resource_selection 2 after the nil-points fix, grading_periods 7, sessionless 20) except the override GETs that arrive with no session cookie (3).
4. Negative control: "locked until" changed to "locked till" fails `peer_reviews_api_spec.rb:573` and allocate_lock 6/10 (only the 4 UTC unlock cases). Reverted.

## Left
- Real blockers: lti_apps bookmarked pages (4, ICU sort keys); custom column `BadRequest` (2) and `/api/lti/authorize` (2): ErrorReport with a Ruby backtrace; `tool_proxies/:id/update` (4): CanvasHttp ack to the tool plus `ToolProxyService`; turnitin (3), canvadocs (2), lockdown browser (3), VeriCite (1); `resource_selection` ActivityAssetProcessor (1, LTI 1.3 launch).
- Not done: override GET without a session (3: Rails mints a new session, contents unmodeled); `launch_definitions` with no Site Admin account (3: Rust doesn't create it); grade_summary admin without score_statistics (1); provisional publish outcome results (1); LTI2 `originality_report` POST (2) and the KaTeX font routing 404 (1); allocate in a non-UTC zone.
- Not mine: the shared `routes` tail (`non-numeric id`, `api_find`, `course locale`, other `masquerading`) lives in users, outcomes, courses, modules and assignments files.

## Cost
Ruby covered: 49,800 raw / 31,091 code lines (quizzes, lti, submissions, gradebook, speedgrader, grading-config). Rust +480 / -29 in `crates/`, scripts +774. Slowed by ~15 min release builds and a both-modes run I started as `( ... ) &`: its compose containers outlived the shell and overlapped the next run (deadlocks, 276 false failures).
