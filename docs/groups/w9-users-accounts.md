# Wave 9: users-accounts (slot 11)

Timebox ~2h, one target finished. No leftovers (tree clean).

## Done
- `accounts#settings custom_help_links` (65 at cp8).
  - `bafa2fcee9a` (shared, backwards-compatible): `chrome.rs` splits
    `account_help_links` (Account#help_links) out of the help dialog's
    role filter. No behavior change.
  - `4e5dc0152f8`: the settings page renders `CUSTOM_HELP_LINKS` from it
    and drops the guard. Also fixes the page-shell report and more that a
    full-HTML diff found: `authenticity_token` only when forgery is on;
    en `tiny` times (` 1:00am`); the crowdsourced-locale tooltip copy;
    unset selects (self-enrollment, dashboard view, turnitin) select
    nothing; no `value=""` on an unset trusted_referers;
    `show_sections_in_course_tray` now defaults to on; the admins list
    included no built-in roles (it filtered on `roles.workflow_state =
    'active'`, and AccountAdmin is `built_in`), so the account admins tab
    was empty. It is now sorted with ICU collation, as in Rails. Also the
    exact Rails copy for K5, diff tags, Google Docs, the announcement
    form (with the sub-account roles message) and the `_account_user`
    partial.

## Gates
1. `rust/scripts/users-accounts/w9/http_diff.sh` with VARIANT=custom,
   legacy, plain: 15/15 identical (root admin with forgery off and on,
   sub-account admin, a refused student (401) and anon (302)). Full
   HTML and ENV compared. Allowed differences: whitespace between tags
   is collapsed, the layout's `&#x2f;` escaping and missing final
   newline (page/, not this page).
2. `both-modes.sh --only "external rust"`, the 111 check-suite ids in
   account_admin_settings, admin_settings_tab, sis/admin_settings_tab,
   help_dialog and terms_of_use: 111/111 pass in both modes.
3. Gate 2 log: 63 `/accounts/:id/settings` served="rust". Top
   settings fallbacks: `custom help links yaml` (50) and `site_admin
   impact settings` (50).
4. Negative control: not run (time).

## Left (largest first)
- `custom help links yaml` (50 in gate 2): chrome's YAML reader rejects
  the links the settings UI saves (probably the HashWithIndifferentAccess
  items that `process_links_before_save` writes). The fix goes in the
  shared yaml/chrome reader.
- `accounts#settings site_admin impact settings` (50), unregistered
  `POST /accounts/:id` (71), `GET /profile/settings` (70),
  `update_api specialized settings` (34), `html_message` (33),
  `grades with grading periods` (32), theme editor (32).
- Not modeled: the `domain_specific` announcement checkbox (only when
  the root account has trusts) and the per-role destroy permission on
  admin remove buttons (Rust uses `manage_account_memberships`).

## Security
Authorization is unchanged: student and anon are still refused (gate 1
negatives match Rails). The admins fix only adds rows Rails already
shows to the same viewer.
