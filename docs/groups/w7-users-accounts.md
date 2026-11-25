# Wave 7: users-accounts (slot 11)

Timebox ~2h, one target finished.

## Done
- `page views` fallback (79 at cp6). Rails' `set_page_view` writes a page view
  only for a non-XHR GET, and no users/profile action logs asset access, so
  users' `require_user` / `require_session_user` now fall back only for those.
  PUTs and XHR GETs with page views on are served by Rust.
  - `006a9d7fc8a` ctx: add `page_view_request` flag (shared, additive field)
  - `` users: fall back on page views only for GETs (+ gate script)
  - Requests moved: the non-GET/XHR share of the 79. In the history_api run all
    61 remaining `page views` fallbacks were non-XHR GETs, which must stay
    fallbacks until Rust writes PageView rows.

## Gates
1. `rust/scripts/users-accounts/run.sh` 34/34; `page_views.sh` 8/8 identical
   (incl. two refused-user requests, 403 in both), PageView rows 0 -> 0.
2. `both-modes.sh --only "external rust"`, 49 check-suite ids in
   history_api, users, navigation, new_navigation specs: 49/49 pass in both.
3. Last log (history_api): 303 served="rust", 103 proxy; every
   `page views` fallback is a GET.

## Left (largest first)
- `page views` on non-XHR GETs: needs a PageView writer (after_action
  `log_page_view`: request_id, render_time, context, participated...).
- unregistered `POST /accounts/:id` (71, accounts#update), `GET /profile/settings`
  (70, 461-line ERB + require_password_session; never send sis_user_id without
  the permission), `Account.default creation` (23, shared ctx.rs; Account
  creation callbacks), theme_editor/theme-preview (16+16, need a bare layout and
  BrandableCSS variables), `/images/users/:id` (12), accounts#settings variants.

## Security
No widening: the change only removes a fallback; each handler's own
authorization runs unchanged (refused requests matched Rails).
