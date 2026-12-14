# Wave 25: GraphQL

Area: `routes/graphql*`. Worker slot 10. Order from the brief:
UpdateDiscussionTopic, moderated grading, grade export, canvadocs
preview, Kaltura and InstFS thumbnails, outcomes service.

## Counts

- `Fallback(` in `routes/graphql*`: 51 before (c920e64973f), 49
  after. `fb("` sites in the same files: 19 before, 19 after.
- 7 fallbacks removed: UpdateDiscussionTopic publish change and
  announcement lock rules; moderated anonymized assessor and
  moderated `get_rubric`; non-active rubric association; peer review
  submission media or attachments; the `notifyUsers` and publish
  reasons in UpdateDiscussionTopic's state check.
- 4 narrower ones added, each reached before any write:
  - `UpdateDiscussionTopic publish broadcast`: publishing a graded,
    group, attachment, locked or overridden topic in an available
    course. Rust plans the New Discussion Topic broadcast only for a
    plain topic.
  - `UpdateDiscussionTopic topic state: context`: a group topic Rust
    doesn't serve (announcement, graded, group category, publishing,
    or a group outside a course). This one replaces the old
    "any group topic" reason, so it is narrower.
  - `peer review submission missing attachment`: an id in
    `attachment_ids` whose row is gone (`destroy_permanently_plus`).
  - `peer review submission without anonymous id`: an anonymous
    peer review of a legacy submission with no `anonymous_id`.
- Proxied in the check suite: 0 before (cp24) and 0 after. Gate 2
  in Rust mode served all 2,314 requests in Rust.

## Commits

- c31111a0f47 graphql: serve moderated rubric assessors in Rust
- bacf87cf31b graphql: serve more UpdateDiscussionTopic in Rust
- 7c88a79079d graphql: serve peer review files and media in Rust

## Changed

### UpdateDiscussionTopic (bacf87cf31b)

- `publish!`: the first save, the stream item (attribute order of the
  first save), and the New Discussion Topic broadcast for a plain
  topic.
- `unpublish!`: the `can_unpublish?` refusal (422, plus "message
  can't be blank" for an announcement). For a group topic it uses
  `Group#all_real_student_enrollments`.
- `notifyUsers` only matters to the Announcement broadcast policy, so
  a plain topic ignores it.
- Course group topics (ungraded): the group's context, stream
  recipients and short name.
- `respect_context_lock_rules` locks an announcement in a course that
  locks announcements.
- The announcement stream item's attribute order
  (`announcement_stream_attributes`).
- `notify_store` (shared): the DeliverWorker job now carries
  `shard_id`, as Rails stamps the current shard. This was a diff on
  every immediate notification.

### Moderated grading (c31111a0f47, then 7c88a79079d)

- `provisional_grader_names_hidden?` follows
  `grader_names_visible_to_final_grader`. A hidden assessor returns
  Rails' "Cannot return null for non-nullable field User._id" error.
  An assessor who has no slot gets Rails' NoMethodError 500.
- Once grades are published, only the selected grading assessment is
  shown.
- `visible_rubric_assessments_for`: no assessments unless
  `assignment.rubric_association` is active, and then only its
  assessments. `assignment.rubric_association` is the oldest grading
  association, in any state. `find_active_rubric_for_assignment` now
  picks that association (before, it took any active association by
  id).

### Peer review files and media (7c88a79079d)

- GetPeerReviewAssignment's `submission.attachments`:
  - `url` uses the reviewer download routes (anonymous or by user).
  - `submissionPreviewUrl` is the canvadoc session URL, when
    Canvadocs is enabled and the file is canvadocable.
  - `thumbnailUrl` reuses the module `FileType` builder: Kaltura
    thumbnails, and Rails' NoMethodError when Kaltura isn't
    configured.
  - `peer_reviewer_locked_file_access` lifts the lock on `url` and
    `submissionPreviewUrl`, but not on `thumbnailUrl`.
- GetPeerReviewAssignment's `submission.mediaObject`.
- `ops_modules::file_content` takes a `lock_exempt` flag.
  `canvadoc_links::canvadocable` and `uri_escape` are now
  `pub(crate)`.

## Gates

- Gate 1:
  - `w25/udt.py`: 36/36 identical.
  - `w25/moderated.py`: 90/96, `w25/peer_files.py`: 56/60. In both,
    every diff left is a matching 500 (same class and message) whose
    `error_reports` backtrace and host differ.
  - Regressions: `w22/cases.py` 15/15, `w23/dates.py` 28/28,
    `w24/rubric_versions.py` 89/89.
  - `w23/checkpoints.py` is 33/35. `update-no-set` is the 500 case
    above. `update-duplicate`'s score diff (8.75 vs 9.33) comes only
    with the moderated assignment from `seed_mod.rb` in the course:
    deleting that assignment makes the case identical. So it is a
    grade calculator gap (unpublished moderated grades), outside this
    change.
- Gate 2 (10 spec files, 211 examples, covering discussions edit,
  announcements, moderated grading, SpeedGrader rubrics and peer
  reviews): 211/211 in external mode and 211/211 in Rust mode, twice.
- Gate 4:
  - The first mutant (announcement order, inverted `can_unpublish`)
    failed 10 udt cases.
  - The second (no association filter, a wrong reviewer route)
    failed 24 moderated and 16 peer file cases.
- `write-safety/check.py` flags nothing in the files changed here.

## Left, and why

- Kaltura `mediaSources` (5 sites: `ops_w12_inbox`, `ops_inbox_outcomes`,
  `ops_grading` x2, `ops_wave6`) and the module InstFS thumbnail
  (`ops_modules`): these need the Kaltura and InstFS clients. The
  wave 25 files worker is writing them (`routes/files/kaltura.rs`,
  not landed yet).
- Outcomes service alignments (2, `ops_reads`): a port of
  `OutcomesServiceAlignmentsHelper`. That means a JWT-signed,
  paginated HTTP client with a 60-second cache, plus a fake service
  on the slot network. Not started.
- Grade export (`CreateDiscussionEntry module tag`): with the
  `grade_export` plugin on, completing a module runs
  `publish_final_grades`. Outside production, `delay_if_production`
  then runs `send_final_grades_to_endpoint` inline, an HTTP post to
  the plugin's endpoint. Not started.
- UpdateDiscussionTopic: 12 sites in `ops_wave10.rs`
  (deleting checkpoints together with a list, announcement sections,
  announcement/child/section-specific/deleted topic states, topic
  links, announcement visibility, the a11y scan, overrides, the
  publish broadcast above) and 13 in `ops_w12_writes.rs`
  (assignment type and state edges, remove-assignment cascades,
  versions, ungraded overrides).
- `UpdateDiscussionTopic course`: a course topic whose course row is
  gone. Courses are only soft-deleted, so this is a guard.
- Dispatcher sites in `graphql.rs` (unported operation, document
  outside the ported fields, projection miss, uncoercible variables,
  token scope, login redirect): these route unported documents
  through on purpose.
- CreateDiscussionTopic broadcasts and LTI asset processor or
  plagiarism sites belong to the notifications and lti workers.
