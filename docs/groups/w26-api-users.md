# Wave 26 API and users

The baseline is `4a8bbeffaa5`. Counts include comments and declarations,
matching the cp25 grep. No new dependencies. After the split at
`8559a3a9dd0`, the API has nine matches in web-core. The user routes
have one in web-core and three in web-users. All gate runs preceded
the split.

| Path under web/src | Before | After |
|---|---:|---:|
| api | 46 | 9 |
| routes/users and routes/users.rs | 20 | 4 |

## Changes

- `a657e4d55e4` parses JSON and multipart text parameters, carries
  Ruby numeric spellings in Param (including nonfinite numbers), handles
  the two overflow responses and chooses the locale for anonymous API
  refusals. Named rescue exits are now constructed with Self. This removes
  literal grep matches for exits that already answered locally. An
  unsupported context can still require Rails. Two previous matches
  for CtxError::Unsupported now share the From conversion via Self(what).
  Neither of those two removals from grep represents new coverage.
  Auth and shell own unsupported token scopes and session providers.
  The write-safety scanner went from 78 to 77 because the duplicate
  context conversion in run_parsed disappeared from its lexical scan.
- `456df81c38f` computes labels from TZif transitions and footer rules.
  All 160 labels matched Rails on 2026-02-23, 2026-12-10 and 2027-02-15.
  The February check covers Casablanca during Ramadan.
- `fbaac807d46` handles Kaltura media downloads, Diigo service registration
  and bookmark search. The tests use private Kaltura and HTTPS Diigo fakes.
  Redirects stay on the service origin. Diigo's eight-second lookup pacing
  is not emulated.
- `c8a5e50a26e` preserves the session and flash through user updates and
  uses the profile URL when redirecting without a referrer.
- `d3551357f59` implements Google Drive OAuth with a signed state and
  a session nonce. Tested authorization, callback, account registration
  and two different unauthorized responses on the shared private fake.
- `43a682c3ad6` handles local user merges and splits when another shard
  is listed, the test student failure, destination name defaults and
  noncolliding conversation participants. It also reports nil and empty
  global grading schemes at the point of display. The first guard request
  omitted the grade caller. The corrected request included both sides of
  the shared DB helper signature.
- `aa8b5f2e6d5` translates structured API refusal messages without
  changing the other fields or consuming a response body after a write.
- `e494dd65276` handles serialized module data, including Psych errors
  and Ruby indexing failures, and retains pagination on raised errors.
  Unknown nonbuiltin tags assume a missing class. Rust cannot inspect
  the running Ruby application's constants to distinguish every case.
- `117c8803ecf` uses configured LDAP providers for observer and profile
  credentials and handles parent registration session errors.
- `528114eef86` adds replay cases and seeds to the wave 25 harness.
- `d5e9d7ac3ad` scopes mapped SIS and integration ids to the request domain.
  Numeric-only collections miss unsupported columns. InstAccess can
  resolve deleted courses and log first-page index activity for token
  requests. The auth id resolver and its callers changed together.
- The concurrent shell change `374dfdbaa57` removed the user page view
  guard. Auth already implemented non-200 CAPTCHA failures in
  `63e4fe0a1c7` before this baseline. Ruby's object address is synthetic.

## Checks

- Gate 1 compared HTTP and all public table rows on slot 12. Gate scripts
  are under `rust/scripts/w25-api-users`. The first group passed 108 cases
  (9 downloads, 40 Oj, 7 multipart, 24 contexts, 21 zones and 7 bookmarks).
  The 1,028-level payload saved, 1,029 dispatched /500 and deeper payloads
  took Rails' failsafe path.
- The second group added 102 cases. Session updates (4), observee and
  password requests (8), local merge/split (4), merge/split with private
  and group conversations (4), grade display (5), rubric data (4),
  mapped ids (14), module data (13), Drive (7) and deleted courses (39)
  all matched. The latter sent InstAccess, session and anonymous requests
  to 13 routes. The module tests include error report writes and pagination
  headers. The harness checks the serving server, normalizes volatile
  profiling numbers and tolerates inter-tag whitespace on the section page.
