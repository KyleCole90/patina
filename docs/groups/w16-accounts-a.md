# w16 accounts-a (slot 4)

2026-12-03, about 17:20 to 19:30 UTC. Log: /scratch/wave16-leftovers/accounts-a/LOG.md.

**`Fallback(` sites in routes/accounts (+ accounts.rs): 397 before (`c5f1a63fe3e`), 353 after.**

## What changed
- `8f331636d06` accounts (2 shared families, all in accounts files):
  - `accounts::page_account_id`: `get_context`'s `api_find(Account.active, id)` after
    `reject_student_view_student`. An id that names no active account (non-numeric,
    missing, deleted) renders Rails' 404 page via `error_pages::not_found_page`.
    SIS-style and other-shard ids still go to Rails through `api::find::plain_id`.
    It replaces 3 local `parse_account_id` copies (14 pages: show/search, users,
    permissions, sub_accounts, avatars, statistics, sis_import, theme_editor,
    reports_tab, admin_tools, calendar_settings, reports, eportfolio_moderation,
    settings, users/:id/delete).
  - 19 flag-evaluation `EvalError::Db` sites now use `courses::flag_error` (Rails'
    500 and ErrorReport via `Fallback::after_write`). brand_configs' pool acquire
    error does the same.
- `4b1379f47cb` gate scripts in `rust/scripts/accounts-a/` (reuses courses-a's
  diff.py and seed through symlinks).
- No shared-layer changes, and no new dependencies.

## Gates
- Gate 1 (`run.sh acct_notfound`, slot 4, HTTP + error_reports rows, admin/teacher/logged-out,
  plus XHR): 262/289. Every bad-id case is identical (abc, 999999, `1x`, `sis_account_id:`).
  The 27 diffs are all valid-id pages (`self` and `1`), and the pre-change binary
  `w16-courses-a` gives the same 27, so this change didn't cause them.
- Gate 2, check-suite ids, external vs rust, 0 failures in both modes:
  account_admin_settings 28, admin_tools 39, account_admin_statistics 6,
  admin_avatars 17, admin_sub_accounts 7, account_admin_sis_imports 2,
  account_admin_calendar_settings 20, new_user_search 17, theme_editor 14,
  admin_settings_tab 36, accounts_api 194.
- Gate 4 (`/scratch/cargo/accounts-a-neg`, with the not-found branch serving the
  root account): 4 of the 18 bad-id cases differ (the admin settings and admin_tools pages).
- write-safety check.py: 0 flags.

## Left, and why
- 353 sites, almost all one-off reasons: brand_configs session/flash shapes,
  notifications YAML, update_api reparenting and services, user preferences YAML,
  report parameters, csp, roles. Each needs its own feature port.
- "multi-shard environment" (7) needs a real cross-shard lookup.
- "flag target" (6) maps every Target error, RowNotFound included. Only the DB
  errors should become a 500, so I didn't port these blind.
- brand_configs `page_gate` still has its own id parse, because its handlers have
  no headers plumbed through to it.
