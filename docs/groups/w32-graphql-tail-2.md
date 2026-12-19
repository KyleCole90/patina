# w32 graphql-tail-2

Goal: the leftovers of w32 graphql-tail. That means anonymous access at
each GraphQL root, the four other ad hoc diffs, b_meta
`complexity-big-first` (`User.enrollments` without `courseId`), and the
`:apollo` forms of `GetModuleItemsQuery` and `GetModuleItemsStudentQuery`.

## What changed (16d742c2678)

- **Anonymous roots.** An anonymous ad hoc query (persisted-query flag on,
  outside the app, so Rails runs the request's own text with no user)
  used to reach only the projector over the one persisted document it
  named. Now:
  - it projects onto any of the six persisted documents. Their resolvers
    are the ones Rails serves anonymously.
  - it reaches the root executor (`exec/roots.rs`). For an anonymous viewer
    a root is planned whatever it selects. The loader's read check runs
    with no user, and an object the viewer can't read answers `null`
    without reading any field. The audited loaders are Course(BySis),
    Account(BySis), User, Assignment, AssignmentGroup(BySis), Term(BySis),
    Section, Group and InternalSetting(ByName). A readable object answers
    only the scalars that never read the viewer (`anonymous_supported`).
    Any other field still gets the 500 for unported fields. Other loaders,
    `auditLogs` and mutations keep that 500.
  - Some roots return before reading anything when there is no
    `current_user`. `allCourses` is `null`. `accountNotifications` and
    `enrollmentInvitations` are `[]`. `internalSettings` is `[]` and
    `myInboxSettings` is `null`, so no default inbox row is written for
    user 0.
- **No user means no user.** `course_rights_pair`, `assignment_can_read`,
  `membership_visible`, `node_context::visible` and `setting_access`
  passed `Some(UserId(0))` to the policy for an anonymous viewer, and
  `legacy_user_visible` checked user 0. Policy rules such as
  `unenrolled_user_can_read?`'s `institution` branch then treated the
  viewer as signed in. They now pass `None`, and `user` is `null` with no
  user, as `GraphQLNodeLoader` does. This applies to the persisted
  documents' anonymous resolvers too.
- **Ad hoc paging** (`exec.rs`):
  - `first: $n` is kept when `bind_root` renames the root variables
    (`$id` to `$courseId`). The page variable stays declared and
    `compile` cuts to it.
  - `edges { node { ... } }` is read from the known document's `nodes`
    list (`edges_from_nodes`, `Src::Whole`). Error paths skip the
    `node` key that the known answer doesn't have.
- **Fragments on different object types.** A response key may now select
  different fields in fragments on different object types (`title` and
  `title: displayName`). A field with a selection set may sit in several
  fragments when each selects the same fields. An aliased `__typename`
  that only object-type fragments select (`type: __typename`) tells those
  fragments apart (`Test::Is`). Keys follow graphql-ruby's order: the
  fields that apply to the object, in document order. Together these make
  the `:apollo` module item documents project onto the plain ones.
- **`CourseUsersEnrollmentsQuery`** (`ops_batch2.rs`) is a registered
  document, not a UI one:
  `course(id:) { usersConnection { nodes { _id id name enrollments { _id } } } }`.
  It shares the `GetCourseUserQuery` resolver (`course_users`, with a
  `CourseRoot`) and reads each user's enrollments through
  `UserCourseEnrollmentLoader` with no course ids
  (`graphql_people::user_enrollments_any_course`). It keeps the
  enrollments that are the viewer's own or that the viewer can read
  (`Enrollment` `read` policy). It skips that query when the projected
  document doesn't select `enrollments`.

## Gates

Every replay runs `w30/probe.py` on slot 6: Rails vs Rust from one
restored snapshot, comparing status, body and DB rows. The before column
is w32 graphql-tail's final result. After is v3, this commit.

| Case file | before | after |
|---|---|---|
| w30 replay (6 files) | 335/335 | 335/335 |
| w30/teacher | 127/127 | 127/127 |
| w31/gradebook | 82/82 | 82/82 |
| w31/dashboard | 72/72 | 72/72 |
| w31/b_meta | 61/62 | 62/62 |
| w31/b_rubrics, b_outcomes, b_admin, b_peer, b_student, b_widget | 821/821 | 821/821 |
| w31/b_grading | 354/357 | 357/357 |
| w31a/disc_reads, modules, notif | 762/762 | 762/762 |
| w31a/disc_writes | 153/156 | 152/156 |
| w31a/inbox | 260/270 | 260/270 |
| w32/sweep | 55/59 | 59/59 |
| w32/adhoc | 42/47 | 47/47 |
| w32/avatars_b | 5/5 | 5/5 |
| w32/avatars_d | 2/4 | 2/4 |
| w32/anon (new) | — | 77/78 |
| w32/adhoc2 (new) | — | 17/17 |

`cargo test -p canvas-web-graphql --lib` passes (54, with `GQL_DOCS`).
`rust/scripts/write-safety/check.py` reports 0 fallbacks after a write.

- disc_writes, inbox and avatars_d: every remaining diff is a
  `notification_policies` row (the notifications area's), the
  `createConversation` participant order cases w32 graphql-tail listed,
  and `ude-deleted`'s stream item, which was also there before. disc_writes
  moved 153 to 152 only in which `notification_policies` ids two of the
  three topic creations get. No body differs.
- b_grading reached 357/357 in this run. Its post-grades row order comes
  from the Postgres plan and varies between runs.
- anon `anon-public-course-deep`: both servers answer 500. Rails raises
  `NoMethodError` (`current_user.id` in
  `AssignmentsConnectionInterface#can_current_user_read_given_user_submissions`).
  Rust raises its unported-field error, so the `error_reports` rows differ
  in class and message.

G4: I rebuilt with `course_rights_pair` passing `Some(UserId(user_id))`
again. anon went from 77/78 to 71/78. Six `anon-auth-*` cases showed a
course public to signed-in users to an anonymous viewer, and
`anon-auth-course-deep` became a 500. The clean binary gives 77/78.

## Left

- Anonymous access covers the audited loaders and the scalar fields
  above. Anything else a public course exposes anonymously (connections,
  modules, pages) answers through a persisted document's projection or
  gets the unported 500. Each further field needs its own nil-user audit.
  Rails itself 500s on some of them, such as `assignmentsConnection`.
- b_grading row order and the `notification_policies` rows, as briefed.

## Scripts

`rust/scripts/graphql/w32/anon.py` has 78 cases. They cover every root
above for an anonymous viewer against a private course, a public course
and a course public to signed-in users, plus outsider and student
controls. `w32/adhoc2.py` has edges forms, `first: $n` variants, and
`usersConnection` with `enrollments` for every role.
