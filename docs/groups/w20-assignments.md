# w20 assignments

Worker assignments (slot 6). Area: `rust/crates/web/src/routes/assignments`
and `assignments.rs`. Base b6cc6d6f42a.

## Commits

By subject (they were queued together near the deadline):

- submissions: points resave suspends assignment hooks
- assignments_store: section visibility, term weights
- assignments: show, syllabus and edit served in Rust
- assignments: validation errors answered in Rust
- scripts: w20 assignments gate harness

## Counts

`Fallback(` sites in the area: 563 at the base, 539 now. Every proxied
reason cp19 hit in the area is ported: syllabus `public read_syllabus` and
`page without a login`, `assignments#show non-UTC user time zone`, and
`assignments#show limited section visibility`. The grading-period
fallbacks on show, edit/new and the syllabus (w19-helpers-b Left) are gone
too. No route in the area is unregistered.

## What changed

- assignments#show prints its dates in `Time.zone`, with
  `context_sensitive_datetime_title`'s course-time tooltip. A
  section-limited viewer is served, with the sidebar counts through
  enrollment visibility. `DatePresenter` words follow Rails, which compares
  a zoned midnight with a UTC Date: "Today" only lines up at offset 0.
- Syllabus: anonymous and public readers, and the "Grading Period
  Weights" table.
- Edit/new: `active_grading_periods`. Two pre-existing env differences
  fixed: `NEW_QUIZZES_BY_DEFAULT` comes from the view partial (after
  `assignment_attempts_enabled`), and override JSON keeps `api_json(only:)`
  order.
- API create/update: `ModelErrors` gives Rails' 400 for due date range,
  points (`to_i`, on change, gradeable only), title length and presence,
  allowed_attempts and hide_in_gradebook, in declaration order. Update
  adds `invalid_record`. Create answers before the default group write,
  since a failed Rails create writes nothing.
- Peer review update errors ("Peer Review: msg"), override title length,
  assignment group name length and drop rules, and LOD's
  `assignment_dates_valid?` answer 400.
- LOD assignment update: due date notifications and the due date smart
  alert, and its version puts `due_at` first when it was given.
- Override sync and LOD no longer check date order that Rails doesn't.
- Ungradeable submission types clear points, and a change to or from
  `not_graded` refreshes participation counts.
- Shared: `update_submissions` resaves suspend `update_assignment` and
  `touch_graders`, as in Rails.

## Gates

- Gate 1 (`rust/scripts/w20-assignments/run.sh SET`, slot 6): syllabus
  16/16, show 39/39, periods 39/39, edit 4/4 (Rails orders
  `AVAILABLE_MODERATORS` by an unordered `DISTINCT`, so it varies between
  seeds), valid 30/30, ovr 3/3, lod 38/39, peer 19/21, groups 9/11, lod
  with notifications 33/33. The misses predate this wave (see Left).
- Gate 2: 13 spec files in both modes, no regressions. Two examples flake
  (one passed on rerun, `assignment_edit_spec.rb:888` fails in both modes).
- Gate 4: dropping update's `invalid_record` turns 10 of 15 valid-update
  cases into diffs.

## Left, and why

All of these are in this area; the next owner of
`routes/assignments` takes them.

- LOD (`date_details.rs`) page, topic and quiz writes differ from Rails in
  rows that predate this wave. The page and quiz versions don't use Rails'
  attribute key order, a graded quiz misses the `due_date_reminder` row
  and queues a SubmissionLifecycleManager job Rails doesn't, and a topic
  misses `update_based_on_date`. I kept the out-of-order-date fallbacks
  on these paths so this wave doesn't widen that exposure; the in-order
  cases were already served by Rust at the base.
- Peer review sub-assignment creation: Rails creates its submissions
  inline, Rust queues the job (peer `pr ok` cases).
- Assignment group create: score row ids differ (Rails uses more of the
  sequence).
- About 540 remaining sites, mostly one-off: checkpoints (about 25),
  secure_params JWT, external tool tags, complex params, toggle_mute,
  locale rendering, destroy cascades, the web form create.
