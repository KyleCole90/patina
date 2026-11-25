# w6 discussions-pages (slot 10)

Gemini ran this slot ~3.5h and hit a quota error with nothing committed past
666314264b1. Opus (low effort) took over at 08:56 UTC, recovered the
uncommitted tree (copy in /scratch/wave6-cancelled/discussions-pages/), and
finished at 13:10 UTC. Porting stopped at 10:57; the rest was gates and
waiting on the shared index lock.

## Security finding (pages/extras.rs verifier IDOR)
Rails `UserContent::FilesHandler` finds the file inside the URL's context
(`file_context.attachments.find_by(id:)`); Rust loaded it by id alone, so a
`/courses/A/files/X` link to course B's file would get B's uuid as `verifier`.
- extras.rs and the rest of Gemini's pages leftovers (linked assignment_json,
  blueprint data, sanitizer) were not verifiable in the box: discarded, saved
  as extras.rs + pages-discarded.patch. Pages keep their Rails fallbacks.
- The same pattern was in the uncommitted discussion serializer. Fixed: the
  file's context must equal the URL's context; replaced files and files on
  another root account fall back. New parity requests (teacher, student):
  own-course file (Rust, identical), another course's file via course A's URL
  and via course B's URL (both fall back, identical).

## Commits
- b70b58dbbd5 discussions: index search_term, blueprint restriction data,
  module-lock filtering, create/update sections/anonymity validation, show
  module locks for non-students. Narrowed back to Rails: show section/override
  visibility (`visible_for?` limits section-limited instructors) and show for
  students with a module tag (`ContextModule#update_for` writes progressions).
- 443ad2b7678 pages: drop RCS test host fallback (d906aaa095e). The progression-lock
  fallback (9c2e8804190) was already dropped in 666314264b1.
- No shared-code commits.

## Gates (final build: HEAD d501f280319 + both commits)
1. Parity: 216/216 identical (rust/scripts/discussions/http_diff.sh).
2. Both modes, same failures in each: discussion_topics_api 248 (1 fail
   :4148, fails Rails-only too), topic_users 4/4, topic_show 41 (same 4 fail
   both), edit_page 70/70, new_page 59/59, permission 64/64, index_teacher_v2
   29/29, duplications 5/5, rce_next 78 (37 fail Rails-only too; swapped
   :847/:855 pass in both modes on rerun, flaky).
3. Served by Rust, discussions routes (api + show + index_teacher_v2):
   before 294/459 (64.1%), after 324/459 (70.6%). Top fallbacks now: update
   complex params 38, api_user_content 15, add_entry/add_reply side effects 19,
   student module progression 8, file link 7.
4. Negative control: search_term pattern broken -> 2 parity diffs and
   discussion_topics_api_spec.rb:833 fails; reverted.

## Remaining fallbacks
update complex params (assignment/attachment/group_category), entry writes
(broadcasts/streams), section visibility on show, student progressions,
api_user_content html rewrite, duplicate, wiki_page assignment_json, page
api_user_content (all need Rails side effects or HTML rewriting not modeled).

Blockers: /scratch hit 100% (cleared my own incremental cache); the shared tree
didn't build from other workers' files, so all builds used a private worktree;
the pages commit waited >1h for the index lock.
