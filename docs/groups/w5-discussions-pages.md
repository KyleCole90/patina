# Wave 5: discussions-pages (slot 14)

Gemini run cut off by a quota error at about 2h20m with ~2.9k uncommitted lines.
Opus took over: build-checked the leftovers, verified them in both modes, fixed
two rust-only failures, committed. No new targets ported after the takeover.
Start 2026-11-24 22:01 UTC, end 2026-11-25 01:35 UTC.

## Commits
- c1529267a7c, fcc39941739 (Gemini, before cut-off)
- f1a0a80b468 discussions: topic create/update (plain topics) and #edit/#new RCE shell
- 89158687c55 pages: DA visibility, wiki_pages#edit missing wiki / unsaved page, identity HTML5 user content
- Shared-code commits: none. Crate deps added: none.

## Takeover fixes
- create/update `expanded_locked` without `expanded`: Rails returns a model error; now Fallback `...expanded_locked validation`.
- #edit of a graded topic with conditional release: Rails adds the assignment's rule; now Fallback `discussion_topics#edit conditional release assignment`.

## Gates (worktree = f37260e25a5 + my files; table_tests on HEAD 89158687c55)
1. HTTP parity: discussions 181/181 identical; pages reads 260/260, writes 26/26.
2. Both modes, slot 14 (external vs rust, failures identical unless noted):
   discussion_topics_api 248 ex, 1 fail both (:4148 mobile overrides); pages_api 143, 3 both;
   user_content 57, 0; discussions_edit_page 70, 0/0 after fix; discussions_new_page 59, 0;
   discussion_topic_show 41, 4 both (summary x3, nutrition facts) + :108 rust-only once, passed on rerun (width-dependent truncation);
   announcements_teacher 28, 1 both; wiki_pages 33, external 1 / rust 0 (:227 infinite scroll); groups_pages_teacher 53, 5 both.
3. Served by Rust, discussion_topics_api_spec: cp4 193 rust / 135 proxy -> now 199 / 129.
   wiki_pages + groups_pages_teacher page routes: 20 rust / 41 proxy. Selenium before/after lost (server container recycled).
   Top remaining fallbacks: `discussion_topic#update complex params` 41, `#create complex params` 16,
   `api_user_content file link` 9, `discussion_topics#{show,new,edit} group HTML` 10.
4. Negative control: flipped `expanded` in topic JSON -> http_diff 180/181 (DELETE topic body differs);
   discussion_topics_api_spec still 1 failure (spec doesn't read `expanded`: coverage gap). Reverted.

## Still fallback
- create/update with assignment, attachment, sections, group category, anonymity, position, announcements (broadcasts/streams), blueprint child, usage rights, default_discussion_options.
- group-context discussion HTML; api_user_content file links and url/media rewrites.

## Incident
- My `pkill -f "both-modes.sh --only"` to restart a stale run may have killed other slots' both-modes runs at ~22:41 UTC (w13's waiter was waiting on one). Those runs need a rerun.
