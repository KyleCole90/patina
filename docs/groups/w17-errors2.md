# w17 errors2

Slot 2. 2026-12-04. Log: /scratch/wave17-leftovers/errors2/LOG.md.

## What changed
- `49711b3bcd0` shared: sentinels `Fallback::LOGIN_REQUIRED` (redirect_to_login)
  and `Fallback::NO_ROUTE` (RoutingError 404 page), helpers
  `method_override_or_no_route` and `not_found_for`. The API rescue answers
  `render_json_unauthorized` (401 unauthenticated, 403 with a user) via
  `after_write::who_user`.
- `496507556de` files: public_url and quota 404s in Rust; folder create finds the
  parent (404) before authorizing, as Rails does.
- `18ad30fc204` bugs: `/users/:id/page_views` in a browser answered 406, Rails 401
  or a login redirect; a student item_redirect answered 302, Rails 500 for
  lockable content (now proxies; `db::module_item_locks`).
- `1b832629574` outcomes and rubrics, `fb8eee8fc62` eportfolios: local 404 copies moved
  onto `not_found_in`/`unauthorized_in` and the shared RCE 404 page.
- `67c044b4f6b` 57 files: require_user copies, not-found sites, and 15 POSTs
  without `_method` use the shared sentinels.
- `3a18d82c430` scripts: `rust/scripts/errors2/` gate 1 (seed, cases, diff).

## Counts
- Brief grep sites: 487 before, 276 after on my base (274 on 67c044b4f6b).
- `Fallback(` total on my base: 8692 before, 8484 after.

## Gates
- Gate 1 (HTTP plus full DB rows, logged-out and unauthorized cases):
  more 222/222, api 45/45, areas 228/234, bugs 44/54. The rest are
  timestamp noise on proxied cases, proxied 500 error_reports, and two
  success paths this change does not touch.
- Gate 2: 156 spec files, 147 clean in Rust mode. Rust-only failures in 7
  files hit no route this change touched (server log by example).
- Gate 4: swapping 401/403 in `login_required` fails 5 cases.
- D and F conflicted with the ids commits; merged onto cccc850a8b5,
  rebuilt (gate profile), gate 1 rerun: same counts. Undelete not-found
  and users/w16_b2 keep the tip's version.

## Left, and why
- 276 brief sites: mostly not-found sites needing a context row Rust does
  not load yet, and POSTs without `_method` in files_api (a real POST
  route), grading_config, collab_writes and submissions.
- Missing outcome on alignment_redirect stays proxied: Rails answers 500.
