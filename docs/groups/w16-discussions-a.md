# w16 discussions-a (slot 3)

2026-12-03 UTC. Log: /scratch/wave16-leftovers/discussions-a/LOG.md.

**Fallback( sites in routes/discussions (+ discussions.rs): 404 before (base c5f1a63fe3e), 393 after.**
19 sites are gone. 8 new guards fall back on narrow cases (a referer, session state, XHR or embed
format, a missing cookie key, a flash shape, a deleted topic on insights).

## What changed
- `8d35f630ba1` discussions:
  - API `Folio::InvalidPage` (page below 1, `abc`) is the API's 404 in topics index, entries,
    replies, entry_list, announcements and external_feeds (11 sites, the courses-a pattern).
  - `all_discussion_topics.find` RecordNotFound renders the 404 page in the course or group layout,
    with rce_js_env, clear_crumbs, and the student view button on show. This covers show, edit and
    insights (6 sites). New `topic_not_found`, `course_topic_not_found` and `group_topic_not_found`
    in discussions/pages.rs. They repeat the tail of quizzes' `quiz_not_found`; the two could merge
    into page/ later.
  - Show on a deleted topic: `flash[:notice]` and a redirect to the topics index, for course and group.
  - Insights used to look up only active topics. It now finds deleted ones, as Rails does, and those
    fall back.
- `d99a7049fcb` scripts: rust/scripts/discussions-a (run_gate.sh nf, gate2.sh).
- No shared-file changes and no new dependencies.

## Gates
- Gate 1 (nf, slot 3): 128/131 identical; DB rows identical. The 3 differences are deleted-topic
  edit pages that both servers send to Rails; they differ only in the random
  ASSIGNMENT_SECURE_PARAMS JWT. Every ported case was served by Rust.
- Gate 2, check-suite ids, external and rust, 0 failures each: discussion_topics_api 245,
  announcements_api 37, discussion_topic_show 35, discussions_edit_page 70, discussion_insight 6,
  discussions_index_page_teacher_v2 29, announcements_index_v2 20.
- Gate 4 (own target dir, 404 status dropped): 116/131, 12 Rust-served cases differ.
- write-safety check.py: 0.

## Left, and why
- 393 sites, almost all with a reason used only once: create/update complex params, graded and
  group topics, flag-target and course-row lookups that can't miss (the row was read just before),
  the w16_b2 web entry routes (JSON 404 for non-API formats is unprobed), LLM summary YAML and Redis.
  This run did not reach them.
- The check suite reaches none of these sites now (cp16 proxied tail has no discussions REST reason).
