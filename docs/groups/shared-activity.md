# Wave 4 shared piece: enrollment recent activity & callback audit (slot 1)

**Built.**
1. Shared `Enrollment::RecentActivity` hook: `canvas_db::recent_activity` (`ContextEnrollment`, active course/section lookup, `find_context_enrollment`, `record`), `crates/web/src/activity.rs` (`ActivitySlot`, `activity::layer` inner to `conditional::layer`), and backwards-compatible `Ctx::context_enrollment` in `crates/web/src/ctx.rs`. Zero route group files edited.
2. Matches Rails `ApplicationController#update_enrollment_last_activity_at` + `Enrollment::RecentActivity#record_for_access`: status <400 & non-proxied, course/section context & `get_context` exclusions (`enrollment_invitation`, `activity_stream/summary`, `courses#show/update/destroy/update_settings`, `assignment_overrides`, deleted enrollments), `Course#enrollments` ranking (`state_by_date_rank_sql` + `type_rank_sql`), `Setting` thresholds (120s/600s default, Ruby `to_i`), multi-enrollment `MAX(total_activity_time)` + locked-in-order `FOR NO KEY UPDATE` without touching `updated_at`.
3. Callback audit in `rust/docs/backlog.md`: audited 12 `ApplicationController`, `AuthenticationMethods`, `Api`, Rack `RequestThrottle`, and `BaseController` DB/Redis writes. Already ported: `AccessToken#used!`, `set_badge_counts_for` (courses). Proxied: token session init, OTP, `Account.default`, HTML `page_views`. Action-specific: `log_asset_access` (71 actions). Unobserved by check suite: API `page_views`, `PseudonymSession#save_record` (`last_request_at`), `RequestThrottle` Redis keys, cookie-only locale/tz/flash. No other shared callback has check-suite-observable unported writes. Note: `courses/misc.rs:285` fallback (`update_course_activity on ping`) can now be lifted by `courses`.

## Gates (HEAD `60e12e809c7` musl build, slot 1)
1. **Unit & differential**: `recent_activity` 3/3, `activity::tests` 3/3, `table_tests` 1/1. `rust/scripts/activity/diff.sh`: **21/21 identical (0 diffs)**, 21/21 `served="rust"` (first access, <2m throttle, 3m increment, 30m cap, multi-enrollment MAX, custom `Setting` thresholds, section route, SIS course ID, HTML course page, plus 8 negative-control requests).
2. **Check suite** (both modes, check-suite ids): `enrollments_api_spec` 221/221 ext & 221/221 rust; `courses_api_spec` 427/427 ext & 427/427 rust; `courses_spec` 11/11 ext & 11/11 rust; `course_sections_spec` 19/19 ext & 19/19 rust (**678/678 both modes, 0 failures**).
3. **Served by Rust** (Gate 2 log): **630/1021 all (61.7%)**, **251/551 course-context (45.6%)**; 0 `ERROR`, 0 `recent_activity` warnings. Top course-context fallbacks: `log_api_asset_access on a token request` (39), `course update event/offer` (21), `course update complex field` (19), `sections#show HTML page` (19), `UserSearch.for_user_in_context` (14).
4. **Negative controls**: 8/8 non-recording requests in `diff.py` (404, 403 unpublished course, `/users/self/enrollments`, `GET /api/v1/courses/:id`, skipped `activity_stream/summary`, `assignment_overrides`, `PUT /courses/:id/settings`, deleted enrollment) wrote no activity. Disabling `recent_activity::record` in `activity.rs` failed `diff.py` (exit 1, 21/21 steps failed); reverting restored 21/21 identical.

## Cost
| | |
|---|---|
| Wall clock (UTC) | `2026-11-24T08:31:44Z` to `2026-11-24T10:00:00Z` |
| Ruby lines covered | ~111 (`app/models/enrollment/recent_activity.rb` 96 + `ApplicationController` activity/enrollment lookup ~15) |
| Rust lines added | +881 in crates (`crates/db` +487, `crates/web` +394), +651 in `rust/scripts/activity/` |
| Commits | `cf67bbafec6`, `49b2483f1fd`, `f443a00c625`, `1a0f12d4791`, `05946833123`, `60e12e809c7`, `7949e51a48b` (+ this report) |
| Shared changes | `crates/db/src/{recent_activity.rs,lib.rs}`, `crates/web/src/{activity.rs,ctx.rs,lib.rs}`; 0 route files edited, 0 new deps, `Cargo.lock` untouched |

**What slowed me:** Heavy `.git/index.lock` / `commit-guard.sh` contention across 14 parallel wave-4 workers (multi-minute waits per commit).
