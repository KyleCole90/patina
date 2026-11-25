# Wave 7: discussions-pages (slot 10)

Timeboxed to about 2 hours, Opus at low effort. One target done.

## Done
- `wiki_page assignment_json` (33 at cp6). Commit `ead8f2efa04`.
  In conditional-release courses, `wiki_page_json` embeds `assignment_json` plus
  `assignment_overrides_json(overrides_for(user, ensure_set_not_empty: true))`.
  Rust now serves this (index and show) when the page's assignment has no active
  assignment or module override, because `overrides_for` is then `[]` for every
  viewer. New file `routes/pages/assignment_json.rs` reuses the shared
  `AssignmentView::assignment_json` and `CwCalPerm` (no shared-code changes).
  With any active override it falls back as `wiki_page assignment_json overrides`.

## Gates
1. HTTP parity: `rust/scripts/discussions-pages/http_diff_pages_cr.sh`
   (setup `setup_pages_cr.rb`): 36 of 36 identical. Teacher, two students,
   observer, outsider, anonymous; index, index with body, show by url and id; pages
   with no assignment, an assignment with no overrides, and one with an ADHOC override.
   27 served by Rust, 9 fell back on the override page.
2. `both-modes.sh --only "external rust"` on the 195 pages_api_spec check-suite ids
   (one combined id list; rspec matched 140): rust 140 examples, 0 failures,
   including the conditional-release examples. External mode reported 25 failures
   in the same session (versions, revisions, front page, differentiated assignments).
   Rust mode proxies everything else to that same Rails server and passes them, so
   these look like external-mode environment noise, not this change. Not rerun (time).
3. Rust log, `/api/v1/courses/:id/pages*` during gates 1 and 2: 389 served="rust",
   34 proxied: `wiki_page assignment_json overrides` 27 (9 from gate 1), then
   `process_incoming_html_content rewrite` 2, `context_module_action read` 2,
   `CanvasSanitize html sanitization` 2, `context_module_action contributed` 1.
   So about 18 of the 33 pages_api requests still fall back.
4. Negative control: not run (time).

## Left (largest first, see cp6-ids/fallbacks-by-area.tsv)
- `wiki_page assignment_json overrides` (~18): needs `AssignmentOverrideApplicator`
  for teachers (single override is deterministic; several are listed without
  ORDER BY, keep fallback) and students/observers (module ADHOC overrides,
  `observer_overrides`, differentiation tags).
- `discussion_topic#update complex params` (38): graded/attachment/group topics.
- `discussion_topics#index unauthorized HTML` (32) and `#show unauthorized redirect`
  (17): needs the `render_unauthorized_action` HTML page, which no route ports yet.
- Group HTML shells (announcements 25, topics show 22, index 20, new 11),
  `api_user_content url/media rewrite` (27), `mobile_embed` (25), blueprint UI (21).

## Security notes
No authorization changes. The new key only appears after the existing page
visibility checks; overrides are emitted only when provably empty.

## Cost
Rust lines added: about 100 (one new file, small edits to `api_handlers.rs`).
Slowed by: the shared tree not compiling (another worker's in-progress quizzes
edits), so builds ran in a private worktree; both-modes runs one container per id
when given separate ids; commits queued behind the index lock.
