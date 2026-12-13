# Wave 23 finisher: accounts

Slot 17. The finisher started at f0847d800f9 with the wave 23
patch `/scratch/wave23/accounts/w23-accounts.patch`. It landed
the patch in six gated pieces. The area's `Fallback(` count went
from 285 to 11. The area is `routes/accounts*`,
`routes/registration*`, `routes/sis_jobs*`,
`routes/feature_flags*`, `routes/audit*` and `site_admin*`.
There is no left.patch.

| Step | Commit | Area `Fallback(` |
|---|---|---|
| start | f0847d800f9 | 285 |
| A shared helpers | e0ffdfca6d2 | 285 |
| B audit | 0d21ac37770 | 278 |
| C feature flags | 27dcebfab87 | 270 |
| D sis_jobs | 81f875da522 | 253 |
| E registration, resets, plugins, feeds | 373fbb6ddea | 176 |
| F accounts and site admin | 11c85ff6c5e | 11 |

## Landed

- e0ffdfca6d2 (A): the shared core, serializer, policy, db and
  page helpers the other pieces call. It also includes the
  small visibility changes in other areas.
- 0d21ac37770 (B): the remaining audit API edge cases.
- 27dcebfab87 (C): the feature flag callback writes. They use
  B's auditors.
- 81f875da522 (D): the SIS import, jobs and progress tails.
- 373fbb6ddea (E): registration, password resets, plugin
  settings, public feeds and channel confirmation merges.
- 11c85ff6c5e (F): branding, settings, navigation, reports,
  admins, roles, user removal, notifications, course lists and
  site admin.

## Fixes made to pass the gates

- Settings page markup (`settings_page.rs`): the scheduler
  wrapper div, the line after open registration and the div
  before Google Docs previews.
- `confirm_delete_user`:
  - Adds the utf8 input.
  - Emits the CSRF input only when protection is on.
  - Renders the 401 page with the view's js_env.
  - Escapes `user&#39;s`.
  - Lists every granted account before the sub-accounts.
- `insert_chain_associations` selects the depth first, then
  inserts or updates. This matches Rails' callback, which does
  not use ON CONFLICT.
- Registration page: `I&#39;m`.
- The public feed's student topic order uses Rails' unscoped
  `id IN ((...) UNION ALL (...))`, which has no ORDER BY.
- Merged by hand onto upstream several times:
  - nav_tabs keeps `asset_user_access_logs`.
  - ruby_uri keeps the `Unported` variant.
  - error_pages keeps the `.atom` feed-user case.
  - file_store, context tabs, safe_domain `hs512`.
  - The users finisher (c731dce0fe0) rewrote merge,
    confirmations and confirmations_store. E took their
    versions and adds only the hooks registration needs:
    - `merge_users`, which takes optional request parts. A
      test student merge without parts stays on Rails.
    - `refresh_root_ids` over `sync_new_roots`.
    - `send_in` inside the caller's transaction.
    - `message(ctx)`.
    - `build_channel_policies` with
      `default_notifications_disabled`. The 3-argument
      `build_policies_for_channel` stays for the other callers.
  - The shell finisher (834d78fc4bd) edited three accounts
    files.
    - F takes their `brand_json_redirect` and keeps its own
      settings page body.
    - It adds back `brand::k12` over the new `load`.
    - It keeps `json_accept` local to admins.rs.
    - That commit also made `rescue::request_format` treat the
      `error_report::NIL` format marker as an explicit format.
      As a result, error reports for denied sub-account searches
      recorded `Mime::NullType`. A nil format now negotiates
      from Accept, as Rails does (b14: statistics 30/30). The
      quizzes and groups callers that pass NIL get the same fix.

## Gates

- Gate 1 (HTTP + DB, slot 17): all 37 sets identical on b6, b11
  and b13 (b14 for the sets the rescue fix touches), except these
  explained cases:
  - merge `new_user transfer` is proxied by the users area
    Fallback `user merge dependent model callbacks`. Before
    c731dce0fe0 it was `user merge data beyond logins and
    channels`.
  - feeds `feed_items` was 19/20 in some runs. The student user
    feed's topic order comes from an unscoped UNION ALL with
    no ORDER BY, so both servers return heap order. A topic
    with a control character puts libxml2 in an error state,
    and from then on it drops `&<>"`. As a result the body also
    depends on that order. It was 20/20 on b11.
  - statistics was 29/30 in some runs. Recently logged-in users
    are ordered by `current_login_at DESC` with no tiebreaker.
    The seed gives two users the same login time.
- Gate 2 (rust mode, compared with the Rails-only baselines in
  `/scratch/wave23/accounts/g2b/`). All failures passed on rerun
  or are explained below.

  | Group | Rust result |
  |---|---|
  | accounts | 1051/1051 (b6 and b13) |
  | shared | 195/195 (b6 and b11) |
  | support | 721/721 |
  | flags | 551/551 |
  | sis | 1426/1426 |
  | feed_more_api | 641/641 |
  | feed_main | all batches except 007 |

  - In feed_main batch 007 the Rust server aborts with
    `thread 'tokio-rt-worker' has overflowed its stack`. This
    happens at `discussions_new_page_spec.rb[1:1:5:6]`, and when
    that example is left out, at
    `discussions_reply_attachment_spec.rb[1:8]`. The examples
    after the abort fail on connection errors. The batch has 142
    failures on a plain c731dce0fe0 build (no E or F), on b11
    (E and F on c731dce0fe0) and on b12 (E and F on
    7328d8e2e86). This crash is already on rust-port, in the discussions
    or graphql requests. It is not caused by this area.
- Gate 4: with brand_configs 500 changed to 499, brand_preview
  is 28/29. Only `length valid` differs (200 vs 400). The
  mutation was reverted.
- Write safety: only the 3 baseline bookmarks.rs findings.
- `table_tests`, `introspection::tests` and `ruby_uri`: 10/10.

## Left

- 10 multi-shard sites: 7 in accounts with
  `multi-shard environment`, 2 jobs2 non-default job shard sites
  and 1 audit multi-shard query. They need Switchman shard
  routing (shell or jobs owners).
- 1 admin_notices site: it passes on the reason when
  `notify_store::plan_full` refuses an account user
  notification plan (notifications owner).
- Users area: the merge dependent model callbacks Fallback.
- Discussions or graphql: the stack overflow in feed_main batch
  007.
