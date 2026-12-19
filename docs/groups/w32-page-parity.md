# W32 page-parity

Slot 11. Shared page layout in web-core: page head, layout and ENV.

## Results

| Gate | Before (cp31 binary) | After |
|---|---|---|
| Prod page diff, no CDN (24 cases) | 6/24 | 24/24 |
| Prod page diff, CDN `https://cdn.example.invalid/` | 6/24 | 24/24 |
| Prod page diff, bare CDN host `cdn.example.invalid` | 6/24 | 24/24 |
| http-diff-html replay (slot 11, test mode) | 71/87 (w31) | 87/87 |
| G4 mutant (4 faults), prod no CDN / CDN | - | 6/24, 6/24 (all caught) |
| Specs, both-modes, external vs rust | - | same failures in both (below) |

Prod page diff: Rails and Rust run in production mode against one restored
snapshot. Pages: course home, modules and dashboard for anon, student,
teacher and admin. Each page is requested twice, once with a browser Accept
and once with `Accept: */*`: 12 pages x 2 = 24 cases. The pages are compared
with whitespace collapsed, and ENV is also compared key by key. Before each
run the DB is restored, Redis is flushed and both servers restart. The
harness is in `/scratch/wave32/page-parity/tools` (`prod_pages.py`, `reset.sh`,
`gate.sh`). It runs on `w32-page-parity-*` containers on an `--internal`
network, so nothing is sent outside.

The G4 mutant broke four things at once: it dropped the asset host, removed
the production bundle rule, forced `format_html` to true, and set
`files_domain` to "localhost". Every one of them showed up in the gate.

Specs, `both-modes.sh` on slot 11:

| Spec | external | rust |
|---|---|---|
| context_modules/performance_update/context_modules_student_spec.rb | 94 ex, 1 failure | 94 ex, 1 failure (same example) |
| dashboard/dashboard_spec.rb | 36 ex, 0 | 36 ex, 0 |
| miscellaneous/login_logout_spec.rb | 11 ex, 1 failure | 11 ex, 1 failure (same example) |
| context_modules/performance_update/context_modules_teacher_spec.rb | 141 ex, 2 failures, 5 pending | 141 ex, 2 failures, 5 pending (same examples) |

The failures that show up in both modes are pre-existing: the discussion
page's module sequence footer, the trusted-referer login, the teacher
lazy-load error message (:101), and the checkpoint due-date hover.

## Root causes and fixes

- **CDN asset host.** Rust never read `canvas_cdn.yml` when building pages.
  The new `web-core/src/cdn.rs` loads the config once at boot. The config
  code moved here from `migrate`, which now re-exports it.
  `cdn::asset_host` ports `compute_asset_host`: a host that is a URI is used
  as is, and a bare host gets the request scheme in front.
  `Assets::hosted` applies the host only to webpack and gulp registry files,
  like `asset_host_for`. Every layout script, style, preload, icon, font and
  tinymce css goes through it. So do `LOCALE_TRANSLATION_FILE` and the
  criterion images on module and course pages.
  `ENV.ASSET_HOST` is the CDN host. The brand config URL is
  `"#{host}/#{path}"`; under a bare host, `cdn::tag_source` gives the
  `/javascripts/` or `/stylesheets/` path that Rails' tag helpers produce.
- **Bundle choice.** `production.rb` sets `USE_OPTIMIZED_JS=true`, so Rails
  always uses webpack-production in production. Rust now does the same when
  `RAILS_ENV=production`.
- **`files_domain` was localhost.** Rust's `files_domain` and default host
  came from the request. They now come from `config/domain.yml`
  (`HostUrl.default_host`, `file_host` and `protocol`). The dashboard page
  views origin uses `HostUrl.protocol`.
- **Extra course breadcrumb and `ENV.badge_counts`.** These only appeared
  with `Accept: */*`. `get_context` adds the context crumb and sets badge
  counts only when `request.format.html?` is true, and Rails does not treat
  `*/*` as html. `Ctx.format_html` ports that check
  (`page::request_format_html`). courses#show adds its own crumb and badge
  whatever the format, so `home_html` keeps those.
- **TIMEZONE Etc/UTC instead of America/Denver.** This did not reproduce on
  a fresh snapshot, because the cause is state. Rust's login wrote UTC (or
  the raw column) to `users.time_zone`. Rails'
  `Pseudonym#login_assertions_for_user` assigns the account's
  `default_time_zone` name. So any bench user who had once logged in through
  Rust was stuck on UTC. `time_parse::login_asserted_zone` is now used by
  password, OIDC and Respondus logins.
- **Module markup.** Rust was missing the ERB comments and the `" ... "`
  class padding in the module item `li`. Wiki page lists use
  `best_unicode_collation_key` (`COLLATE "und-u-kn-true"`).
- **Recent feedback order.** Rails runs `sort_by{...}.reverse` on a stable
  sort, which flips ties. Ties are now broken by `s.id ASC`.
- **Footer.** Added the `show_opensource_linkback` setting link.

## Commits

- bd01bdcad26 Assert the account time zone name at login
- bd59473fad5 Match Rails on page CDN host, bundle and format

`ctx.rs` (new `format_html` field) and the `page/` changes are shared-code
edits. Both are backwards-compatible: `for_service` sets
`format_html: false`, and every existing signature still works. They are in
bd59473fad5 together with the code that depends on them.

## What's left

- `image_tag` and `path_to_asset` calls in page bodies outside modules and
  course home (for example the assignment pages) and the `mobile_login`
  layout do not get the CDN host yet. They should use `Assets::tag_path`.
- The OneTrust consent footer link is not ported.
- `get_context` crumbs for account and group contexts do not check
  `format_html` yet.
- Other `http://{default_host}` builders (for example `image_origin`) should
  use `context_pages::protocol`.
- An empty-string CDN host is not handled. Rails would use `""` as the host.
- The recent-feedback tie order matches Rails' usual Postgres plan, not
  every possible plan.
- No spec patches. No new crates or dependencies.
