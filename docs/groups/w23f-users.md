# Wave 23 finisher: users and profile

Landed the whole wave 23 users patch as `c731dce0fe0` (one request:
its shared and area files only build together). Nothing is left over,
so there is no left.patch.

## Fallback( counts

- users/profile (`routes/users*`, `routes/profile.rs`): 168 -> 35.
- w23 area.paths (adds db and auth files): 211 -> 77.
- All 51 touched files: 402 -> 268.

## Gates

- Gate 1 (slot 10, HTTP and full DB diff, logged out and unauthorized
  cases included): 613/616 on the rebased build, 0 proxied. Diffs:
  `user_services json unregistered` and both `ulopen` cases lack
  Rails' `_normandy_session` Set-Cookie. All three fail the same way on
  the cp22 binary, which also had 4 more diffs in set `a` that this
  commit fixes. The two last rebases reran the sets they touched
  (k5, pages, profiles, student_profiles: 115/115; association, mail
  and signup sets: 269/270, the one cp22 diff).
- Gate 2 rust, the worker's 95 check-suite files: 2818/2822. Rails ran
  them 2820/2822. All 4 Rust failures pass on rerun. The rerun hit one
  other assign-to-tray example, and that file also fails one example
  Rails-only, so it is flaky in both modes. Profile and notification
  files on the final rebase: 128/128.
- Gate 2 rust, the 81-file extension (after landing): 1456/1477, 0
  proxied. calendar2_month (1 example) and discussions_new_page (20)
  pass Rails-only. discussions_new_page also fails 51/59 on
  `c731dce0fe0^`, so it predates this commit (see below).
- Gate 3: served rust=21954 / proxy=0 (95 files), 15601 / 0 (81 files).
- Gate 4: mutated `api_update_action` (short_name + "x"). Gate 1 set
  `a` caught it (`api update override_sis_stickiness=true`).
- Write safety: only the existing bookmarks.rs entries.

## Merges on landing

- profile.rs: upstream extracted `notification_options`; it now reads
  raw preferences YAML with the patch's `yaml_scalar`.
- e0ffdfca6d2 (accounts shared helpers) touched the same users code.
  Kept its `mail_address_valid` as an alias of the patch's full
  Mail::Address `email_address_valid`, kept `pg_class` public, and
  kept `rebuild_account_associations` as a wrapper over the patch's
  `reconcile_associations`. The accounts finisher's pending work also
  edits users/confirmations.rs, merge.rs, users_rows.rs and
  registration.rs, so it has to rebase onto `c731dce0fe0`.

## Regression found (not this commit)

discussions_new_page_spec fails in Rust mode on rust-port (the form
never renders: `$ is not defined`, `Topic Title` missing).
A bisect in Rust mode on this one file found the first bad commit:
`e0ffdfca6d2` (accounts shared helpers) fails 22/59, and its parent
a920bcf6366 passes 59/59. c8e2a675cd9, cc9cea8a236 and f7580d2307f
pass. 81f875da522 fails 51/59, and 7328d8e2e86 (grading build) 40/59.
The page HTML and ENV for a plain teacher match Rails byte for byte,
so the cause is probably in that commit's shared page changes
(layout `initial_env_shell`, shell k12 brand and nav menu links) or a
request the form makes. Owner: accounts.

## Left (35 sites)

Owners outside users: recaptcha and session state (shell), Google
Drive, Kaltura, diigo and bookmark services (shell, external HTTP),
SAML, LDAP and login registry (auth), user merge and split across
shards and dependent-model callbacks (Switchman, other models),
conversation splits and message replies (calendar-dash), page views
pv4, the unparsable grading standard (grading), ICU and non-ASCII login
lookups (shell), and the generic `map_err(|u| Fallback(u.0))` sites
that forward the shared user-save helpers' named reasons.

Slot 10, Dec 12 16:20 UTC to Dec 13. 0 new crates.
