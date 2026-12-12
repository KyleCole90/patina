# Wave 22: pages-k5 (slot 16)

Area: `rust/crates/web/src/routes/{pages*,context_pages*,k5_subject*,chrome*,microfrontends*,block_editor_templates*}`
(chrome includes `jwts#refresh`).

## Counts

| Metric | Before (`e132e0b48a8`) | After | Delta |
|---|---:|---:|---:|
| `cp21` proxied reasons in the area | 0 | 0 | 0 |
| Unregistered routes in the area | 0 | 0 | 0 |
| `Fallback(` in the area | 160 | 107 | -53 |

| File | Before | After |
|---|---:|---:|
| `block_editor_templates.rs` | 2 | 2 |
| `chrome.rs` | 37 | 35 |
| `context_pages.rs` | 1 | 0 |
| `context_pages/extra.rs` | 19 | 11 |
| `context_pages/undelete.rs` | 7 | 4 |
| `k5_subject.rs` | 34 | 16 |
| `microfrontends.rs` | 6 | 0 |
| `pages.rs` | 6 | 1 |
| `pages/api_handlers.rs` | 14 | 13 |
| `pages/assignment_json.rs` | 2 | 0 |
| `pages/group_html.rs` | 6 | 5 |
| `pages/html.rs` | 17 | 11 |
| `pages/json.rs` | 9 | 9 |

## Changed

| SHA | Change |
|---|---|
| `2a312b26247` | session_cookie: `flash_keep` for kept flashes (shared) |
| `108a64edea5` | pages: wiki page fallbacks |
| `9ca8ece4b08` | context_pages: snippet, usage, undelete edges |
| `fad764f9859` | k5_subject: license, criteria, tag converter |
| `9832559d3d2` | jwts: refresh for another user and workflows |
| `45e8fc1a2df` | error_pages: no cookies on a Rust router 404 (shared) |
| `468a7f59dad` | pages: raise in course context, `usage.json` routes |
| `02c86499e95` | nav_header: immersive reader mobile mount (shared) |
| `15d651e6aff` | microfrontends: release tag override errors |

The gate 1 harness (`rust/scripts/w22-pages-k5/`) lands with this doc.

## Gates

- **Gate 1** (`rust/scripts/w22-pages-k5/run.sh all`, slot 16): 133/133 identical to Rails, 131 answered by Rust; the 2 proxied are `wiki_pages#new` (a `Fallback(` left below).
  The seed gives the K-5 courses their own users: `Shell::load` proxies
  every non-K-5 page for a K-5 user (`"k5 user"`, shell area), which hid
  the HTML ports from an earlier run. JWTs are minted at the requests'
  frozen clock; refreshed tokens are decoded with `decode_jwts.rb`.
  The diff ignores `_normandy_session` (Rails writes it for any test
  pseudonym or token request), HTML comments, class-list padding and
  whitespace at text edges (the modules fragments drop all of these).
- **Gate 2** (`both-modes.sh --only "external rust"`, slot 16): the 45
  `pages` route-group files, the 14 K-5 dashboard files, developer keys,
  eportfolios, people and microfrontends: 63 files, 0 failures in either
  mode. One `k5_dashboard_teacher_spec` run lost its browser context
  (`no such frame`) on 3 examples in rust mode; the rerun passed 40/40.
  The final binary reran the touched controllers' files (course wiki
  pages, syllabus, wiki pages, eportfolios, microfrontends, pages API,
  group pages, K-5 teacher dashboard): 0 failures in either mode.
- **Gate 4**: a mutated microfrontends 422 message; gate 1's `mf` set
  caught it (2 diffs, 17/19).
- `table_tests` pass; `write-safety/check.py` flags nothing in the area (3 pre-existing
  `bookmarks.rs` sites only).

## Left (107)

- **chrome.rs (35)**: release notes (`ReleaseNote.enabled?`, DynamoDB),
  the help/forwarder/CSP shell pieces, custom help link shapes,
  `errors#create` edge params (OTP, captcha, non-form bodies),
  `errors` JSON for site admins (Rails answers 406/500 MissingTemplate),
  horizon course entities, and jwts refresh token shapes only a forged
  token can carry (non-numeric `exp`, global `context_id`, non-array
  `workflows`, a non-32-byte secret).
- **k5_subject.rs (16)**: claiming a `created` course (a write),
  pending and observer enrollments, student view users, self-enrollment
  codes, the default outcome proficiency (a write), attachment images
  (`public_download_url` is file-local), non-English locales, homeroom
  syllabus/dynamic panels, and module progressions with requirements.
- **pages/api_handlers.rs (13), pages/json.rs (9)**: horizon
  `estimated_duration`, version YAML shapes Psych can't produce from a
  page, jsonb parse errors, a11y metadata, `locked_for` deep checks.
- **pages/html.rs (11), pages/group_html.rs (5), pages.rs (1)**:
  `wiki_pages#new` routing, front page 401 with a temp page, logged-out
  pages with module items or overrides, study assist/notebook mounts,
  group `titleize`/`module_item_id`, group visibility, horizon public
  access, a blank-url revisions redirect (UrlGenerationError message
  inspects the whole course).
- **context_pages (15)**: group `roster_user` profiles/pronouns/avatars,
  usage pages for unknown asset classes and multiple pages, and
  `undelete_item` restores of complex models.
- **block_editor_templates.rs (2)**: the CRUD behind its flags.
