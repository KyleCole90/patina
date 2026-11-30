# Wave 14: routes-tail (slot 14)

Ported 11 of my 19 cp13 reasons (15 of 24 requests); 0 fallbacks left for them in gate 3.
- `2d8d7d1a46e` shared api: Rack's nil for a key with no `=` (`student_id` form POST; `non-numeric student_id` 1). The `Link` header still lists a nil `x[]` that Rails drops; this was already wrong before.
- `0ff2a017a51` shared api: `api::find::user_id`, `api_find(User)` by SIS-style ids, `self`, `hex:`, `uuid:`. An ambiguous id or `lti_user_id` falls back.
- `2f06fc5b9c3` auth: `as_user_id` by SIS id (`non-numeric as_user_id` 3). A merged target's 401 names `merged_into_user_id` when the caller may read the user; `check_accounts` asks the active user it was merged into (1). page_views finds its user the same way (`sis or special id lookup` 1). `routes::auth` is `pub(crate)`.
- `f146bdfe2e6` serializers: `include=uuid` on admins (1); `current_grading_period_scores` on course users and on user show (2; `Need::current_period_scores`, Unported when not loaded); `restrict_quantitative_data` on (1); Student View enrollments use the real user's locale through `courses::english_for` (1).
- `9fd0889ae7b` progress `TimeWithZone` in UTC (2; other zones fall back); any zoneinfo area/location zone for `default_time_zone` (1); a `session_token` login with a pending out-of-band OAuth2 redirects to confirm (1). Gate scripts are in `rust/scripts/routes-tail`.

Gates. These ran on a build of `02b01d3a1b5` plus my changes.
1. HTTP parity: asuser 52 of 52 identical (SIS/hex/login/uuid/lti ids, deleted, other-root, merged user for site admin, admin and teacher, page_views); misc 46 of 46 identical (uuid, period scores for teacher, student and admin, rqd, progress, Student View enrollments, 9 zone PUTs).
2. Check suite: rust mode had 0 failures in 1171 examples: auth 34, admins 34, courses 427, context_module_items 121, gradebook_anonymous_moderated 12, student_planner 45, k5_course_dashboard_teacher 30, users_api 274, accounts_api 194. External mode, same ids: 0 failures.
3. Served by Rust: 2205 of 2253 log lines were served by Rust. The 48 fallbacks belong to other areas (`content_tag locked_for` 3, `batch_update sis` 3, ...).
4. Negative control: I mapped `sis_user_id` to `integration_id`. Gate 1 then failed 7 of 52 cases (as_user_id 200 became 401; page_views 200/403 became 404). auth_spec still passed: its fixture gives both ids the same value. I reverted the change.

Left:
- Blockers: `insufficient scopes on access token`, `CSRF token`, `become_user_id masquerade confirmation`. Rails writes an ErrorReport row with a backtrace, and its `error_report_id` appears in the response.
- `due_at for an observer` (2): needs `observed_student_due_dates` and the observer path of the override applicator.
- `file_preview rendered template` (2): `no_preview` is `_head` + a styled `<body>` + `_foot`, and the action runs as an API `Call`. It needs a page-layout hook, in files-eportfolios' `files.rs`.
- `global announcements to render` (1): `shared/account_notification` partials and `for_user_and_account`.
- `api_user_content` (1): the full rewriter lives in `web`, and the `serializers` crate can't call it.
- `session eportfolio_ids` and `verifier writes session` (1 each): eportfolio session writes with a random `permissions_key`, left to files-eportfolios.

Cost: 2026-11-30 ~05:30 to 14:40 UTC. Rust +394/-60 in `crates/`, scripts +188. Shared-layer changes: `api/params.rs`, `api/find.rs`, `auth.rs`, `session.rs`, `routes/mod.rs`, `courses::english_for`, serializer `Need`/`Rows`/`Opts` fields. What slowed me: release builds of 30 to 45 min in the shared build queue, and about 1h in the commit queue. I used `git stash` once to rebase, before the coordinator's rule against it; the pop restored only my own changes.
