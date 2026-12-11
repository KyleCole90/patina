# Wave 21: graphql-b (slot 5)

Area: `rust/crates/web/src/routes/graphql/` files sorting N–Z
(`ops_people.rs`, `ops_reads.rs`, `ops_w12_inbox.rs`,
`ops_w12_outcomes.rs`, `ops_w12_writes.rs`, `ops_w13.rs`,
`ops_w16_mentions.rs`, `ops_w16_notif.rs`, `ops_wave10.rs`,
`ops_wave6.rs`, `ops_wave7.rs`, `raised.rs`, `variables.rs`) plus
supporting `rust/crates/db/src/graphql_*.rs`, `inbox_store.rs`,
`submission_callbacks.rs`, and `rust/crates/web/src/{after_write.rs,routes/inbox/*}`.

## Summary Counts

Baseline: `be5a2440620` (start of wave 21). "After" reflects all 7
landed commits plus the 2 gated commits queued in
`/scratch/wt/commit-queue/` (`dIeb` and `ATy8`).

| Metric | Before (`be5a2440620`) | After | Delta |
|---|---:|---:|---:|
| Unregistered routes (`route-coverage.tsv`) | 0 | 0 | 0 |
| `cp20-rust` / `cp20-proxied` hits in area | 0 | 0 | 0 |
| `ops_people.rs` `Fallback(` | 9 | 0 | -9 |
| `ops_reads.rs` `Fallback(` (`fb(`) | 114 (3) | 2 (0) | -112 (-3) |
| `ops_w12_inbox.rs` `Fallback(` | 22 | 2 | -20 |
| `ops_w12_outcomes.rs` `Fallback(` | 30 | 0 | -30 |
| `ops_w12_writes.rs` `Fallback(` (`fb(`) | 43 (55) | 15 (43) | -28 (-12) |
| `ops_w13.rs` `Fallback(` | 1 | 0 | -1 |
| `ops_w16_mentions.rs` `Fallback(` | 4 | 0 | -4 |
| `ops_w16_notif.rs` `Fallback(` | 13 | 0 | -13 |
| `ops_wave10.rs` `Fallback(` (`fb(`) | 68 (52) | 27 (27) | -41 (-25) |
| `ops_wave6.rs` `Fallback(` | 40 | 1 | -39 |
| `ops_wave7.rs` `Fallback(` | 60 | 8 | -52 |
| `raised.rs` `Fallback(` | 0 | 0 | 0 |
| `variables.rs` `Fallback(` | 1 | 0 | -1 |
| **Total `Fallback(` in area** | **405** | **55** | **-350 (-86.4%)** |
| **Total `fb(` in area** | **110** | **70** | **-40 (-36.4%)** |

7 of 13 files are at 0 `Fallback(`; 3 more have only 1–2 external-HTTP
or shared-adapter sites (`ops_reads.rs`, `ops_w12_inbox.rs`, `ops_wave6.rs`).

## Changed

### Landed on `rust-port` (7 commits)

1. **`77480f2686b`** — `web: expose note_team helper on after_write`
   - Exposed `after_write::note_team` so `DeleteConversations` stamps
     `ErrorReport` team `vice` on wrong-type id 500s (closing the wave 20
     carryover).
2. **`6a0333b1a6d`** — `graphql: remove all fallbacks in ops_w12_outcomes`
   - Eliminated all 30 `Fallback(` sites (`30 -> 0`) in outcome creation,
     update, alignment, and calculation-method/mastery validations.
3. **`dd07fc61f1b`** — `graphql: port ops_reads part A and mentions fallbacks`
   - Eliminated all 4 `Fallback(` sites in `ops_w16_mentions.rs` (`4 -> 0`)
     and the first wave of `ops_reads.rs` (`ViewableSubmissions`,
     `SearchOutcomeAlignments`, `GetCourseAlignmentStats`, course/user
     context helpers).
4. **`77c188657ed`** — `graphql: remove fallback in variable coercion`
   - Eliminated the last `Fallback(` in `variables.rs` (`1 -> 0`).
