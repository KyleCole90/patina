# Wave 7: courses (slot 9)

Ran from 20:29 to about 22:40 UTC. I worked on one target, the unregistered `GET /courses/:id/settings` (124 proxied requests at cp6). It is not committed. My commits failed: the first hit concurrent HEAD moves, and the retry aborted inside the hooks with "Aborting commit due to empty commit message". By then the timebox was over.

## Saved in /scratch/wave7-leftovers/courses/
- `settings_html.rs`: the wave 6 draft, repaired. It compiles, and gate 1 shows parity.
- `courses_settings_rows.rs`: a new db module.
- `worktree.patch`: two lines in `routes/courses.rs` (the `mod settings_html;` line and the route) and the `pub mod courses_settings_rows;` line in `db/src/lib.rs`. Register the lib.rs line with `register-line.sh` after committing the db file.
- `scripts-courses/`: the gate 1 setup and diff scripts for this page. The tracked `rust/scripts/courses/` files from earlier waves are unchanged. Merge these under new names.
- `g1.txt` and `g2.txt`: the gate outputs.

## Gates (worktree at 107046b85ad plus this work)
1. HTTP parity: 12 of 12 identical. The check compares status, headers, ENV, and the DOM of #content, #right-side, #breadcrumbs, and #section-tabs. The cases are teacher, admin, section-limited TA, student, observer, outsider, logged-out, an unpublished course, a course with dates, license, locale, and SIS ID set and a hidden tab, and a 404.
2. Specs: 69 check-suite ids from course_settings, grading_standards, and blueprint_course_settings, run in external and rust modes. Each example that failed only in rust mode passed when rerun alone: 1:5:3, 1:5:4:1, 1:5:10:2, 1:6:9, 1:7:6, 1:11:2:3, 1:5:4:2, 1:6:5, and 1:6:7:3. course_settings_spec[1:6:6] fails in external mode too, so it is not caused by this port. Two real bugs were found and fixed: `unpublishable?` and the RQD "changeable" logic.
3. Served by Rust during gate 2: 49 rust, 12 proxied. The proxied requests were k5 user (7), custom course roles, self_enrollment, horizon/homeroom, and javascript_csp.

## Fallbacks kept (Rails is ambiguous, or the case is unported)
Section-limited roster (counts use `users_visible_to`), custom course roles, crosslisted or moved sections, sections with the same name, more than one student term override, more than 500 subaccounts, any horizon_account setting, root self-registration, self_enrollment_code, a grading standard owned by another context, unmapped or external nav tabs, and the `course_settings_navigation_react` flag. With that flag on, the React nav save got a CSRF 422 when Rust rendered the page. I did not find the cause; check the token or the cookie.

## Security
The page requires `read_as_admin` before any other work. Otherwise it falls back, and Rails returns 401. Role counts are served only at `:full` visibility. Request-derived text is HTML-escaped.

## Remaining (cp6)
courses#show classic modules (93), courses#create (36), update complex field (26), show stream/tools (25), update web form (19), and the rest of the courses rows in fallbacks-by-area.tsv.

## Shared code
None committed.
