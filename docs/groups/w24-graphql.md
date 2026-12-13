# Wave 24: GraphQL (slot 5)

## Landed

- 79c83585e7c serves nine GraphQL fallbacks in Rust:
  - `CreateDiscussionEntry` Discussion Mention: a new shared
    `MentionBroadcast` in `notifications.rs` (email, daily
    summaries, dashboard). It reads `Message not included` for a
    recipient who can't read the entry.
  - `CreateDiscussionTopic` observer alerts, through a new shared
    `discussions::enqueue_observer_alerts`.
  - rubric assessments for an earlier attempt (`GetRubric`,
    `GetReviewerSubmission`) from `RubricAssessment` versions, and
    the rubric YAML decode error as Rails' 500.
  - locked attachments on `StudentSubmissionComments` (url null).
  - Kaltura module item thumbnails.
  - peer review assignment description locks: unlock and lock
    dates with overrides, module locks, and the
    `touch_on_unlock_if_necessary` job.
  - the `submit_homework` precheck and error on graded entries.
- 79c83585e7c also narrows four fallbacks:
  - the InstFS thumbnail needs a thumbnailable file.
  - `publish_final_grade` needs the `grade_export` plugin.
  - the topic a11y scan needs the root account's
    `accessibility_automatic_scanning` flag.
  - the peer review lock needs a discussion, quiz or wiki page
    submission type.
- 79c83585e7c also fixes what it exposed:
  - `New Discussion Entry` and `Announcement Reply` now write
    summaries and dashboard items instead of proxying.
  - stream item YAML folds long values as Psych does.
  - a new entry's stream item has Rails' `TimeWithZone` times, and
    it stays unread for a self-mention.
  - stream item upserts no longer spend a `stream_items` id.
  - assessor `shortName` falls back to `name`.
  - a module-locked assignment creates the user's progression.
- ad558b720ec follows up:
  - mentions are created in Postgres' order, as
    `User.where(id:)` does.
  - an author block with no avatar shows Rails' fallback,
    `/images/messages/avatar-50.png`.

`Fallback(` under `routes/graphql*`: 60 to 51 (`fb(` 20 to 19).
Proxied GraphQL: 0 in the cp23 runs, 0 of 1136 requests in this
gate 2.

## Gates

- Gate 1 (`rust/scripts/graphql/w24`):
  - rubric_versions: 89/89 identical. 2 cases are proxied: the
    discussion-type peer review fallback that stays.
  - observers: 4/4. a11y: 2/2.
  - kaltura: 4/6. The 2 others differ only in error_reports
    backtrace and hash.
  - mentions: 7/7 served. Six differ only in the delayed job's
    `xlog_location`. The two-mention case can still order its
    mentions differently: Rails' unordered `User.where(id:)`
    follows heap order, which moves as the request updates user
    rows. One run matched, the next did not.
  - w23 regression sets (discussions, modules, assignment,
    checkpoints, edits, dates): no diff that w23's verified runs
    lacked.
- Gate 2, 9 check-suite files (announcements_teacher,
  assignments_rubrics, peer_reviews_student, student_comment,
  course_modules2_student, discussions_reply_attachment,
  discussions_threaded, speedgrader_rubric, peer_review_rubrics):
  - Rails mode: 226/227. One discussions_threaded network
    interruption example failed in Rails mode alone.
  - Rust mode: all pass. 4 files were rerun on the final binary
    after a concurrent run of mine tainted them: 103/103.
- Gate 4: inverting the mention readable check failed all 7
  mention cases.
- Write safety: only the existing bookmarks.rs and sis_imports.rs
  warnings.

## Left (51 sites)

- Kaltura media sources (5: comment media x2, conversation,
  AddConversationMessage, CreateStudentSubmissionComment): need a
  Kaltura client with Rails.cache. Owner: files.
- InstFS thumbnail (credentials, app host): files.
- Outcomes service alignments (2): outcomes.
- LTI asset processors (4): lti.
- Plagiarism on graded entries (2): grading/lti.
- `publish_final_grade` with grade_export (SIS export): grading.
- `update_submission_score` GradeError (ops_w12_writes): grading.
- peer review submission media and attachments: needs canvadocs
  `submissionPreviewUrl` (grading/files).
- peer review description for discussion, quiz and wiki page
  types: the submittable's own lock.
- moderated grading: anonymized assessor, moderated get_rubric.
- non-active rubric association: needs a port of
  `visible_rubric_assessments_for`, whose rubric_association is
  the first grading one, active or not.
- CreateDiscussionTopic broadcasts (3): lock_at in the past,
  graded, group category, overrides, section-specific, group
  announcements. UpdateDiscussionTopic (`fb(` 19): publish,
  overrides, sections, links, assignment removal.
- topic a11y scan with automatic scanning on: Scannable's scan
  job (discussions/accessibility).
- login redirect with session state, scoped tokens: auth.
- dispatcher sites (unported op, projection miss, document
  outside the ported fields, variables Rust can't coerce): these
  need the whole schema.
- impossible-data contexts (topic or group without course,
  conversation, outcome group and RubricQuery context types) and
  `other_node` (GraphQLNodeLoader for ~58 types).