5. **`820471291e4`** — `graphql: remove fallbacks in people, w13, and notif ops`
   - Eliminated all remaining `Fallback(` sites in `ops_people.rs`
     (`9 -> 0`), `ops_w13.rs` (`1 -> 0`), and `ops_w16_notif.rs`
     (`13 -> 0`, including notification preferences for another user via
     `read_profile`/`read_email_addresses` across shared courses/accounts).
6. **`89c8426df46`** — `graphql: port inbox and grading write fallbacks`
   - Reduced `ops_w12_inbox.rs` (`22 -> 2`), porting `CreateConversation`
     wrong-type `conversationId` (`known_users` `.to_i` 500 only on
     unknown recipient), `DeleteConversations` wrong-type ids (`vice`
     team), pending temporary enrollment recipient exclusion, and Kaltura
     plugin check (`kaltura_plugin_settings`).
   - Reduced `ops_w12_writes.rs` (`43 -> 15`, `55 -> 43` `fb(`), porting
     grading schemes (`effective_grading_standard` with id 0 handling),
     section-limited postable submission filtering, peer review
     allocation rules, submission read-state batching, and YAML error
     handling.
7. **`1b1ac63dd12`** — `graphql: remove wave 6 fallbacks except Kaltura HTTP`
   - Reduced `ops_wave6.rs` (`40 -> 1`), porting submission comment
     creation (attachments, media objects, group member comments,
     instructor posting, Kaltura plugin check), avatar URLs, widget
     layout validation, and custom grade statuses.

### Built, Gated, and Queued in `/scratch/wt/commit-queue/` (2 commits)

8. **`req.1796952266701752892.dIeb`** — `graphql: remove remaining ops_reads fallbacks`
   - Reduces `ops_reads.rs` (`-> 2`, `fb(` `-> 0`): ports
     `grading_standard_json`, `GetAssignments`, `GetStudentAssignment`
     (rubric assessments, LTI asset processors/reports, human-formatted
     file sizes and `/files/:id/download?download_frd=1`), and
     `GetProgressOverview` observer cookie handling.
9. **`req.1796952269709781396.ATy8`** — `graphql: port wave 7 and wave 10 discussion fallbacks`
   - Reduces `ops_wave7.rs` (`60 -> 8`) and `ops_wave10.rs` (`68 -> 27`,
     `fb(` `52 -> 27`): ports splitscreen pref, topic/entry participant
     mutations, read-state batching, `CreateDiscussionEntry` (validations
     with 422 `Api::Errors::Reporter`, `operationName`-gated page views,
     HTML sanitize, mentions, MV, streams, graded/checkpoint submissions,
     module actions), `GetEducatorCourses` ICU ordering,
     `Update/Delete/RestoreDiscussionEntry`, and
     `Create/UpdateDiscussionTopic` validations, `save_lock_preferences`
     ordering, `fancy_midnight` (`23:59:59.999999`), HTML sanitize,
     streams, and time zones.

## Gates

All gates ran on slot 5 against the incremental `--profile gate` musl
binary (`/scratch/cargo/w21-graphql-b/.../gate/canvas-server`).

- **Write safety** (`python3 rust/scripts/write-safety/check.py`):
  `0 fallback(s) after a write`.
- **Gate 1 (HTTP + full DB row diff, slot 5)**:
  - `ops_reads` Part B (`gate1_b4_v3.log`): **14/14 identical, 14/14
    Rust-served** (`GetAssignments`, `GetStudentAssignment` with
    attachments/rubrics, logged-out, unauthorized).
  - `ops_wave7` + `ops_wave10` (`gate1_b8a_v4.log`, `gate1_b8b_v4.log`):
    **100% Rust-served** across all 9 `cases_b8a` + 11 `w7_ce_*` + 8
    `w10_ue/de/re_*` + 8 `w10_ct_*` + 6 `w10_ut_*` cases; zero real
    diffs (`w7_ce_max_depth`/`w7_ce_deleted_topic` 422 `DB same`,
    `w10_ct_*` 8/8 byte-identical `DB same`, `w10_ut_*` 5/6 byte-identical
    and 1 YAML key-order only; remaining diffs only 500 backtrace
    hostname or Postgres WAL `xlog_location`).
  - Earlier landed batches (`ops_w12_outcomes`, `ops_reads` Part A,
    `ops_people`/`ops_w13`/`ops_w16_notif`, `ops_w12_inbox`/`writes`,
    `ops_wave6`): all passed Gate 1 HTTP + DB row diffs before commit.
