# w6 discussions-pages (slot 10)

Gemini ran ~3.5h, hit a quota error, left everything uncommitted. Opus (low)
took over 08:56 UTC; porting stopped 10:57; report 13:10 UTC. Leftovers saved
in /scratch/wave6-cancelled/discussions-pages/.

## Security finding (verifier IDOR)
Rails `UserContent::FilesHandler` finds the file in the URL's context
(`file_context.attachments.find_by(id:)`); Gemini's code loaded it by id, so a
`/courses/A/files/X` link to course B's file got B's uuid as `verifier`.
- pages/extras.rs and the other pages leftovers (assignment_json, blueprint
  data, sanitizer) couldn't be verified in the box: discarded; pages keep
  their Rails fallbacks.
- Same pattern in the discussion serializer: fixed (file context must equal
  the URL context; replaced files or another root account fall back). Parity
  adds own-course file (Rust, identical) and another course's file via A's and
  B's URLs (fallback, identical), for teacher and student.

## Commits (no shared-code commits)
- b70b58dbbd5 discussions: index search_term, blueprint data, module-lock
  filtering, create/update section and anonymity validation, show module
  locks. Kept on Rails: show section/override visibility (`visible_for?`
  limits section-limited instructors) and show for students with a module
  tag (`ContextModule#update_for` writes progressions).
- 443ad2b7678 pages: drop RCS test host fallback (d906aaa095e). The
  progression-lock fallback (9c2e8804190) was already gone in 666314264b1.

## Gates (HEAD d501f280319 + both commits)
1. Parity 216/216 identical.
2. Both modes, same failures: topics_api 248 (:4148 fails Rails-only too),
   topic_users 4/4, topic_show 41 (same 4 fail both), edit_page 70/70,
   new_page 59/59, permission 64/64, index_teacher_v2 29/29, duplications
   5/5, rce_next 78 (37 fail Rails-only too; :847/:855 flaky, pass on rerun).
3. Discussions routes served by Rust (api, show, index specs): 294/459 before,
   324/459 after. Top left: update complex params 38, api_user_content 15,
   entry write side effects 19, student module progression 8, file link 7.
4. Broke search_term pattern: 2 parity diffs, topics_api :833 fails; reverted.

Remaining: entry writes, update complex params, section visibility, student
progressions, duplicate, page api_user_content/assignment_json (side effects
or HTML rewriting not modeled). Slowed by: /scratch full (cleared own
cache), shared tree not building (private worktree), >1h index-lock waits.
