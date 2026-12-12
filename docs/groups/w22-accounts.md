# w22 accounts: accounts, registration, SIS jobs, flags, audit

Slot 17. Area: `routes/accounts*`, `routes/registration*`,
`routes/sis_jobs*`, `routes/feature_flags*`, `routes/audit*` and
`site_admin*` under `rust/crates/web/src`. The worktree started on
rust-port `e132e0b48a8`. The gate kit is in `rust/scripts/w22-accounts/`:
- `run.sh SET [seed]`: gate 1 with an HTTP and full DB row diff.
- `run-au.sh SET`: the same, with Rails restarted around the seed,
  because Rails caches notifications per process. `SEED=` picks the
  seed.
- `cases.py`, `diff.py`, and the seeds `seed.rb`, `seed_b.rb`,
  `seed_fb.rb`, `seed_au.rb`, `seed_reg.rb` and `seed_terms.rb`.

`diff.py` can carry a session across requests. A case with the header
`x-w22-session-from: PATH` first GETs PATH logged out, then sends that
session cookie, which is how `session[:return_to]` gets tested.

## Commits

- `2a7fc3af8c0`: account CSP settings, `accounts#update` error answers,
  and feature-flag hooks.
- `e40bbe22920`: `communication_channels#confirm`: the failure page and
  the login redirect for a registered user. It also brings
  `sub_accounts#create` to parity with Rails.
- `13145678d26`: JSON answers for `sub_accounts`. A raise before the
  context is loaded gets Rails' error page.
- `871ca1303b5`: the `sub_accounts` index search.
- `5a4afe580fc`: `accounts#update` `turnitin_host` (`CanvasHttp`
  validation and host), and an encrypted `turnitin_shared_secret`.
  `external_integration_keys` given as a hash is a no-op.
  `force_dashboards` enqueues the dashboards job. A raise inside
  `respond_to` before the format is chosen keeps the HTML 500 page
  (`ErrorAt::before_format`).
- `58d42dacc79`: adding an admin sends Rails' notices. "New Account
  User" goes to the account's membership managers, then "Account User
  Registration" or "Account User Notification" goes to the new admin.
  Everything is planned before the first write. Reactivating an admin
  adds the account chain to the user's associations. Before this, any
  account-user notification sent the whole action to Rails.
- `30739df8a66`: registration (`POST /register/:code`) runs in Rust even
  when the registration notifications exist. Only a login on a new
  address broadcasts (`send_confirmation!`), so only that case still
  goes to Rails. Register now:
  - builds the channel's default notification policies;
  - writes a nil `preferences` as `--- {}`;
  - reads a non-XHR jQuery `Accept` as HTML, as Rails does.

  A logged-in confirm follows `session[:return_to]` and keeps the
  loaded flash. Before, it wrote and then fell back to Rails, so Rails
  answered with a 400. `redirect::location` replaces the copy of the
  `redirect_to` rule in login.
- `07508cd7af0`: the non-XHR register post: a flash and a redirect to
  `return_to` or the dashboard. The HTML failure and error pages still
  go to Rails, decided before any write.
- `23d36c69e8a`: the reports tab and the report partials API list every
  term (`shared/_enrollment_term_select`: active, future, past, by
  name). Before, any root with a term besides "Default Term" (every
  real school) went to Rails. The reports tab also gets the
  `frame-ancestors` CSP header, which was missing. One
  `page::frame_ancestors` replaces four copies of that header code.

## Counts

- Area `Fallback(` sites: **345 -> 287**. 345 is at `e132e0b48a8`; 287
  is at `23d36c69e8a`. Counted with `git ls-files` over the area paths
  and `grep -o "Fallback("`.
- Some coarse sentinels were split into narrow ones whose other
  branches are now served. For example, register's "POST without
  register or JSON" became the HTML failure page and the HTML error
  page. The count rose by those splits.

## What is left and why

- `registration.rs` (35): the confirm and register branches that are
  still rare. They cover merge candidates, pre-made logins, enrollment
  or admin root accounts, `confirmation_redirect`, non-English flashes,
  and the HTML error and failure pages for register. A login on a new
  address needs the "Confirm Email Communication Channel" message
  rendered.
- `accounts/pages.rs` (28): statistics (tie orders, counts report
  snapshots), theme editor k12 and new-login schemas, avatars past page
  1, sis_import with batches, and plugin report settings.
- `brand_configs.rs` (20), `accounts_api.rs` (16), `reports_misc.rs`
  (15), `web_update.rs` (14):
  - `web_update.rs`: `parent_account` raises `AssociationTypeMismatch`
    with object ids in the message, `nav_menu_links`, custom help
    links, non-hash settings, and custom ToS sanitize.
  - The other three files: other rare param shapes.
- `public_feeds_w16.rs` (15) and `feeds.rs` (12): feed shapes.
- `settings_page`, `accounts_extra`, `notifications`, `alerts`,
  `admins` (cross-account SisPseudonym, several users, trusted site
  admin, name parts), `sis_jobs`, `audit`, `password_reset`, `plugins`,
  `roles`, `apps_page`, `courses_api` and `site_admin`: 2 to 11 each.
