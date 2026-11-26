# Wave 8 worker: graphql (slot 4)

Wall clock ~10:30–13:40 UTC 2026-11-26 (2h of work, then ~1h waiting on the shared commit guard). Opus.

## Targets done
| Op | cp7 proxied | Served now (gate 3) | Commit |
|---|---:|---|---|
| `UpdateDiscussionEntriesReadState` | 8 | one-id requests | a714f9d605e |
| `UpdateDiscussionEntryParticipant` | 4 | read, forcedReadState, rating | a714f9d605e |

Shared change, own commit: `routes/discussions.rs` `mod entries` ->
`pub(crate) mod entries` (b70ead20322, visibility only) so GraphQL rating can
call `enqueue_materialized_view_update`. New `view_entries` helper in
`ops_discussions.rs` (mine) serializes entries with the DiscussionEntry
fragment, reusing the subentries code. db writes in `graphql_wave7.rs`
follow Rails' raw upserts exactly (no timestamps on update, same
IS DISTINCT FROM columns). No new dependencies.

## Gates
1. `SLOT=4 rust/scripts/graphql/w8_entry_state.sh`: 24/24 identical on twin
   fixtures (read, unread, repeat, int id, author, new topic participant,
   like, like again, unlike, read+like, outsider refused, report,
   two ids, deleted entry), then equal rows: entry participants, topic
   participants, rating_count/sum, materialized-view delayed jobs.
2. both-modes external vs rust, every check-suite example that sent these
   ops in cp7: graded_discussion_nav_buttons 3/3, split_screen 2/2,
   threaded 2/2, topic_search 1/1, speedgrader_discussion_submissions 1/1,
   all pass in both modes. (announcements_student[1:1:7] is not in the
   check suite.) Built from 23510ea plus my files; rating rerun on a
   build rebased to 41f72a6.
3. served="rust" during gate 2: read-state 2/4 (2 multi-id), entry
   participant 2/3 after rating (1 report). Before: 0.
4. Negative control: not run (timebox).

## Still a fallback (named)
- Read state with several ids: Rails returns `DiscussionEntry.active.where(id:)`
  with no ORDER BY and offsets from `entries.first` of that load. Not
  deterministic, so kept on Rails.
- `reportType` (enqueues a report notification), rating with no
  materialized view row (Rails creates it), refusals (error locations),
  author with no topic participant (`subscription_hold`).

## What's left
CreateDiscussionTopic 56, CreateDiscussionEntry 48, UpdateDiscussionTopic 41,
GetAssignments 32, getCoursePeopleQuery 29, GetDiscussionQuery 19,
GetStudentAssignment 18, ... (`cp7-ids/graphql-proxied.txt`); named
fallback "discussion locked attachment" 13 (user-context files of other
users). Mutation docs for the discussion ops are in
`rust/scripts/graphql-discussions/docs_mutations.json`.

## Security
Every write happens after the same `:read` policy check the reads use;
rating also needs `:rate`, checked before any write (Rails writes the read
state and then raises, so refusals go to Rails, which does both).
