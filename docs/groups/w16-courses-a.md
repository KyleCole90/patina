# w16 courses-a (slot 4)

2026-12-03 12:05 to 15:28 UTC. Log: /scratch/wave16-leftovers/courses-a/LOG.md.

**Fallback( sites in routes/courses (+ courses.rs): 702 before (base 4fa1b21d321), 534 after.**
The first count covers HEAD at the start, and the second covers HEAD after these commits.

## What changed
- `fa869bb748c` shared: `api::find::course_id_in` (a page's api_find), `api::find::plain_id`
  (accounts and groups without SIS ids), `page::error_pages` RecordNotFound 404 page (no ErrorReport,
  XHR JSON body), `#[derive(Clone, PartialEq)]` on `CourseUpdateFields`.
- `0914cb0e244` courses (167 sites), grouped by reason family:
  - 102 failed statements, pool errors and flag lookups (`db tx`, `course audit insert`, `insert_course`,
    `feature flag lookup`, ...) now answer Rails' 500 and ErrorReport via `Fallback::after_write`.
    `flag_error` sends `EvalError::Unported` to the flags crate's own reason.
  - Missing, non-numeric or deleted courses on settings, show, people, link_validator, confirm_action,
    users/prior, user_services, statistics, copy, roster_user and group user_services render Rails' 404 page.
    Users, accounts and groups in the API (tabs, courses_for_user, courses#user, progress, create,
    batch_update) return api_find's 404.
  - Update and create validations, from Rails probes: name, course_code and sis_source_id too_long 400s
    (counted in characters); an unknown license saves as "private" and audits the value given; an unknown
    course_format is cleared and audited; home_page_announcement_limit uses String#to_i with no range check;
    storage_quota(_mb) follows Course#storage_quota= (to_f, <=0 or the account default saves nil).
    An update that changes no column skips the save, as Rails does (no updated_at).
  - A page below 1 is the API's 404. A page past the end is empty (it used to fall back on overflow).
    This also fixes a usize truncation in courses_for_user.

## Gates
- Gate 1 (rust/scripts/courses-a/run.sh, slot 4, HTTP + full DB rows, logged-out/student/refused cases):
  - update_validations 22/22.
  - notfound 111/115 and pages 27/30. The 7 diffs (show/user_services whitespace and a quiz notice,
    recent_students tie order, page=1x) are identical on the pre-change binary w16-mp2-v4, so they are not
    from this change.
- Gate 2, check-suite ids, external vs rust:
  - courses_api 427/427, tabs_api 30/30, course_settings 54/54, course_statistics 2/2, people 75/75,
    courses_spec 11/11.
  - External fails 1 courses_spec example that is not in the check suite.
- Gate 4 (/scratch/cargo/w16-courses-a-neg, with the 404 status dropped): notfound falls to 28/68.
- write-safety check.py: no new flags in the touched code.

## Left, and why
- About 535 sites, mostly one-off reasons (477 single-site at the start): courses#show/settings/index page
  variants, update complex fields, enroll_users, copy_course, roster_user and student view.
- Two families were not started:
  - "student view user" (7 sites) needs a student-view session in the seed.
  - Enrollment `find` with a non-numeric id (unenroll_user and conclude_user) needs a probe of AR id casting.
- Cross-shard and sis-style account/group ids now fall back in the shared `api::find` (a real other-shard lookup).
