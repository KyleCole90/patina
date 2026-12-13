# Wave 23 finisher: shell

Slot 18. The finisher started at f0847d800f9 with the wave 23
leftovers in `/scratch/wave23/shell/`. It landed them in three
gated pieces and one fix commit. The area's `Fallback(` count
went from 189 to 76 (the area file list is in
`/scratch/wave23f/shell/area.paths`). There is no left.patch.

## Landed

- e6591959e5d (bbb.patch) counts conference failures over the
  Rails window. `Canvas.timeout_protection` uses the
  FailurePercentCounter Lua scripts and the request clock, and
  BigBlueButton loads through `Bbb::load(ctx)`.
- e589ba0e544 (security.patch) shares the discovery and LTI
  token checks in `services_jwt` (claims, JWK and signing).
- 46d59eb3981 reverts one line in e589ba0e544. That commit
  shipped a gate 4 mutation in `validate_standard_claims`
  (exp offset) because its diff was taken while gate4.sh had the
  mutant applied. Nothing in rust-port called it in between.
- 834d78fc4bd (shell.patch and raw.patch, one request because
  raw removes `log_js`, which shell's rescue.rs replaces):
  - Shell contexts, the theme chain, navigation tools and the
    account flags are resolved before the layout renders.
  - `finish_error_session` writes the report id and sweeps the
    flash in one cookie, so the proxy cannot log a second report.
  - Rescues keep Rails' negotiated MIME type.

flash.patch was not landed on its own. Upstream 01fa5fcd0fe had
already swept the flash in error_pages. Gate 4 showed the
remaining rescue.rs case no longer reaches that code, and
shell.patch carries the same fix.

## Fixes made to pass the gates

- K-12 pages render the K-12 nav icons (`layout.rs` `svgs`).
- Any Ruby-truthy `widget_dashboard_user_preference` opts in
  (`dashboard/page_views.rs`). The shell patch removed the
  layout fallback that had hidden this.
- An anonymous deep-link response that returns 400 forgets its
  session id, as in Rails.
- Merged by hand onto upstream six times (af5d6e35d92,
  4a73a1c17c0, cc9cea8a236, a920bcf6366, e0ffdfca6d2,
  7328d8e2e86):
  - The upstream 400 page, the feed-user layout, the site admin
    context and `render_raised_page` / `committed_error` now
    use `finish_error_session`.
  - `no_avatar_fallback` moved into `Shell::avatar_url_for`.
  - The rescue team parameter stays, with the quizzes override.

## Gates

- Gate 1 (HTTP + DB, slot 18):
  - b9 (e0ffdfca6d2): all 51 sets identical except two
    explained cases.
  - b10 (7328d8e2e86): the 25 affected sets identical except
    the oEmbed replay case.
  - The two explained cases:
    - oEmbed replay: the Rails test NullStore accepts replays.
      The wave 23 worker saw Rails and Rust agree with a
      MemoryStore.
    - release_api admin: the DynamoDB-backed admin writes are
      still proxied.
- Gate 2 on 38 targeted spec files:
  - Rust mode: 873 examples, 0 failures on b9 and on b10.
  - External mode: 873 examples, 1 failure.
    `admin_avatars_spec.rb[1:2:3]` raised a browser CORS console
    error for www.example.com. It failed in 2 of 3 runs.
    External mode runs only the Rails server, so this is not
    caused by the Rust change.
- Gate 4 (on b2):
  - bbb mutant: 2 DIFF.
  - raw MIME mutant: rescue 8/8 DIFF.
  - shell theme-chain mutant: brand_sub 15 DIFF.
  - security expired-JWT mutant: oEmbed 2 DIFF.
- Write-safety: only the 3 existing `bookmarks.rs` sites.
- Unit tests (`table_tests`, `page::`, `api::format`,
  `api::error_report`, `routes::misc`, `routes::gated`): 39
  passed.

## Left

- oEmbed replay rejection: the gate 1 difference comes from the
  test cache store, not from Rust.
- Release-note admin writes need DynamoDB support, which needs a
  new crate.
- From the wave 23 report, these are still owned elsewhere:
  - request parsing and session gaps (auth)
  - broken-link notification routing (files)
  - asset processor jobs (LTI)
  - page views through the external PV4 service
