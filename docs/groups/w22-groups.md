# w22 groups: groups_collab, eportfolios, accessibility

Slot 14. Worktree based on rust-port `e132e0b48a8`, moved onto
`17a9318e232` and then `f2f4670d465` before the commit. The shared
`error_pages.rs`, `page/mod.rs`, `rescue.rs`, `error_report.rs` and
`activity.rs` were merged by hand.

## Commits

- `89304b0f973`: groups, eportfolio and a11y tail (16 source files and
  `rust/scripts/w22-groups/`).
- `7024ec3f54b`: `set_users` invites in Rails' `SELECT DISTINCT users.*`
  order, so the auto leader and the `full?` cut match on equal data. The
  gate case now adds one newcomer.

## Counts

- Area `Fallback(` sites: **268 -> 239** (-29).

| File | Before | After | Delta |
|---|---:|---:|---:|
| `accessibility.rs` | 12 | 11 | -1 |
| `eportfolios.rs` | 13 | 14 | +1 |
| `eportfolios/user_index_html.rs` | 2 | 1 | -1 |
| `groups_collab.rs` | 4 | 3 | -1 |
| `groups_collab/categories.rs` | 28 | 22 | -6 |
| `groups_collab/groups.rs` | 26 | 17 | -9 |
| `groups_collab/memberships.rs` | 8 | 3 | -5 |
| `groups_collab/pages.rs` | 26 | 23 | -3 |
| `groups_collab/web_extra.rs` | 7 | 3 | -4 |
| Other area files | 142 | 142 | 0 |
| **Total** | **268** | **239** | **-29** |

`eportfolios.rs` gained one site because the HTML `POST /eportfolios` is
now ported. Only its `render :new` branch (a name over 255 characters)
still goes to Rails, and that is decided before the write.

- cp21 proxied hits in the area: **0 -> 0**. Unregistered routes: 0.
- Gate 1 proxied cases (`w22-groups/run.sh`, 230 cases): **12 -> 0**
  (logged-out `/groups`, non-HTML `courses/:id/groups/new`, HTML
  `POST /eportfolios`).

## What changed

- `groups#create`: invitees go through `memberships::add_user` after the
  commit. As in Rails, the new group's stale `participating_users` never
  reports `full?`. Pre-write due-date recompute checks. A category
  refusal writes Rails' `DoubleRenderError` ErrorReport
  (`render_unauthorized_action` sets `path_parameters[:format] = nil`).
- `groups#update`: `members` via `set_users` (removals, invites, mutual
  exclusion, auto leader), rendering the in-memory group with its stale
  leader as Rails does. SIS stickiness (`stuck_sis_fields`,
  `override_sis_stickiness`).
- `group_categories`: web index/show/create without context, create with
  `sis_group_category_id` (401 and 422 after the save), and HTML refusals
  for update and destroy.
- Unassigned members (account raise, `InvalidPage` before authorization,
  section-restricted viewers), `accept_invitation` due dates and auto
  leader, differentiation-tag overrides, the restricted self-signup 400.
- Group pages: `collaboration_state` and `manage_tags_*`, the ms-office
  200, the logged-out `/groups` login redirect, a course's `groups#new` in
  any format (`page::handles_any_format`), a group outside its context
  (404 page), and the concluded and ICU sorting on `groups/index`.
- eportfolios: `verified_user_check` (JSON 401, and the page flash plus
  redirect with `set_no_cache_headers`), the HTML create (flash notice
  and redirect), the `user_index` page title whitespace, and the
  tab-disabled redirect.
- accessibility: `set_locale`'s `browser_locale` save, with `require_user`
  first.
- Shared:
  - `dashboard/activity.rs`: course and group `activity_stream` ignore the
    user-only filters.
  - `page/error_pages.rs`: `render_unauthorized_action` and
    `redirect_to_login` answer JSON for a non-browser `Accept:
    application/json`, not only for an XHR.
  - `api/error_report.rs` `NIL`, and an `Action.path_params` `format` in
    `rescue.rs`.

## Gates

- Gate 1 (`rust/scripts/w22-groups/run.sh`, slot 14, HTTP plus full DB
  row diff, with unauthorized and logged-out cases):
  - batch1: 162/162 identical
  - batch1w: 16/21 identical
  - batch2w: 30/32 identical
  - unverified: 15/15 identical

  Every case is `SAME`, with 0 `DIFF` and 0 proxied. The cases that are
  not byte-identical differ only in real-time `updated_at` values and
  random `anonymous_id`s. `update members full` uses one
  newcomer because Rails' `set_users` order is the hash order of
  `DISTINCT users.*`, which changes run to run.
- Gate 2 (`both-modes.sh`, slot 14): the 17 check-suite files that hit the
  touched controllers (groups, group_categories, eportfolios and
  stream_items API; groups, accessibility_checker, differentiation tags
  and eportfolio Selenium).
  - external: 565 examples, 0 failures.
  - rust: 565 examples, 0 failures, 3,067/3,067 requests
    `served="rust"`.
  - b5 had one files-page click flake ("element has zero size") in
    `groups_pages_teacher`; it passed on b2 and b6.
- Gate 4 (`gate4.sh`): a mutated HTML create redirect
  (`/eportfolios/:id/mutant`) failed gate 1 with `DIFF ep create html s1`
  (14/15), then reverted cleanly.
- `write-safety/check.py`: 0 in the area. The 3 hits are in
  `bookmarks.rs`; they were there before this wave.

## Left (by owner)

- **lti-tools**:
  - `conference_selection_lti_placement` (8)
  - LTI collaborations and conference external URLs
  - `student_context_card` LTI tool
- **calendar-notify**:
  - calendar web_conference create and update (about 15)
  - `assign_unassigned_members` notification, sync distribution,
    recompute, auto leader and `group_by_section` (5): this needs the
    delayed "New Context Group Membership" job.
  - Scheduled conference notice.
- **assignments (SLM)**: membership changes that run
  `LatePolicyApplicator` or audit due dates (2), and destroying groups or
  categories with active overrides (4).
- **serializers**: `groups#users` and `group_categories#users` with a
  pseudonym admin context (2). `user_json` only takes a course context.
- **accounts-shell / shared**:
  - `session eportfolio_ids` (3)
  - `for_user` bookmark params (4)
  - multi-shard (2)
  - CSRF token (2)
  - `send_broken_content` referer and `return_to`
  - `load_canvas_career`
  - course crumb and enrollment state
- **groups external integrations**: BigBlueButton (secret, API,
  preload_recordings, avatarURL) and Google Drive (config, secret, token
  refresh, docs create and delete), about 20 sites.
- **eportfolios**:
  - spam keyword check (2; 10 call sites)
  - page section HTML shapes (6)
  - submission HTML (6)
  - legacy math content and export edge cases
  - HTML create `render :new`
- **groups**:
  - `groups#show` upcoming events, instui stream and non-English welcome
  - non-canonical ids
  - account-group member updates
  - non-name stuck SIS fields
  - multi-page `will_paginate` HTML for unassigned members (2)
  - avatar rosters
- **a11y**: "checker off" (a `before_action` `render status: :forbidden`
  with a missing template), non-scalar params, unsupported issue
  resources.
