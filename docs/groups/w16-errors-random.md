# Wave 16: errors-random (slot 7)

| Start UTC | End UTC | Rust added (crates) | Commits |
|---|---|---|---|
| 2026-12-01T04:46Z | 2026-12-01T10:32Z | +370 / -33 | `a4007873777`, `42efdcff296`, `4b676197d18`, `598015f41ba`, `e59293b4d78` |

Gate scripts: `rust/scripts/errors-random/run_gate.sh NAME` (twin fixtures; side `a` is Rails, `b` is Rust, `a2` is Rails again for the random case).

**Ported** (cp15 requests moved: 15)
- `4b676197d18` (8): group category create/update with `split_group_count` runs `distribute_members_among_groups`: the same `groups.active` and `users_not_in_groups` SQL (no ORDER BY), the water-level allocation (unit tests), shuffled members (rule 3), a touch of every group. Auto leaders, the join notification, due-date recompute and a running progress still fall back before any write.
- `42efdcff296` (3): custom column data bulk update with no data (2) and enrollments index with an unknown role (1) write Rails' ErrorReport and answer 400 with `error_report_id` (`routes/raw_request.rs` keeps the request for the row).
- `598015f41ba` (2): locking a graded topic before its due date answers 500 with the ErrorReport (team vice), before any write; the graded update whose topic dates the assignment dates null stops falling back.
- `e59293b4d78` (2): file_session: a session voided by a later logout (Rails compares the cookie's whole seconds with the logout's microseconds, for the session login and the test header) gets `invalidate_session`'s fresh session and 302 to /login.
- `a4007873777` (shared, own commit): `api/error_report.rs` prints `name[]` arrays as Rails does and adds `log_team` (`inst.team` from `config/teams`).

**Gates** (final build on `7b19454d52b` plus these changes)
1. Parity: split 8/8, with DB rows a = a2 = b (group sizes, members placed once, memberships, touches); fs 3/3; ccd 4/4 and role 4/4, with ErrorReport rows equal after masking request_id, hostname, pid and the Mime hash; lock 2/2, rows equal; graded dates 3/3, rows equal. Masked fixture noise: twin ids and names, lti uuids and the `secure_params` JWT signed over them, setup timestamps, the author's anonymous_id.
2. Check-suite ids, rust and external: group_categories 70, custom column data 17, enrollments 221, discussion_topics 245, authorization/application 2, login_logout 10, sign_in_page 11, files_toggle 6, all passing in both modes. files_toggle `:85` (logout then login in the same second) failed once in each mode.
3. Served: the target examples ran 90 requests, all `served="rust"`, 0 proxied; both file_session requests in files_toggle went to Rust.
4. Negative control: dropping the distribution on create fails exactly group_categories `:305`, `:201` and `:223`. Reverted.

**Left**
- `inline_view` POST (3, unregistered): the test env turns forgery protection off (Rails answers 200 `{ok: true}` without a token), so the spec's 422 isn't CSRF. Rerunning the three examples Rails-only never sent the ping. The draft AUT page is in `/scratch/wave16-leftovers/errors-random/inline_view/`.
- `account users include_deleted_users` (1, not in the check suite): Rails' 500 is `PG::UndefinedColumn users.delete_me_frd`, a test-DB schema drift. Matching it needs Rails' exact SQL text.
- Not done: making `auth.rs` void sessions on the logout's exact second everywhere. It breaks files_toggle `:85`, because Rust's login pages don't reset a voided session the way `invalidate_session` does. So the rule stays local to file_session.

**Shared changes**: `api/error_report.rs` (own commit); `routes/raw_request.rs` plus a `mod` line; small hunks in enrollments, custom_columns and discussions (their owners' files). No new dependencies.
**Slowed by**: 15-25 minute release builds; inline_view's 422 couldn't be reproduced.
