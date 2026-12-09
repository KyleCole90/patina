# w20 accounts-shell (slot 17)

Area: `routes/accounts`, `routes/registration`, `routes/sis_jobs` and the page
shell (`page/`). Worktree base `b6cc6d6f42a`.

`Fallback(` sites in the area: 536 before, 530 after (accounts 211 -> 216,
registration 91 -> 91, sis_jobs 66 -> 56, page 168 -> 167). Several of the
unregistered routes ported here add narrow Fallbacks of their own (an
attachment on a course report, a configured LearnPlatform or app center
plugin), so the count drops less than the work done.

## What changed

Commits: `fe9928de369` (ctx), `f856306c19b` (accounts), `a815c0fa6f6`
(progress), `df1452f9078` (sub_accounts#edit), `3d20994eeb0` (harness),
`f3a21d01550` (error_pages 401) and `4d1b2122a68` (page). The power cut
stopped the page commit before it landed; the landing worker merged it onto
rust-port on Dec 9, keeping HEAD's `large_roster` and `dashboard_url` beside
it. Its `let user_context = viewer_context(..)` in `layout::render` was
shadowed by an older binding, so it was dead code and was removed. The global
nav tools pick the viewer's tools only when `@context` is empty and the page
has `user_current_context` or `current_context` in its env; a page whose
only context is `context_asset: user_<id>` still gets the root's tools.

- `fe9928de369` web: `Ctx.observed_user_cookie` (a `k5_observed_user_for_*`
  cookie), the shared piece the page shell needs.
- page: global nav `required_permissions` per page context. The shell now
  keeps the visibility-filtered candidates and checks their permissions on
  the page's `@context`: course, account and group shells ask their own
  policy, a page whose context is the viewer (`user_current_context` or the
  `user_<me>` asset) asks the User policy, else the domain root. This
  removes the "global_navigation tool required_permissions in a context"
  proxy (8 check-suite hits) and lets `/calendar` and `/profile/settings`
  render with such tools. The active tool gets
  `ic-app-header__menu-list-item--active` (`current_page?`), the profile
  gets the Observing tab (`insert_observer_tabs`), and the observer guard
  only falls back when Rails would show the picker outside a course. (My
  `active_path?` port was dropped for 3eb615d249e, which landed the same.)
- page: the 401 page for a browser-like `Accept` outside an XHR (jQuery's
  `application/json, ..., */*`), which Rails renders as HTML; a non-XHR
  `.json` path still falls back.
- registration: my `terms_of_use` / `privacy_policy` port duplicated
  2e4e25e648f (`routes/misc.rs`, same behavior) and was dropped; its
  request fails the guard (two routes for one path panic at startup).
- accounts:
  - course_reports `show`, `last` and `create`, with a new
    `db::course_reports_rows`. `last` with no report writes Rails'
    NoMethodError ErrorReport and still answers `{}`, without the
    enrollment activity bump. `serialize type: Hash` stores `{}` as NULL.
  - brand_variables (api, account and course), app_center apps (account and
    course), and the four learn_platform routes.
  - alerts refuse a non-JSON request with the context's 401 page.
  - A String or Array where `alert`, `account_notification`,
    `shared_brand_config` or the report `parameters` expect a hash raises
    Rails' TypeError or NoMethodError.
- sis_jobs: a progress whose context row is gone raises
  `grants_any_right?` on nil (10 sites).
- web: `sub_accounts#edit` is ActionNotFound (routing 404).
- scripts: `rust/scripts/accounts-shell` gate 1 harness (`run.sh shell|api|reports`).

## Gates

- Gate 1 (slot 17, HTTP and full DB diff, logged out and refused users):
  api 39/39; reports 49/53, where the 4 are admin 500s still answered by
  Rails ("500 page in a context"), whose ErrorReports differ only in
  `HTTP_X_FORWARDED_FOR`; shell: only whitespace (course home, courses
  index templates of other owners), the known users#show Casablanca offset
  (w16-users-a) and Rails-varying `updated_at`.
- Gate 2 (rust and external, slot 17, 10 files: integration external_tools
  and assignments, API account_notifications, account_reports, progress,
  shared_brand_configs, selenium profile, application, admin_sub_accounts,
  new_navigation): rust 177 passed / 16 failed, external 178 / 15; 15
  failures are shared. Rust-only: `spec/integration/assignments_spec.rb[2:2]`
  (download submissions button with a concluded student), on the
  assignments show page, not touched here; not in the check suite.
- Gate 4: mutant dropping the course report owner check; gate 1 flags
  `show other` for the teacher and student (200 vs 403).
- table_tests pass.

## Left, and why

- "500 page in a context" (`page/error_pages.rs`): every HTML 500 raised
  inside a context still goes to Rails, because Rails' page carries the
  context's `js_env`. Porting it needs that page rendered per context
  shell; not started.
- sub_accounts#update (Account save callbacks), plugins index/show/update
  (the Canvas::Plugin registry), LDAP config, page-template translations and
  the asset-manifest lookup, the w19-time-c account settings items: not
  started.
- Feed refusals (courses, forums, topic_entries feeds) render the 401 page
  in the context with its navigation; left.
- The "page past i64" Fallbacks: Rails answers a 200 there; left.
- Incident: a first gate 2 run used the main checkout's stale
  `parallel-specs.sh` (no `SLOTS`) and ran on slots 1-8, dropping and
  recreating `canvas_test_1..8` and their containers. Reported at once; the
  coordinator had those slots re-seed. Results from that run were discarded.
