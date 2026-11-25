# Wave 5: graphql-discussions (slot 2)

The Gemini worker was cut off by a quota error about 2h20m into its box,
with nothing committed past the db module. Opus took over, recovered its
uncommitted `ops_discussions.rs` and `graphql_discussions.rs`, checked them
on a build of HEAD, verified them in both modes and committed them.
Start 2026-11-24 21:59 UTC, end 23:58 UTC (takeover only).

## Commits
- `f531eeeb5cf` graphql-discussions: port 4 discussion read ops (+4087/-12)
- No shared-code commits. No new crate dependencies.

## Requests moved (Gate 3, the 6 spec files below; before = cp4, after = HEAD build)
| Op | before rust/proxy | after rust/proxy |
|---|---|---|
| GetDiscussionQuery | 0/180 | 156/20 |
| GetDiscussionTopicForEdit | 0/104 | 91/13 |
| GetDiscussionSubentriesQuery | 0/27 | 27/0 |
| GetDiscussionEntryAllRootEntriesQuery | 0/18 | 18/0 |

Spec files: discussions_edit_page, discussions_threaded, discussion_topic_show,
discussion_permission, discussions_split_screen, discussion_entry_restore.

## Gates
1. HTTP parity (`rust/scripts/graphql-discussions/http_diff.sh`): 66/66 identical,
   including outsider, anonymous, unpublished and section-restricted refusals.
2. Check suite: 232/232 pass in external and in rust mode on the 6 files.
3. Above. Top remaining fallbacks: gated/locked discussion entries (22),
   GetDiscussionQuery locked topic (12, localized lock_explanation),
   discussion locked attachment (8), TopicForEdit module overrides (7),
   checkpoint overrides (6).
4. Negative control: inverting the topic `read` check failed 32/35
   discussion_topic_show examples; reverted (worktree only, never committed).
   `table_tests` passes.

## Still a fallback
- Not ported: GetStudentEntriesDiscussionQuery (served by another owner's
  module in these runs), CreateDiscussionTopic, CreateDiscussionEntry,
  UpdateDiscussionTopic and the smaller entry mutations. Gemini left
  untracked mutation parity scaffolding (`setup_mut.rb`, `http_diff_mut.*`)
  but no mutation code; there was no time left to port and verify them.
- Locked topics/entries/attachments, module and checkpoint overrides,
  non-UTC time zones, mentions and user_content messages: named fallbacks.
