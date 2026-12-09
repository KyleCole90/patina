# w20 groups: groups_collab, eportfolios, accessibility

Slot 14. Worktree based on rust-port 0dd1361ce83 for the final gates.

## Counts

- `Fallback(` sites tree-wide: 6,866 at 0dd1361ce83, 6,857 after (-9:
  22 removed, 13 added). In the area (groups_collab, eportfolios,
  accessibility): 391 at b6cc6d6f42a, 387 after; 5 of the added sites
  are the course home's conference-notice fallbacks, moved in with the
  shared notice code (net 0 for them).
- cp19 proxied hits on area reasons: 6 before (conferences web create 2,
  groups#show join/leave 1, people tab disabled 1, group conferences 1,
  unregistered `POST /courses/:id/collaborations/` 1). After: the first
  5 are served by Rust; the collaborations POST is now routed but still
  proxies as `collaborations create`.
- Routes registered: `GET /courses/:id/accessibility/resource_scan/poll`,
  `PATCH .../resource_scan/:id/close_issues`, `POST
  /courses/:id/collaborations/` (trailing slash).

## What changed (commit requests, in order)

- A `error pages: 500 page format from the path` (shared): a raised
  action's 500 page takes its format from a path extension (`.atom`).
- B `groups: join/leave, people tab, conference notices`: groups#show
  `?join`/`?leave` (incl. the full-group redirect), people tab falls
  through where `tabs_available` keeps it, group and course conference
  notices (`conference_notices_html`), conference web create (HTML
  redirect, invitation messages, `cache_buster`), conferences#for_user
  page params (`current` is `first` unless a bookmark decodes).
  Membership state changes touch the user (`update_cached_due_dates`);
  course groups#show HTML records no enrollment activity.
- C `courses: home conference notices from groups` (shared, courses):
  uses B's notices; the a11y sidebar button keeps Rails' line breaks.
- D `accessibility: resource scan poll and close_issues`: the two routes;
  refusals render the 401 page (`page_no_cache`: before_action);
  `cache_buster` on non-XHR answers; account accessibility 401 page.
- E `eportfolios: unauthorized pages, private public_feed`: show,
  recent_submissions and destroy render the 401 page (`login_no_store`);
  entry attachment serves the XHR refusal and `require_user`;
  `public_feed` for a private portfolio is Rails' NoMethodError 500.
- F `scripts: w20 groups gate 1 harness` (rust/scripts/w20-groups).

SHAs: see the LOG (requests queued 19:30 EST behind ~50 others).

## Gates

- Gate 1 (rust/scripts/w20-groups/run.sh SET, final binary): a11y 61/61,
  a11y_refused 50/50, conf_create 30/30, eportfolio 16/17, people_join
  24/28, group_conf 8/10. Every remaining diff is pre-existing: the group
  ENV JSON key order on Rails' first (cold-cache) request after a seed or
  restore (Rails' lazy attribute order; the same diff shows for a plain
  `/groups/:id`, and Rails' second answer matches Rust), and the owner's
  eportfolio welcome page whitespace. Normalized in the diff (said here):
  `web_conference_participants`, invitation `messages_*` and
  `notification_policies` compare as row sets, since Rails inserts
  invitees from an unordered `participating_users` query and its own
  order varies run to run; a conference `uuid` in `stream_items.data`.
- Gate 2 (check-suite ids, 25 files, 718 examples): external 0 failures,
  rust 0 failures. Files: groups_api, conferences_api, selenium groups
  (7), people (2), k5 dashboards (2), calendar2_event_create, rcs
  eportfolios (2), accessibility_checker (8), conferences (2).
  admin_dashboard_spec has no check-suite ids.
- Gate 4 (gate4.sh, mutant: poll max 10 -> 11): gate 1 `poll` cases 34/36,
  the two 11-id polls DIFF (Rails 400, mutant 200); reverted.
- table_tests pass; write-safety check: 0 fallbacks after a write.

## Left (owner)

- Communities join pending approval (`membership_pending` page): groups.
- Collaborations create (EtherPad/Google Docs, collaborators,
  notifications): groups.
- Resource scan reopen (`close: false`): Ruby re-scan job; a11y owner.
- eportfolio_entries#attachment HTML 401 page (rce_js_env keys, legacy
  math): eportfolios. eportfolio_entries#edit (ActionNotFound) stays
  unregistered: the shared 404 renderer (chrome.rs) has no `legacy_math`
  for controller `eportfolio_entries`; chrome owner.
- eportfolio entry update too-long error (422 "Page Error", no
  ErrorReport): needs a no-log status variant of the server-error page.
- Group web conference invitations (`notification` exists): groups.
- Pre-existing parity: group ENV key order on a cold Rails cache (harness
  artifact), eportfolio owner welcome page whitespace, course home
  modules/quiz-migration notice diffs (courses owner).
