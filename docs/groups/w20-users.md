# Wave 20: users and dashboard

Area: `routes/users*`, `routes/dashboard*`, the layout's `dashboard_url`,
career user experiences.

## Commits

- a9b46dca9d7 serializers: avatar_location with file_association_access
- c32b34ef334 page: the layout honors a custom dashboard_url
- bffd497b058 scripts: users-w20 gate 1 flows
- 6c758ecfcd1 docs: w20 users report
- 632ce162bf5 users: show, grades, career experiences, edit

The power cut stopped requests 3, 5 and 7-13 before they landed. Only the
worktree's final state survived, so the landing worker merged that state
onto rust-port on Dec 9 as the single commit 632ce162bf5. 0db8dec0e85
had already landed the Manually-Created Courses account's cache job, so
the landing worker kept HEAD's version and dropped this worker's copy
(`invalidate_new_account_caches`).

What they port:

- users#show: enrollment states, group memberships, pronouns, time zone,
  sortable name, the Split Merged Users link, the See Outcome Results
  link, linked observers, the viewer's course nicknames, the pairing code
  mount, delegated auth providers beside Canvas, several logins, login
  history (in the viewer's zone, as are the login JSON times),
  `CONTEXT_TIMEZONE`, the pronouns on the Message button, and names with
  punctuation or non-ASCII letters.
- users#grades for another user (observers, teachers, admins). The teacher
  bucket is teacher or TA only.
- `/?become_user_id=` and `as_user_id` on the dashboard.
- The Manually-Created Courses account write (`stuck_sis_fields`, the
  `invalidate_inherited_caches` job) and dashboard card wikis.
- users#edit answers routing's 404 with no cookies, like Rails.
- Career user experiences: create and destroy (`routes/gated.rs`).
- The profile API: `login_id` order, a blank `sortable_name`, and the
  avatar URL.

`Fallback(` in the area: 513 before, 507 after (worker base). On rust-port,
632ce162bf5 took `routes/users*`, `users_rows.rs`, `routes/dashboard` and
`gated.rs` from 508 to 498.

## Gates

Gate 1 (`rust/scripts/users-w20/run.sh <set>`, slot 10):

| Set | Identical | Remaining differences |
|---|---|---|
| show | 28/28 | none |
| showx | 13/13 | none |
| career | 12/12 | none |
| dash | 10/16 | `_csrf_token` (shared, below) |
| grades | 12/16 | `_csrf_token`; a Rails enrollment-order flake |
| avatar | 9/15 | `_csrf_token` |

Gate 2 (external and Rust modes): users_api, user_profiles_api, dashcards
and profile fail the same examples in both modes. Dashboard, planner,
people/users, global_grades and admin_avatars have 0 failures.
security_spec has 4 more failures in Rust mode (remember-me logins); the
baseline binary fails them the same way.

Gate 4: inverting the career check gives 1/12 identical; inverting the
split condition gives 10/13; hiding a single observer gives 26/28; login
history in UTC instead of the viewer's zone gives 10/13; URL-escaping the
Message link's name gives 11/13; the newest login as the aggregated last
login gives 11/13; ignoring the nickname gives 9/13; skipping the
student-enrollment check for the pairing code gives 12/13; inverting the
delegated-auth class gives 9/13.

Write safety: 0 fallbacks after a write.

## What is left, and why

- The `_csrf_token` cookie. Rails `load_user` re-sets it on every response,
  redirects included; Rust sets it only when the layout renders. This is a
  shared fix in the session code, not in this area.
- users#show still falls back for SSO or other-root logins, an observer
  with no login, avatars, a root `password_policy` or
  `admins_can_change_passwords`, and
  temporary, linked or fake-student enrollments.
- users#show shows a course's name where Rails shows an elementary
  course's `friendly_name` (`alt_name`). This predates the wave.
- The notification "dashboard feed type": left to calendar-notify.
- Bookmarks belong to rubrics-misc. Their update key order and the
  create-with-no-name path still differ from Rails; noted in their LOG.
- Course home: keyboard_navigation whitespace and OBSERVER_OPTIONS pronouns
  and badge_counts. These predate this wave.
