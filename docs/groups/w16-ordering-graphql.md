# Wave 16: ordering-graphql (slot 1)

Area: `routes/graphql/*`. Parity scripts are in `rust/scripts/graphql/w16/`.

## Commits (cp15 requests moved: 33 of 35)
- `be5651f7653` Get/UpdateAccountNotificationPreferences (13). `find_all_for` reads policies and `Notification.all_cached` with no ORDER BY and inserts missing default policies. Rust issues the same reads and inserts in the same order. Category text comes from Rails (English, `notif_categories.rb`). Another user, a policy for a deleted notification (Rails 404s), and partial or unknown input go to Rails before any write.
- `75c8912b34c` getCoursePeopleQuery asc ties (4). For ascending `section_name`/`role` with full visibility, no search and no role filter, the page is read with `UserSearch.order_scope`'s own SQL, with the course id inlined.
- `fdb4b85e7e1` GetProgressOverview several ids (7). Courses sort by ICU key of the nickname (`und-u-kn-true` in Postgres). With distinct names the unordered `Course.where(id:)` doesn't matter. Equal names and an `alt_name` setting go to Rails.
- `640178e5619` GetStudentAssignment peer reviews (4). Assigned assessments follow the preload SQL's order. Anonymous peer reviews show `anonymousId`. A submission the reviewer can't read yet is `null`, as in Rails.
- `5ab70be7ef5` gradebook moderated (2). On an unpublished moderated assignment, the first page uses the submissions SQL Rails issues, with ids inlined. Heap order differed from id order in the fixture.
- `ddd102c1260` commentBankItemsCount other user (1). A missing user gives a null node. A user readable by policy gives a node with a null connection. The cached shared-course branch still goes to Rails.
- `ab51bf4cb69` GetMentionableUsers (1). The page is read with `MessageableUser.where(id:) LIMIT 20` SQL over the visible ids from the REST port. A search term, `after`, or a topic that isn't open to the whole course goes to Rails.

## Gates (each on a build rebased onto HEAD)
- Gate 1: `notif.sh` 13/13 with DB rows equal; `people.sh` 11/11; `progress.sh` 9/9; `reviewer.sh` 14/14; `gbmod.sh` 8/8; `misc.sh` 13/13. Order-sensitive cases ran 3 times per side.
- Gate 2 (check-suite ids, 0 failures in both modes): profile_communications 8, people 75, dashboard_progress 6, dashboard_enrollment_state 12, assignments_index_peer_review 9, peer_review_rubrics 11, srgb_anonymous_moderated 5, discussions_reply_attachment 9, speedgrader_comment_library 4. Comment library failed twice in rust mode (Selenium stale-element recovery error, `bad URI`). It then passed 3 times, including with the failing seed, and alone.
- Gate 3: in the gate 2 runs, every target operation was served by Rust: notification prefs 10/10, people 29, progress 7, student assignment 15, gradebook submissions/student 8, comment bank count 20, mentionable 1.
- Gate 4: a build that skips the `send_scores_in_emails` write failed `profile_communications_spec.rb:93` (1 of 8). The committed build passes it.

## Left
- UpdateDiscussionTopic `overrides` (1, edit_page 1:1:1:9:9): graded to ungraded with `assignmentOverrides`. Rails destroys the assignment, then UpdateAssignment runs the override batch on the deleted row. Porting this needs that batch in `routes/assignments` to run on a deleted assignment, with matching override rows and versions. It is portable but not done, and needs the assignments owner.
- UpdateDiscussionTopic `topic state: unpublished` (1): an unpublished checkpointed topic with section dates (see w15). Portable, not done.
- Found: a Rails test server that had been up through earlier specs held a deleted notification in memory and wrote a policy for it. Restarting slot 1's Rails server cleared it.

| Cost | |
|---|---|
| Wall time | 2026-12-01 ~04:55 to ~10:40 UTC |
| Ruby lines covered | graphql 30,855 (route-groups.md) |
| Rust lines (crates) | about +1,160 / -64 over the 7 commits |
| Shared-layer changes | none (graphql files only; `db/src/lib.rs` mod line) |
| Slowed by | 15 to 20 min release builds. Twice a worktree checkout was refused by committed script copies. A stopped task left a cargo process holding the build lock. The commit queue backlog outlasted the 30 min task limit. |
