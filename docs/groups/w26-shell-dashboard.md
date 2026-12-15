# Wave 26 shell and dashboard

## Changes on rust-port

- a76e2c7d8bc keeps the appointment group's course on the edit page,
  including the permission failure. The teacher and subaccount admin see
  the editor, the student sees the course 401 and an anonymous user gets 302.
- 374dfdbaa57 serves synchronous page views through the pv5 client and
  shares signing with the asynchronous path. The private pv4 fake covers
  pagination, errors, CSV and JSON.
- 48ac585d7f2 loads sidebar quizzes, moderation and reviews, follows
  shard-relative stream items, resolves planner objects and repairs stale
  history names after rendering.
- aea27925680 waits for the InstUI options list to mount. The coordinator
  applied the spec helper patch.
- 5aa19d21a0f unwraps service keys with existing RustCrypto primitives.
  No new crates. The HTTP comparisons exercised wrapped tokens. I did
  not separately run the new key unwrap unit test.
- 935ed25bb9a opens service tokens in the API, LTI and refresh paths, handles
  HEAD and format errors, scopes dates to viewer and course, loads K-5,
  Horizon and root-specific navigation, and checks tools against the page
  asset. It also handles missing UUIDs and broken content links.
- e25eb9ec0cd activates a registered PostgreSQL schema within a transaction
  for jobs2 cluster counts, strands and singletons, and enqueues user
  merge work on the configured job shard.

## Literal Fallback( counts

Counts compare 4a8bbeffaa5 with 935ed25bb9a before the crate split.
Paths use the original web crate layout. The counts include pattern
matches and changes by other workers. In particular the page and chrome
dispatchers now share page::finish for the authenticity rescue and other
exits. Unsupported outcomes from other handlers can still reach the shared
proxy. These counts do not measure traffic.

| Web source under src | Before | After |
| --- | ---: | ---: |
| page/ | 26 | 0 |
| routes/dashboard/ | 24 | 0 |
| routes/chrome.rs | 5 | 0 |
| routes/page_views.rs | 1 | 0 |
| routes/users/custom_data.rs | 2 | 1 |
| routes/sis_jobs/jobs_v2.rs | 2 | 0 |
| routes/users/merge.rs | 6 | 2 |
| routes/lti/grade_passback.rs | 4 | 0 |
| routes/calendar/pages.rs | 1 | 0 |
| shard.rs | 1 | 1 |

The pv4 change removed one custom_data site and JOSE removed one
grade_passback site. Other workers removed the unrelated calendar and
grading sites and the registration guards in merge (43a682c3ad6).
The remaining custom_data case is messages#create reply_from.

## Verification on slot 11

Gate 1 used scripts/w25-shell-dashboard/diff.py with CASES_DIR pointing
at scripts/w26-shell-dashboard, PRESEEDED=1 and REQUIRE_RUST=1. It
checks served.py, HTTP responses, cookies and public database dumps for
write cases. This includes authorized, unauthorized and anonymous requests.

- Dashboard and appointment edits matched 26/26. Page views matched
  21/21 after correcting the unauthorized CSV response. Writes matched
  4/4. Additional planner object variations matched 14/14. The mixed
  sidebar ran three times. The stream fixture links a default course
  to a discussion item on another schema.
- The slot used scripts/fakes/pv4.py on a private Docker network.
  For JOSE, run tokens.rb with bundle exec ruby in the Rails container
  and set TOKENS to the resulting JSON file. The RCS header selects
  the test secret. This covers valid encrypted envelopes and malformed
  input, including an unknown RSA signing key.
- Jobs matched 9/9, merge 3/3 and split 3/3.
  The fixture assigns shard 126 to itself for jobs, grants site admin
  to the admin user and seeds a blocked strand and singleton there.
  Run merges first with ONLY=26452, then an admin merge alone to leave
  the pair merged, then ONLY=26453 for splits. The driver compares each
  side's appended canvas_test_shard_1.delayed_jobs rows except generated
  IDs, in addition to the public dump. It normalizes generated user UUID
  and pseudonym perishable token values for the fixture only.
- JOSE matched 21/21 and chrome 8/8, including error report writes.
  Pages matched 17/21 at baseline, 18/21 with a Denver viewer and New
  York course, and 15/21 in French. All were served by Rust.
  Question Banks and Course Settings differ in markup whitespace.
  K-5 grades lack the progress_pill bundle. Group JSON can vary between
  two Rails requests. French still has untranslated page-specific
  grade, quiz and course strings, and a translated 406 title where
  Rails uses English. These need work in the gradebook, quizzes,
  courses and page error templates.
- Broken links matched 5/6. Only the authorized teacher settings
  page differed, with the same markup spacing as above.
  The assignment links to a missing assignment and course settings.
  The fixture has no subscribed recipients, so notification delivery
  and digest rendering remain unverified.

Gate 2 ran 583/583 examples across 17 files in each mode for the first
set. The two user API and people files passed 289/289 in each mode.
These runs preceded the final job placement edit and the CSV header
correction was covered directly by Gate 1.

For forwarding the coordinator approved sampling ahead of checkpoint 26.
[The coverage manifest](w26-shell-dashboard-coverage.tsv) lists all 479
check-suite files from the traffic intersection. The sample includes
files with repeated hits, error dispatches, and a representative per
area. Its 56 files overlap the initial 96 by 31, giving 121 files tested
in both modes. Each mode passed 1363 of the first 1368 examples.
The ten distinct failures passed on both sides on rerun with the tray
wait. The 25 supplemental files passed 323/323 in each mode. Checkpoint
26 should run the full suite in both modes, including the remaining 358
files. An additional Rails-only chunk passed 725 examples and is still
listed for checkpoint coverage.

Gate 4 caught the changed appointment title, sidebar quiz action, pv4
429 message, wrapped GCM handling, local quiz date and invalid forwarding
response. It also detected the changed broken-link banner, incorrect
job schema and altered merge record. The mutations were reverted.

After merging shared course, session and assignment changes, I repeated
the JOSE, chrome, broken link and three page comparisons. Their counts
were unchanged after moving notification delivery to the response selected
by dispatch. The last grading merge removed a separate enum arm in
grade_passback and did not change the service token cases. Cargo check
passed on that merge. Write safety reported 74 warnings against 77 on
e14940db34b with no new warnings. The commit guard also merged API
access helpers and an enrollment section lookup from other workers.
The slot runs preceded those queue merges.

## Cross-area dependencies

The global ID guard in shard.rs remains. Its middleware also forwards
requests naming another shard. The account resolver needs the accounts
owner (other) and DB/policy support for loading and authorizing a foreign
account through downstream queries bound to public. Stripping the shard
would risk selecting an unrelated local row. The new jobs and stream
paths handle registered schemas on the same database. They do not
implement arbitrary remote database connections.

Open-source User#associated_shards returns the default shard. A second
registered shard alone does not require cross-server identity merges.
The two dependent model callback guards in users/merge.rs still belong
to api-users. Global-ID merges also need foreign user authorization.