- Gate 2 first group passed 2,382 examples across 113 files in Rust after
  a planner retry. The initial Rust runs logged 21,941 requests, no proxy.
  Rails alone failed two RCE Next focus checks. The planner example refreshed
  before submitting its request. A slot-only wait for AJAX passed 45/45 in
  both modes. The coordinator landed
  the wait in `d60978fd037`. The observer announcement check similarly
  read the URL immediately after a click. Waiting for the discussion URL
  passed 21/21 in each mode and landed as `bb3f73ac213`.
- The additional user group covered 15 spec files and 605 examples.
  The initial 2,119 requests all stayed in Rust. Only the observer wait
  above failed. Eight focused files passed 430/430 after the corrections
  (919 Rust requests). The 15 SIS files passed 415/415 on both servers
  (1,430 Rust requests). The larger context group exercised the controllers
  using the shared course finder. The 182 files ran 4,633 examples,
  logging 40,357 Rust requests and no proxy. Seven failures on Rails,
  four on Rust. The moderation file passed 30/30 on retry on each server.
- Selective release opened an assignee list before focus and scrolling
  settled on a new card. The available-from date also reset 8 AM to
  midnight. Waiting for the new card, focus, scroll position and date
  input values passed 94/94 on both servers. Landed as `38d1f3d6a6f`.
- Grade detail had two Rust misses in the first run. A trial cell wait
  still failed on two different examples. An instrumented retry missed
  six cells and captured five DOM dumps, each with assignment headings
  and zero grid rows. This matches the frontend initialization race in
  cp24 and cp25. The trial wait and diagnostics were discarded.
  All nine distinct misses passed unchanged on both servers on retry.
- Concurrent merges prompted repeat builds and focused checks. After
  mapping and error handling changes, repeated observer, mapped ids,
  module YAML, contexts, Oj and deleted-course probes, then the affected
  module and pseudonym specs. The page helper export in `021cb6038a4`
  prompted another module, Drive and deleted-course pass. The LDAP
  re-export left the merged finder files byte-identical. After the module
  re-export in `d2a645b16e8`, rebuilt and compared all 13 module and
  39 deleted-course probes again. All 52 matched. During the queue wait
  `e14940db34b` changed a course export and unrelated accessibility
  scan handlers. The guard built the combined change. Verified each of
  the 33 landed files against the three-way merge.
- Gate 4 lowered the parser stack budget from 37,040 to 35,000. The
  1,000-level request changed from 200 to 500 and lost the preference
  write. Restored the source and checked the diff before committing.
- Notes and run logs are in `/scratch/wave26/api-users`.

## Remaining boundaries

- `api/mod.rs` contains the Fallback tuple struct declaration. The three
  matches in `api/format.rs` are two doc lines and one controller-dependent
  exit. The slot probe sent 80 requests covering ten routes, four suffixes
  and signed-in and anonymous viewers. Signed-in JSON returned 200 for
  sections and groups, 302 for gradebook uploads, 406 for rubrics and
  question banks and 500 for roster, grades and quizzes. The owners of
  those page actions must supply each format and the static sibling
  actions such as gradebook_uploads#new. The groups HTML control also
  varied between Rails requests.
- `api/locale.rs` still gates signed-in English-only handlers. Their
  action-specific copy belongs to the accounts, course settings, dashboard,
  pacing, gradebook, inbox, modules and other calling controllers.
  Localizing the standard error envelope cannot translate that content.
- The four `api/raised.rs` exits depend on flag evaluation, DB row decoding
  or the core YAML codecs. Flag policy must resolve unported rights and
  individual DB owners must match the SQL column types. Psych accepts
  forms the core parser rejects, so parser failure alone cannot establish
  a Ruby exception. Binary data, complex hash keys and incomplete typed
  objects can also exceed the YAML JSON encoder's supported shapes.
- User destroy still calls the DB cascade guard for downstream callbacks
  including assignment overrides, moderation, appointments, conferences,
  nonstudent enrollments and Microsoft Teams sync. Merge and split depend
  on enrollment and dependent model callbacks and inbox's conversation
  coalescing when participants or private hashes collide. A real remote
  shard needs the shell shard dispatcher. A valid message reply needs
  IncomingMail, inbox, discussions and submissions to implement reply_from
  and the notification bounce path.
- Param retains arbitrary numeric spellings. Converting to serde_json in
  a downstream handler may still round large integers. File uploads go
  through the existing file dispatch. A handler reading an uploaded file
  as a scalar needs that handler's UploadedFile semantics.
