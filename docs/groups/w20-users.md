# Wave 20: users and dashboard

Area: `routes/users*`, `routes/dashboard*`, the layout's `dashboard_url`,
career user experiences.

## Commits

Commit requests, in queue order. The SHAs are in `git log` once they land.

1. serializers: avatar_location with file_association_access
2. page: the layout honors a custom dashboard_url
3. users: show, grades, career experiences, edit
4. scripts: users-w20 gate 1 flows
5. users: show split and outcome links in Rust

What they port:

- users#show: enrollment states, group memberships, pronouns, time zone,
  sortable name, the Split Merged Users link and the See Outcome Results
  link.
- users#grades for another user (observers, teachers, admins). The teacher
  bucket is teacher or TA only.
- `/?become_user_id=` and `as_user_id` on the dashboard.
- The Manually-Created Courses account write (`stuck_sis_fields`, the
  `invalidate_inherited_caches` job) and dashboard card wikis.
- users#edit answers routing's 404 with no cookies, like Rails.
- Career user experiences: create and destroy (`routes/gated.rs`).
- The profile API: `login_id` order, a blank `sortable_name`, and the
  avatar URL.

`Fallback(` in the area: 513 before, 507 after.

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
split condition gives 10/13.

Write safety: 0 fallbacks after a write.

## What is left, and why

- The `_csrf_token` cookie. Rails `load_user` re-sets it on every response,
  redirects included; Rust sets it only when the layout renders. This is a
  shared fix in the session code, not in this area.
- users#show with linked observers: the `users/observers` partial is still
  proxied.
- The notification "dashboard feed type": left to calendar-notify.
- Bookmarks belong to rubrics-misc. Their update key order and the
  create-with-no-name path still differ from Rails; noted in their LOG.
- Course home: keyboard_navigation whitespace and OBSERVER_OPTIONS pronouns
  and badge_counts. These predate this wave.
