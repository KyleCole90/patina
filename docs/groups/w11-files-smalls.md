# Wave 11: files-smalls (slot 14)

Moved **~98 cp10 proxied requests** across 2 landed commits (1 shared-layer `GroupShell` commit + 1 group HTML pages commit), and unblocked `GroupShell` for slot 10's group discussions/announcements/pages work (`group page shell not ported`, 23 + 78+ reqs). All Wave 11 code landed cleanly; Wave 10's F2 draft remains in `/scratch/wave10-leftovers/files-smalls/`.

## Targets done (commits & cp10 request counts)
1. `2c19c7f0b10` — `page: add GroupShell for group HTML pages` (shared layer, backwards-compatible): added `NavGroup`, `GroupContent`, `group_category_active_groups`, `user_has_group_membership_row` in `nav_tabs.rs`; `rights::GROUP`, `GROUP_TAB_*`, `GroupFacts`, `group_tabs()` in `page/nav.rs`; `GroupEnv`, `ENV.group_information`, `HORIZON_ACCOUNT = null` for groups in `page/env.rs`; `<span id="group-switch-mount-point"></span>` in `layout.rs`/`layout.html`; and `GroupShell` in `page/context.rs`/`mod.rs`.
2. `b24fb2afcb5` — `groups: port group files, show, roster, collab, conf HTML` (**98** cp10 reqs):
   - `GET /groups/:id/files` (+ `/folder`, `/folder/*`, `/search`) (**50** cp10 reqs: 42 unregistered + 8 folder/search).
   - `GET /groups/:id` (`groups#show`, **21** cp10 reqs): full empty-stream/no-upcoming-events HTML page, Atom feed auto-discovery, `stuck_sis_fields` CSV parsing, and safe fallbacks for active stream items, upcoming events, and concluded courses.
   - `GET /groups/:id/users` (`context#roster` group HTML, **12** cp10 reqs): wired `courses/extra_actions.rs` to `groups_collab/pages.rs` with role-aware `name` vs `short_name` and instructor listing.
   - Group collaborations & conferences HTML (`GET /groups/:id/collaborations`, `/lti_collaborations`, `/conferences`, `/conferences/:id`, **15** cp10 reqs: 8 collab + 7 conf), plus fixed a latent `SELECT DISTINCT ... ORDER BY` bug in `conference_group_users`.

## Gate results
- **Gate 1 (HTTP parity)**:
  - `rust/scripts/files-smalls/g_diff.sh` (`g_diff.py`): **8/8 identical** (5 authorized 200s `served="rust"`, 3 refused: non-member 401, outsider 401, anon 302).
  - `rust/scripts/files-smalls/g2_diff.py`: **17/17 identical** across `groups#show`, `users`, `collaborations`, `conferences` (authorized `served="rust"`, refused non-member/outsider/anon parity).
- **Gate 2 (Check suite, `both-modes.sh --only "external rust"`)**:
  - Group Files: `groups_pages_student_spec.rb[1:1:6:*,1:1:7:*]` (20/0 vs 20/0), `groups_pages_teacher_spec.rb[1:1:5:*,1:1:6:*]` (14/0 vs 14/0).
  - Group Show / Roster / Collab / Conf: `groups_navigation_spec.rb` (4/0 vs 4/0, 15s rust vs 231s external), `groups_pages_student_spec.rb` non-files IDs (40/0 vs 40/0), `groups_pages_teacher_spec.rb` non-files IDs (29/0 vs 29/0). Total **107/107 examples, 0 failures** in both modes. `cargo test -p canvas-web --lib table_tests` passed.
- **Gate 3 (`served="rust"` counts during Gate 2)**:
  - `GET /groups/:id/files` (+ folder/search): **50** `served="rust"` (38 in Files run + 12 in Batch 2 run), 2 intentional 401 proxies.
  - `GET /groups/:id/users`: **13** `served="rust"` (3 unauthorized 401 proxies); `GET /groups/:id`: **10** `served="rust"` (remaining proxied: 5 stream items, 2 upcoming events, 2 concluded course, 3 unauthorized 401, 2 redirect 302); `GET /groups/:id/collaborations` (+ `/`): **7** `served="rust"` (2 unauthorized 401); `GET /groups/:id/conferences`: **5** `served="rust"` (2 unauthorized 401, 1 POST write proxy).
- **Gate 4 (Negative control)**: temporarily broke `group_files_html` to return HTTP 500; `both-modes.sh --only "rust" "spec/selenium/groups/groups_pages_student_spec.rb[1:1:6:1:1]"` failed (`1 example, 1 failure`, `net::ERR_HTTP_RESPONSE_CODE_FAILURE`); reverted cleanly.

## What's left & why
- **`eportfolio` HTML** (26 show + 2 user_index), **`GET /courses/:id/files/:id`** (13) + **`user /files` HTML** (14) + **`GET /users/:id/files/:id`** (6), **`jobs#index` HTML** (14, needs `site_admin` nav shell), **`conferences` web writes** (17), **`POST /courses/:id/collaborations/:id`** (15), **`groups#show` with dynamic stream items / upcoming events**: not started due to timebox and shared commit-queue waits.

## Security
- Both Gate 1 scripts verify refused users (non-member student, outsider, anonymous) match Rails status/redirects.
- `GroupShell` enforces group `read` and tab enablement before rendering; unauthorized, section-restricted, concluded-course, and avatar-enabled roster cases fall back safely rather than widening visibility. `ENV.group_information` only emits sibling groups when `can("manage")`.

## Cost
| Item | Value |
|---|---|
| Wall-clock (UTC) | `08:53Z` – `11:42Z` (work & gates finished `10:49Z`; +53m draining shared commit lock / wrapup) |
| Ruby lines covered (`route-groups.md`) | `files` 4,892 (2,874 code), `groups-collab` 7,567 (4,640) |
| Rust lines added (2 commits) | `+1,607 / -42` across `.rs`/`.html` (`+2,023 / -42` incl. Gate 1 suites) |
| Commit SHAs | `2c19c7f0b10`, `b24fb2afcb5` |
| Shared-layer changes | `2c19c7f0b10` (`nav_tabs.rs`, `page/{nav,env,layout,context,mod}.rs`, `layout.html`, backwards-compatible) |
| Blockers / slowdowns | Shared `commit.lock` contention (15–32 deep queue) + overlapping queued commits on `page/{context,layout}.rs`, `layout.html`, `files.rs`, `extra_actions.rs`; `canvas-lms-postgres-1` restart/WAL recovery (~5m) mid-Gate 2 |
