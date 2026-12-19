# W32 page-parity-2

Slot 11. The leftovers from W32 page-parity: the CDN host in page bodies,
the OneTrust consent link, crumbs on account and group pages, the
`http://` URL builders, and an empty CDN host.

## Results

| Gate | Before (page-parity binary) | After |
|---|---|---|
| Prod page diff, no CDN (90 cases) | 76/90 | 90/90 |
| Prod page diff, CDN `https://cdn.example.invalid/` | 73/90 | 90/90 |
| Prod page diff, bare CDN host `cdn.example.invalid` | 73/90 | 90/90 |
| Prod page diff, empty CDN host `''` | 24/90 | 90/90 |
| Prod page diff, usage metrics after consent + cookie consent on | 24/90 | 90/90 |
| Same, with the https CDN | - | 90/90 |
| http-diff-html replay (slot 11, test mode) | 87/87 | 87/87 |
| G4 mutant (6 faults): no CDN / CDN / empty / consent | - | 83/90, 82/90, 28/90, 28/90 (all caught) |

The prod page diff is page-parity's gate (`/scratch/wave32/page-parity-2/tools`,
`prod_pages.py`, `reset.sh`, `gate.sh`), on `w32-page-parity-2-*` containers
on an `--internal` network. It now covers 12 pages: course home, modules,
dashboard, assignment, quiz, discussion, wiki page, files, grades, account
settings and group home, each for anon, student, teacher and admin with a
browser Accept and with `Accept: */*`, plus the mobile login page (iPhone
user agent, anon). That is 90 cases. The snapshot is page-parity's, plus a
quiz, a group with the student in it, and a course file (`seed2.rb`). The
consent variant turns on `send_usage_metrics_after_consent` and
`cookie_consent_necessary` for the root account (`usage-consent.sql`). The
bench `dynamic_settings.yml` already has the Pendo keys and the OneTrust
`vanity_domain_id`. Rails and Rust both render the OneTrust script, the
footer link and `ENV.ONETRUST_CONSENT_DOMAIN_ID`.

The G4 mutant broke six fixes at once. It dropped the CDN host on the
assignment rubric images, never set the OneTrust id, treated `*/*` as html
on files, read an empty CDN host as unset, dropped the account context
crumbs, and wrote `users.time_zone` raw into `ENV.students`. Each one
showed up in a gate.

## Root causes and fixes

- **CDN host in page bodies (1).** View helpers (`image_tag`,
  `image_path`, `path_to_asset`, `javascript_include_tag`) put the CDN
  host on bucket files. Rust page bodies called `Assets::path_to_asset` or
  `Assets::url_for`, which give only the path. They now call `tag_path`, or
  the new `url_for_tag` where the code needs to know whether the file is
  in the manifest. This covers 53 call sites: assignment, rubric,
  quiz, grades, speedgrader, submission, outcome, eportfolio, collaboration,
  login, OTP, registration, self-enroll, profile, dashboard and the web
  app manifest. Renderers that had no request now take a `scheme`
  (`cdn::scheme_of(base_url)` where a base URL is in scope). The
  `mobile_auth` layout now hosts its brand, common and bundle CSS and its
  scripts, like the application layout.
- **OneTrust (2).** `js_env`'s usage-metrics block was hard-coded off. It
  is now ported as `page::env::UsageMetrics`: `load_usage_metrics?`,
  `load_consented_usage_metrics?`, `should_track_usage`,
  `PRE_COOKIE_CONSENT` (including the mobile webview session consent),
  `PENDO_APP_ID`/`PENDO_APP_ENV`, and `ONETRUST_CONSENT_DOMAIN_ID` (the root
  account setting, else `onetrust-cookie-consent`'s beta, domain or vanity
  id by host). `native_app?` is ported too. The `_head` OneTrust script is
  in all six head templates, and the consent link is in the footer.
  `deferred_js_bundle :usage_metrics` is the first foot bundle.
- **Crumbs (3).** `get_context` adds the account lineage and the context
  crumb only when `request.format.html?`. `AccountShell::page` and
  `GroupShell::page` now count their crumbs in `context_crumbs`, so the
  layout drops them for `Accept: */*`, as it already did for courses.
- **`http://` builders (4).** Each site was checked against Rails.
  `HostUrl.protocol` (`context_pages::protocol`) is now used for the K-5 and
  dashboard course image origins (`authenticated_s3_url`), conference
  `recording_ready_url`, `avatar_fallback_url` with no request (conference
  join and profile update), the post_message_forwarding parent origin,
  `CommunicationChannelPresenter#confirmation_url`, message URLs
  (`Message#default_url_options`), and local-storage thumbnail URLs (modules
  API and GraphQL; `ModuleRows.thumbnail_protocol`). Two sites use the
  request's protocol instead, because Rails builds them with `*_url(host:)`
  in a request: the users#show account link and the profile common-context
  course links. These stay `http://`, because Rails writes them that way:
  the SAML default entity id (literal `"http://..."`), `CourseProgress`
  URLs (model `url_helpers`, default protocol http), and the TII
  migration URLs.
- **Empty CDN host (5).** Ruby treats `""` as true, so `Canvas::Cdn.config.host`
  of `""` is a host. `cdn::init` now keeps it. `ENV.ASSET_HOST` is `""`,
  `rce_config` adds no base URL, and bucket assets get `compute_asset_host("")`.
  That is `"https://"`, and `File.join` turns it into `https:/dist/...`.
  Rails then runs `asset_path` again on font preloads and script srcs, which
  makes them `/https:/dist/...` and `/javascripts/https:/dist/...`.
  `cdn::repath` and `cdn::tag_source("javascripts", ..)` reproduce that.
  Brand CSS is now hosted, as `stylesheet_link_tag` does.

The extended gate found these diffs too, and they are fixed:

- assignments#show and files#react_files answer 400 `endpoint does not
  support ` for a lone `Accept: */*`, before authorization (account files
  too). Rails' `*/*` is an unregistered type with no symbol, and it is not
  html.
- The assignment sidebar counted "Ungraded Re-submissions" only for
  `grade_matches_current_submission = false`. Rails' `needs_regrading?`
  counts nil too.
- Grades `ENV.students[].time_zone` is the zone's TZInfo name
  (`America/Denver`), not the stored Rails name.
- Account settings: the notification categories use `category_slug` and
  `category_display_name` (moved from web-graphql into
  `notifications::category_display_name`), sorted by display name. The
  default sender name is `HostUrl.outgoing_email_default_name`.

## Commits

- 40ed4cb5404 Match Rails on CDN assets, OneTrust and page URLs

`page/env.rs` (`Inputs.usage`), `page/assets.rs` (`url_for_tag`),
`page/context.rs`, `cdn.rs`, `notifications.rs` and the templates are shared
web-core code. Every new parameter is filled in at all of its call sites in
the same commit.

## What's left

- The quiz regrade origin (`quizzes/submit.rs`) still uses `http://`. Its
  Rails URL source was not traced.
- The classic `send_usage_metrics` path is ported but not gated. The flag is
  `visible_on: usage_metrics_allowed_hook`, which is off here in both
  servers.
- The profile page's own "Consent Settings" button (`profile/profile.html.erb`)
  is not ported.
- No spec patches. No new crates or dependencies.
