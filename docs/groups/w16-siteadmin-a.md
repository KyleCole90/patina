# w16 siteadmin-a

Slot 12. 2026-12-03/04. Log: /scratch/wave16-leftovers/siteadmin-a/LOG.md.

## What changed
- `9ef487f1217` shared: `Account.site_admin` is created as Rails creates it.
  - `web/src/site_admin.rs`: `account`/`id` (over `Ctx`) and
    `account_at`/`id_at` (app + request time). Test mode creates the
    account; production keeps one named fallback, because Rails gets nil
    there.
  - The Rails log shows the account created right after `Processing by`,
    before any before_action, so on every action (logged-out 401s too).
    `Ctx::from_parts` now does the same in test mode.
  - `db::accounts::ensure_special` (rows unchanged: account, dummy root,
    Default Term, canvas auth provider, 8 built-in roles, setting) never
    deletes an existing setting any more. Its insert is
    `ON CONFLICT (name) DO NOTHING` on `index_settings_on_name`, the unique
    index Rails relies on. A conflict rolls the transaction back, so Rust
    never leaves a second Site Admin. A setting that names a missing account
    creates nothing, as in Rails (`!special_account_id`).
  - Caching: Rails caches the id per process and resets it per request in
    test mode. Rust reads the setting each time.
- `4a966269d8e` areas: 87 `Fallback(... no site admin` sites now call the helper.
  `routes/courses/tabs.rs`'s local wrapper is gone.

Counts (`git grep -i 'Fallback([^)]*no site admin'`): 87 before, 0 after.
New named fallbacks: `Account.site_admin nil in production`,
`site_admin_account_id names a missing account` (both shared), and
`site admin deleted mid-request` (safe_domain, the flag target load after the
account was just read).

## Gates
- Gate 1 (`rust/scripts/siteadmin-a/run.sh`, slot 12, release build): a seed
  with no Site Admin and no setting, 14 cases including outsider 401/404 and
  logged-out cases. Each side restores the seed, then the script dumps every
  public table. Rails ran twice. Site Admin rows (accounts, terms, auth
  provider, roles, setting, sequences) are identical in 14 of 14, and
  12 of 14 are identical overall. The other 2 aren't Site Admin rows:
  - course home teacher: inline whitespace in the modules keyboard-help list;
  - dashboard: the "Manually-Created Courses" sub-account's
    `stuck_sis_fields` and a delayed job.
  Both are pre-existing. Run 1, with lazy creation only, found 3 cases
  (conversations, logged-out topics 401, activity stream) where Rails created
  the Site Admin and Rust didn't. That finding led to the `Ctx` change.
- Gate 2, external and rust, check-suite ids, all 0 failures: tabs_api 30,
  conversations_api 117, wiki_pages_api 55, discussion_topics_api 245,
  calendar_events_api 269, selenium dashboard 36, wiki_pages 32,
  student_planner 45. One Rust-mode student_planner failure (`:550`, a JS
  `fixedElementForItemScrolling` race) passed 2 of 2 reruns.
- Gate 4 (own target `/scratch/cargo/siteadmin-a-g4`): skipping the Default
  Term insert gives 0 of 14 identical.
- write-safety check.py: 0.

## Left, and why
- The two pre-existing diffs above belong to courses and dashboard.
- Gate 2 ran on a subset. The `Ctx` change touches every request, but it
  changes behavior only when the Site Admin is missing, which no check-suite
  spec reaches. Specs create the account in their own process first.
