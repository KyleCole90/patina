# w6 graphql-discussions (slot 3)
Gemini run cut off by an auth error ~3.5h in; Opus took over
from the uncommitted leftovers. Start 08:45 UTC, end ~11:05 UTC.
## Targets (cp5 proxied before -> gate 1 after)
- GetStudentEntriesDiscussionQuery: gated/locked (43), non-course
  or deleted (23): now served for initial-post, lock dates,
  section, group, deleted, refused users. 11/11 cases in Rust.
- GetPreferredLanguage (22 proxied): group topics and participant
  auto-create served. 5/5 in Rust.
- GetDiscussionQuery locked topic (20), locked attachment (10),
  checkpoint overrides (8); ForEdit module overrides (7): served
  via lock_info / module overrides. Narrower fallbacks remain:
  student unlock override, module-locked topic/attachment.
- Leftover bug fixed: Noop (mastery path) overrides were gated on
  an account feature flag; Rails reads the course setting
  `conditional_release`. Account-level values fall back.
## Gates (private worktree, HEAD a5532ea437a + my files)
1. http_diff.sh SLOT=3: 92/92 identical; 0 fallbacks except
   4 unknown-id cases (not found).
2. Rust mode, check-suite ids: threaded 50/50, new_page 59/59,
   topic_show 35/35, permission 64/64, speedgrader discussion
   37/37, edit_page 70/70. edit_page:1816 failed before the Noop
   fix (external passed), passes after.
3. Parity run: all GetStudentEntries/GetPreferredLanguage served
   by Rust (was 3/11 and 4/5 before the dispatch reorder). Spec-
   run log counts lost when the slot container was recycled.
4. Negative control: empty entry list -> speedgrader discussion
   14/37 fail; reverted.
## Not done
- Mutations (CreateDiscussionTopic 56, CreateDiscussionEntry 48,
  UpdateDiscussionTopic 41, UpdateDiscussionEntry 9, read-state):
  still proxied. Scaffolding in rust/scripts/graphql-discussions/
  (setup_mut.rb, http_diff_mut.*) has no handlers behind it.
- Only 6 of ~40 spec files hitting these ops were run.
- GetPreferredLanguage participant create skips Rails'
  PlannerHelper.clear_planner_cache (same as GetDiscussionQuery).
## Shared code
- graphql.rs: ops_discussions dispatches before ops_extra/
  ops_batch2; their copies of both ops are now dead code.
