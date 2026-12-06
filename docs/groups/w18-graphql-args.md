# w18 graphql-args

Family: GraphQL argument handling, 173 triage sites (slot 4).

## What changed

- 08d90290977 `graphql: coerce variables the way graphql-ruby does`.
  `variables::coerce` checks every variable of a document Rust
  serves against the introspection schema at the boundary
  (`execute_action`, `run_projection`), and Rust answers
  graphql-ruby's errors byte for byte. That covers scalars, enums,
  lists, input objects, Canvas `DateTime` and `ISO8601DateTime`,
  and Ruby-escaped values. What Rust can't tell falls back. It also
  falls back on variables Rails answers some other way: a JSON-string
  `variables`, CreateSubmission and CreateDiscussionEntry (the
  controller finds a row first), and a graphql_tuning override.
  The id helpers in `helpers.rs` mirror `relay_or_legacy_id_prepare_func`:
  `Prepared`, `prepared_find_id`, `path_invalid_input`,
  `prepared_list_error` (the `each` 500) and `ruby_zero_division`.
  Gate 1 harness: `rust/scripts/graphql/w18-args`.
- e9554ed6da6 `graphql: wire variable and relay id sites`.
  Handlers trust their variable types now, so the type-mismatch
  fallbacks are gone. Relay and legacy ids follow each Rails resolver.
  Zero and negative page sizes match graphql-ruby: it clamps a
  negative `first` to 0, `rootEntryPageNumber` floors the division,
  and a page size of 0 raises ZeroDivisionError.
  Fixes, each checked against Rails:
  - UpdateSubmissionScore wrote a grade for a relay id that Rails
    answers with a 404.
  - GetPeerReviewAssignment's `userId` filter has no prepare.
  - UpdateDiscussionReadState(read: false) leaves the unread count
    at 0, because Rails passes the Symbol `:unread`.
  - SetAssignmentPostPolicy no longer bumps `updated_at` on an
    unchanged policy.
  - The rubric not-found message, an empty-string custom status id,
    and instructor course ids, which Rails compares as strings.

`Fallback(` sites: 906 -> 787 in the 21 touched files; 954 -> 835
across routes/graphql.

## Gates

- Gate 1 (`w18-args/gate1.sh`, both servers): for each of the 824
  served document variants, it sends a bad type, a null for a
  non-null, a wrong enum, and for each ID a legacy, a zero-padded, a
  relay, a wrong-type and a non-base64 id. ID cases run as teacher,
  student, outsider and logged out; the rest as teacher and logged
  out. Result: 12957/13340 identical, 10979 served by Rust. None of
  the 383 diffs is in this work:
  - 59 are mutations sent to Rails, then Rust, on one DB: new ids and
    timestamps (CreateDiscussionEntry, CreateCommentBankItem,
    PostAssignmentGrades).
  - 324 are Rails 500s in handlers this work didn't touch:
    `legacyNode(_id:)` given a relay or non-numeric id
    (GetDiscussionTopicEntryCount, GetPreferredLanguage,
    GetStudentEntriesDiscussionQuery, GetModuleItemTitlesQuery), and
    GetStudentSubmissionComments, whose `submissionId` only accepts
    relay ids.
  DB rows, per touched mutation with each server alone: the same rows
  after the two fixes above. The pg_stat counters lag, so I recounted
  error_reports by rows: 16 = 16.
- Gate 2: 10 check-suite files that hit /api/graphql (the 9 from
  w16-graphql-exec plus discussions_edit_page): 326/326 with Rails
  alone and 326/326 with Rust. Rust served 1984 of the 1985
  /api/graphql requests.
- Gate 4: changing the error message drops the
  GetCourseInstructorsPaginated cases to 326/332, against 332/332 on
  the real binary.
- Write safety: `check.py` finds 0 fallbacks after a write. Unit tests
  (`routes::graphql`): 31/31.

## Left, and why

About 70 sites:
- Relay ids where two fields read one variable in different ways:
  GradebookStudentQuery `userId` and GetGradeSummary `studentId`.
- Relay ids with a controller pre-find, or deep in a larger flow:
  CreateDiscussionEntry, wave10 groupCategoryId/fileId.
- Relay ids not yet probed against Rails: ops_reads, ops_batch3,
  ops_inbox_outcomes, ops_w12_*. The gate harness lacks some of their
  documents, which come from UI files.
- Other args the coercion doesn't reach: outcome mutation ids,
  ImportOutcomes context, role ids, ViewableSubmissions filter and
  sort, and the zero perPage in GetDiscussionQuery (FloatDomainError
  in entriesTotalPages, depending on the document).
- The 9 i18n execution-error sites in ops_w12_outcomes.
- The legacyNode 500s and GetStudentSubmissionComments above are
  outside this family; logged for whoever takes legacyNode loading.