- **Gate 2 & Gate 3 (Selenium check-suite, slot 5)**:
  - `student_grades_page_spec.rb`: **18 examples, 0 failures**;
    `student_grades_page_assignment_details_spec.rb`: all GraphQL
    examples passed (1 pre-existing HTML non-GraphQL quantitative-data
    failure).
  - 6 discussion Selenium specs (`discussion_entry_restore_spec.rb` 6/0,
    `discussions_split_screen_spec.rb` 7/0,
    `discussions_threaded_spec.rb` 50/0,
    `discussions_edit_page_spec.rb` 70/0,
    `discussions_new_page_spec.rb` 59/0,
    `discussions_overrides_spec.rb` 9/0 + 2 pending): **201 examples, 0
    failures**, **1,012 / 1,015 GraphQL requests (99.7%) served by Rust**
    (only 3 `UpdateDiscussionTopic` proxied for `assignment dates differ`).
- **Gate 4**: passed (`GATE4_CAUGHT_MUTANT` in
  `/scratch/wave21/graphql-b/gate4.log`).

## Left, and why

55 `Fallback(` sites (and 70 `fb(` closure call sites) remain across 6
files:

### External HTTP services (10 `Fallback(`)
- **Outcomes Service HTTP (2, external service)**:
  `ops_reads.rs:3147,3250` (`GetCourseAlignmentStats`,
  `SearchOutcomeAlignments` when external Outcomes Service is enabled).
- **Kaltura HTTP (2, external service)**:
  `ops_w12_inbox.rs:1356` (`AddConversationMessage kaltura mediaSources`),
  `ops_wave6.rs:4440` (`CreateStudentSubmissionComment kaltura mediaSources`).
- **LTI Asset Processor / PNS (4, owner: `lti-tools`)**:
  `ops_wave7.rs:2671` (`CreateDiscussionEntry`),
  `ops_wave10.rs:2361,2569,2885` (`Update/Delete/RestoreDiscussionEntry`).
- **Turnitin / plagiarism callbacks (2, owner: `submissions`)**:
  `ops_wave7.rs:2761,3371` (`CreateDiscussionEntry graded topic plagiarism`).

### Cross-area helpers (7 `Fallback(`)
- **Shared REST delegation error (1, shared `rest_json`)**:
  `ops_w12_inbox.rs:307` (`RestResult::Err`).
- **Submissions grading / `submit_homework` (3, owner: `submissions`)**:
  `ops_w12_writes.rs:734` (`sgrading::GradeError::Fallback`),
  `ops_wave7.rs:2971,3305` (`CreateDiscussionEntry graded topic submit_homework`).
- **Module tag progression (1, owner: `modules`)**:
  `ops_wave7.rs:2800` (`CreateDiscussionEntry module tag`).
- **Mention broadcast notification (1, owner: `notifications`)**:
  `ops_wave7.rs:2816` (`CreateDiscussionEntry mention notification`).
- **Shared helper used by `ops_wave10` (1)**:
  `ops_wave7.rs:1785` (`parse_id_var` helper still called by
  `CreateDiscussionTopic`).

### `CreateDiscussionTopic` / `UpdateDiscussionTopic` complex edges (38 `Fallback(`, 70 `fb(`)
Cross-domain orchestrator edges spanning `assignments` (checkpoints,
overrides, assignment date sync, peer reviews, assignment removal,
SLM cascades, `can_duplicate`/`unpublishable`), `discussions`
(announcement lock rules, stream clear job, kept attachment lock/state,
group category subtopics with replies, topic links), `notifications`
(broadcast notifications, observer alerts), `enrollments` (temp
enrollments), and `lti-tools` (`a11y_checker_additional_resources`):
- `ops_w12_writes.rs`: 14 `Fallback(` + 43 `fb(` (lines 1174–2045:
  graded topic assignment/override/checkpoints/remove-assignment wrapper).
- `ops_wave10.rs`: 24 `Fallback(` + 27 `fb(` (lines 780–1612
  `CreateDiscussionTopic`, lines 2944–3563 `UpdateDiscussionTopic`).
