# Wave 23 finisher: GraphQL (slot 5)

## Landed

- c8e2a675cd9 lands all of `/scratch/wave23/graphql/unfinished.patch`
  (58 files). It covers topic create, convert, dates, overrides and
  checkpoints, module visibility, grades and comments, inbox paging,
  rubrics, asset reports, dashboard and variable handling. It also
  has the assignment API changes that the resolvers need, merged
  with 7f3e2c7945a and 8dd0b153569.
- One fix: a nested assignment validation error with a saved
  parent left the topic `unpublished`. The topic state now follows
  the saved assignment, as `save_submittable` does.
- The `ops_wave7` stream item YAML conflict with 7f3e2c7945a is
  resolved. Its `StreamTimes::Assignment` order is now a list of
  leading keys.

`Fallback(` under `routes/graphql*`: 203 to 60 (`fb(` 69 to 20).
Proxied GraphQL: 0 in the cp22 runs before, 0 of 3625 requests
in this gate 2.

## Gates

- Gate 1: 647 probes in 18 sets, all served by Rust, 561 identical.
  These differences are allowed:
  - 78 differ only in error_reports rows: Ruby backtrace,
    hostname, request hash and inst.team.
  - 4 have a Rails PG message with a `LINE n:` caret. Rust runs
    different SQL, so it has none.
  - 3 differ only in enrollment order. Rails'
    UserCourseEnrollmentLoader has no ORDER BY. Sorted, they match.
  On the merged tree, assignment, edits, dates, checkpoints, the w22
  cases, discussions and modules were rerun with the same result.
- Gate 2: 41 check-suite files, 836 examples. These are a greedy
  set that hits all 141 GraphQL operations in cp22 traffic, plus
  the discussion new and edit page specs. Rails mode: 0 failures.
  Rust mode: 0 failures, except 5 gradebook_grade_detail examples
  that failed to find a grid cell under load and passed 5/5 on
  rerun. The merged tree reran discussions_new_page,
  discussions_edit_page and announcements_teacher in Rust mode:
  140/140.
- Gate 4: the topic dates, student modules and grade deduction
  mutants were all caught.
- Write safety: only the 3 existing bookmarks.rs warnings.
- Unit tests: 35 passed, 1 ignored.

## Left

No leftover patch. The 60 remaining sites need owners outside
GraphQL: topic broadcast notifications, submit_homework and
plagiarism on graded entries, Kaltura and locked comment media,
LTI asset processors, the outcomes service, rubric assessment
version and YAML decoding, and unsupported contexts.

`git checkout -m` made an autostash entry,
"autostash while switching to 'rust-port'", in the shared
refs/stash. I left it there rather than drop anything.
