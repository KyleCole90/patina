# Wave 24: shell (slot 18)

Area: web/page, routes/chrome, rescue, misc, raw_request,
release_notes, page_views, security_yml, time_parse, db, and
unowned sites.

## Counts

`Fallback(` lines in the area: 88 at the wave 24 base, 49 after.
Twelve of the 49 aren't sites: the dispatch arms that forward a
Fallback (page/mod.rs 344, 357, 403, 407; chrome.rs 170, 689, 694,
1836, 1939) and `GradeError::Fallback` (submissions_grading.rs 35,
36, 3469). That leaves 37 sites, 3 of them new or restored (listed
below).

Proxied: cp23 had 0 in and out of the suite. Gate 2 (rust mode,
38 files) logged 4,907 requests served by Rust and 0 proxied.

## What changed

Commits: 99d5631260f (lock: ring), 8bfcfee372e (code). The
code was 3-way merged onto files' 5b7b242a4a6 in page/rce.rs.


- Release notes (`ReleaseNote`) are served in Rust: DynamoDB JSON
  API with SigV4 (`aws_sigv4.rs`, `dynamodb.rs`,
  `release_note.rs`). It covers index (bookmarks, langs), create,
  update, destroy, publish/unpublish, `latest`, `unread_count`
  and the site admin "Release Notes" tab. Rails' errors are kept:
  missing table, network, nil or missing creds.
- `vault.rs`: Rails' encrypted credentials (AES-128-GCM, `ring`)
  and the Vault flat file or HTTP KV, for `credential` and
  `aws_credentials`.
- 500 page that raises again: when the layout raises while
  `rescue_action_in_public` renders, Rails writes two
  ErrorReports and answers an empty 500. `render_raised_page`
  now does the same (`after_write::take_nested`). Before this,
  Rust recursed until the stack overflowed and the server
  crashed.
- Tool settings: `ToolSettings::label` returns the raw value.
  The tabs API writes it raw (`label: 7`), and HTML uses `to_s`.
  A global nav tool whose label isn't a String raises
  `gsub`'s NoMethodError when the layout renders.
- `ENV.help_link_name` and `help_link_icon` are the raw settings.
- groups#show: a deleted group redirects to its context with a
  notice (`find_group` isn't scoped to active groups).
- k5 account lists are shared (`page::k5_account_lists`),
  accepting digit-string ids like `Shard.global_id_for`.
- Batch 1 (context, shell, rce, rescue, raw_request,
  time_parse, inst_access, chrome captcha, dynamic_settings,
  misc mathman): Ruby-faithful raises instead of Fallbacks,
  using `page/ruby_yaml.rs` for `to_s`, `inspect` and
  NoMethodError text.

Crates: `ring` 0.17 added as a direct dependency of canvas-web
(already in the lock via rustls).

## Left, and who owns it

New or restored sites:

- routes/release_notes.rs 448 `User#save with callbacks`:
  saving `last_seen_release_note` when the user row needs
  `infer_defaults`. Owner: users-accounts (port of
  `User#infer_defaults`).
- page/context.rs 1677 `raised_in_layout`: a tool whose settings
  raise while its tab is listed. Rails lists tabs as the layout
  renders, after the action's writes. The page shell lists them
  before the action. Owner: none; it needs tabs computed at
  render time.
- page/shell.rs 254 help icon without an svg partial: Rails'
  message lists the deployment's view paths.

Callers' opt-ins (the handler areas own these):
context.rs 89, 304, 307, 310, 331, 781, 1104; shell.rs 414, 422,
507, 802, 1464, 1476, 1481; mod.rs 435, 449; layout.rs 244;
nav.rs 191.

- shell.rs 352 session state: auth-api.
- shell.rs 544 user uuid, 566 browser_locale save with
  callbacks: users-accounts (`infer_defaults`).
- error_pages.rs 538 broken content notification: files.
- rce.rs 459 display tool outside a page; 832 Redcarpet markdown
  for editor_button descriptions: none (needs a Redcarpet port).
- misc.rs 1976, 2019, submissions_grading.rs 5099 asset
  processor notifications: LTI.
- page_views.rs 228 PV4: dashboard, with grading_content pv5,
  dashboard/activity and users/custom_data.
- time_parse.rs 32 times outside chrono's range; 214 unknown
  tzinfo name: none.
- security_yml.rs 17 jwt key missing: callers.
- vault.rs 103 IAM auth: none (needs the AWS credential chain).
- rescue.rs 144: callers that build `RequestFacts::new` on body
  routes (audit, accounts course_reports, outcomes html, lti
  registrations, submissions audit).

For other owners:

- users-accounts: profile_settings.rs hardcodes
  `ENV.PROFILE.k5_user: false`. Rails says true for a k5 user.
  profile_api.rs has the logic. Also seen: the known Casablanca
  offset in the time zone list.
- auth-routes: login_pages.rs reads `help_link_name` with
  `str`, so a non-String setting shows "Help". Rails prints its
  `to_s`. The shared `vault::credential` can replace the local
  readers at login_pages.rs 459, auth/sns.rs 26 and 29, and
  discussions/llm_summary.rs 201 and 213. `aws_sigv4::sign_post`
  can replace the copies in sns.rs and llm_summary.rs.
- auth-api: security.rs 192 can use `ConsulError::raised`.

## Gates

- Gate 1 (slot 18, both servers, full DB row diff, logged-out
  and unauthorized cases): ddb 34/34 (release notes, with
  dynamodb-local), w24ctx 52/52, w24fake, w24raw, w24settings,
  group, release, rawreq identical. Differences left, all
  explained:
  - The Casablanca offset in /profile/settings' zone list
    (known since w16) in nav, layout, errors, avatars, w24*.
  - w24k5 /profile/settings `k5_user` (users-accounts, above).
  - w24settings2 /login/canvas help link text (auth-routes).
  - release_api: AWS's "Signature expired" message carries its
    own wall clock (seconds differ).
  - w24tools (a global nav tool with an Integer label): status,
    body and both ErrorReports match. Rails' dashboard report
    has `t=User;i=…` in meta_headers, and course pages skip
    the action's writes (content_participation_counts, wiki):
    Rust's course pages write after rendering, so a render
    raise comes first.
  - w24tools2 (`required_permissions: 5`): pages hand the
    request to Rails (`raised_in_layout`); the tabs API raises
    as Rails does.
- Gate 2 (slot 18, 38 files): rust mode 38/38 files with 0
  failures; external 37/38, with the BigBlueButton "Edit"
  click flaking once and passing on rerun.
- Gate 4: mutant (skip the `last_seen_release_note` save;
  redirect deleted groups to a wrong path) failed w24ctx
  (49/52) and ddb (28/34).
