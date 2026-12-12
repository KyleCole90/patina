# Wave 23 auth

From `d6b92e350f3`, slot 1. The area has 240 literal `Fallback(`
occurrences, down from 305. That is 65 fewer. There are still real
proxy paths outside the check suite.

## Landed

- `259f0504a6c` returns the login debugging partial after writing Redis,
  uses global provider IDs, handles unsupported providers, and shares
  the root account check with LDAP diagnostics.
- `01fa5fcd0fe` saves the error ID and sweeps the flash together. The
  page wrapper had sent the request to Rails after writing ErrorReport,
  producing a second row. User context errors now load the viewer's zone.
- `d102280d60d` validates login confirmation after authorization, checks
  the Rails repeated character and keyboard sequence rules, and shares
  ActiveModel error output.
- `7f4a13bb26b` handles channel validation, bounce and retirement
  effects, and filtered resets with a shared Ruby job.
- `ec175e1539a` handles developer key scope policy, expiration limits,
  activation and the default shard's token counter behavior.
- `899d7204f11` preserves signed redirect URL fragments, reports bad
  claims and URIs, derives missing RSA key IDs and parses rotation dates.
- `f012e75bff2` adds HTTP and public-schema comparisons under
  `rust/scripts/w22-auth`, including Rails setup and served-by checks.
- `af3d53d78ba` shares optional robot indexing, captcha and notice
  rendering. Merged wiki mounts and the MP4 route from the shared branch.
- `76adfa752c7` uses one login form renderer on GET and failed POST.
  It covers Canvas and LDAP forms, mobile status, localized assets,
  branding, observer registration, test captcha settings, missing
  templates, XHR caching and redirects.

## Counts

Literal occurrences in `rust/crates/web/src`. The first ten rows are
relative to `routes/auth/`. The count includes constructors and patterns
such as `Err(Fallback(why))` and sentinels handled by the Rust rescue
layer.

| File | Before | After |
|---|---:|---:|
| cc_extra.rs | 5 | 0 |
| communication_channels.rs | 15 | 9 |
| login.rs | 30 | 24 |
| login_pages.rs | 29 | 9 |
| login_redirect.rs | 9 | 7 |
| mobile_login.rs | 2 | 0 |
| provider_debugging.rs | 4 | 0 |
| providers.rs | 19 | 15 |
| pseudonyms.rs | 14 | 10 |
| tokens.rs | 9 | 1 |
| routes/security.rs | 9 | 5 |
| Other auth, API and session files | 160 | 160 |
| Total | 305 | 240 |

## Verification

- `proxied-hits.py` on cp22-rust and cp22-proxied found zero
  auth-owned requests. The two anonymous course and quiz requests share
  a reason string with login_redirect.rs but enter the course and quiz
  renderers. No unregistered routes in this area. The targeted replay
  had zero proxies in 3,928 served log entries across 41 files.
  No fresh full checkpoint was run.
- 159 of 159 positive comparisons matched on both servers including the
  public schema via gate_db. Groups were login pages 44, branded 4,
  captcha 12, formats 4, individual logos 2, policy 15, debugging 15,
  tokens 20, channels 25, existing channels 6 and security 12. Each
  comparison checks the Rust server's served marker. Use
  `EXTRA_SEED=<name>.rb` for policy, debugging, token_scopes, channels,
  logo, missing_logo and security. Use `login_pages.rb` for pages.
  Brand uses AUTH_BRAND=1 and ONLY=spanish. Captcha uses AUTH_CAPTCHA=1
  and ONLY='captcha|modern|observer'. No extra seed for formats and
  comm_channels. Run on one isolated slot. These fixtures reset its DB.
  All 66 login comparisons passed after merging the shared routing change.
- 647 examples passed in both modes. Login used 28 files with 301
  examples, the other 13 files had 346. Registration first read a blank
  heading on back navigation, passed on retry and in the final unchanged
  301-example run. The visible heading wait in
  `teacher-registration.patch` passed 5/5 in both modes using a bind
  mount. The commit script refuses files outside rust/, so the
  coordinator must apply the patch to change the Selenium source.
- Gate 4 rebuilt and reverted eight mutations. Seven changed the HTTP
  response and one changed delayed_jobs while keeping HTTP identical.
  The initial normalizer masked the changed OAuth state. Comparing that
  redirect verbatim caught it on the same gate4 mutant binary and the
  reverted server matched. Route-table test passed. Write-safety checks
  had three pre-existing bookmarks.rs findings and none in these edits.
- Logs and exact spec arguments are in `/scratch/wave23/auth`.
  Gate 1 summaries are in `final-summary.log`, the negative cases in
  `mutant-*.log` and the final spec runs in `rust-final-login.log`
  and `rust-more.log`.

## Remaining work and dependencies

- Courses and quizzes own anonymous home and show pages. Users owns
  the profile password-session redirect. Shell owns multi-root branding,
  flash shapes outside SessionHash, and the shared unauthorized account
  page that refuses a different domain root. The auth diagnostic denial
  passes within the root. A separate cross-root denial still proxies.
- Auth keeps the stricter cross-account check in `works_for_account`.
  The separate `isolation` fixture reproduces the difference. OSS Rails
  accepts an ordinary user's cookie on a second root. Rust rejects it.
  Changing that policy needs a coordinator decision.
- Auth and the coordinator need a test identity provider for OIDC and
  OAuth callbacks, signed SAML responses and logout, CAS tickets, and
  live metadata refresh. LDAP binds, lookup and JIT need a directory.
  Several unusual parameter, nonce, timeout and stored-provider shapes
  in those flows remain unported. These are outside the passing suite.
- Auth with the shell and deployment owners needs production credentials
  and configuration support for encrypted credentials, Vault, Consul,
  provider plugins and non-test login. Auth with calendar-dash needs SMS,
  OTP delivery and SNS endpoint cases. Custom password dictionaries
  depend on attachment loading and Redis set population. Redis outage
  paths and non-RSA or malformed stored keys remain.
- The coordinator must approve dependencies for Pseudonym.normalize
  (stringprep), QR PNG output (qrcode and png), and signed XML if the
  shared crypto stack cannot support it. No dependency was added.
- Auth with users and accounts still needs the remaining web pseudonym
  edit, deletion and error responses, deleted roots and student-view
  refusals. Auth with lti-tools needs OAuth developer-key and client
  credentials flows. Mobile consent, session token redirects, reaccepting
  terms, remember-me and logout session variants need coordinated
  session and shell coverage. The invalid nonpositive token page size
  needs a pagination decision because the Rails zero case can loop.
- The API layer retains shared control signals, unsupported request
  bodies, ID and locale guards, and error translations. Shell, users
  and course owners need to cover the corresponding page, localization
  and browser-locale save callbacks. Removing the sentinels requires
  changing the shared handler result and rescue contract.
