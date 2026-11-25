# Wave 7 worker: graphql (slot 4)

Wall clock 20:29–23:35 UTC 2026-11-25. Most of the time went to the shared
commit queue: each guarded commit builds for ~10 min and lost the HEAD race to
other workers several times.

## Targets done
| Op | cp6 proxied | Commit |
|---|---:|---|
| `UpdateUserDiscussionsSplitscreenView` | 3 | not landed (see below) |
| `UpdateDiscussionTopicParticipant` | 6 | not landed (see below) |

**Both targets passed gates 1-3 but are NOT committed.** Every guarded commit
attempt (6+, private and real index) failed with `cannot lock ref 'HEAD'`:
the ~10 min commit-guard build always finished after another worker moved
HEAD. The gated code is in `/scratch/wave7-leftovers/graphql/`:
`ops_wave7.rs` (both ops), `ops_wave7.splitscreen-only.rs`, `graphql_wave7.rs`
(new db file), `ops_discussions.visibility.diff`, `scripts/` (gate 1),
commit messages `m1`, `m2a`, `m2b`, and `chain2.sh` (land order: db file,
register-line `pub mod graphql_wave7;`, then the web files). Land them when
the queue is quiet; the guard needs a window with no other commits.

New db file `crates/db/src/graphql_wave7.rs` (registered with register-line.sh).
Shared change: `ops_discussions.rs` makes `PREFERRED_LANGUAGES`,
`ResolvedContext` and `resolve_topic_context` `pub(super)` (visibility only).

Still falls back (named reasons): non-legacy topic id, deleted or missing
topic, missing participant (Rails creates one with unread counts and
subscription hold), `insufficient permission` / not found (graphql-ruby error
locations depend on the sent text), non-boolean variables, string-keyed pref.

## Gates
1. `SLOT=4 scripts/w7_http_diff.sh (leftovers; copy into rust/scripts/graphql/)`: 22/22 identical responses
   (twin users/topics; relay ids masked since twins differ) and 8/8 equal DB
   rows afterward (users.preferences YAML; participant columns). Includes an
   outsider refused and unauthenticated request.
2. both-modes external vs rust: `discussions_split_screen_spec.rb` 7/7 pass in
   both; `discussions_threaded_spec.rb[1:2:2:2]` pass in both;
   `discussion_topic_show_spec.rb[1:14,1:15]` 1/4 in both (same 3 summary
   service failures in external mode, not ours).
3. served="rust": Splitscreen 3/3, TopicParticipant 6/6 during gate 2.

## What's left (cp6 "graphql: unported operation", 432 total)
Largest: CreateDiscussionTopic 56, CreateDiscussionEntry 48,
UpdateDiscussionTopic 41, GetAssignments 32, getCoursePeopleQuery 29,
GetStudentAssignment 18, ...; plus 86 named fallbacks in existing ops.
Note: `cp6-ids/graphql-proxied.txt` is not the proxied list (rank-tail.rb's
gql counter is disabled); pair `graphql: unported operation` fallbacks with
the next proxied line's operationName instead.
GetAccountNotificationPreferences (10) needs Ruby i18n category text and
NotificationPolicy default-row writes; skipped as too large for the timebox.

## Security
Topic participant writes happen only after the same `:read` policy check
GetDiscussionQuery uses; refusals fall back to Rails.
