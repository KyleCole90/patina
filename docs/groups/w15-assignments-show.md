# Wave 15: assignments-show (slot 2)

2026-11-30 21:05 to 22:30 UTC. 3 cp14 proxied requests moved, in 1 code commit.

## Commit (cp14 requests moved)
- `3a71cbbd927`:
  - `assignments#show external_tool quiz_lti` (2): a teacher's quiz_lti show page. `quiz_lti?` now comes from the tag's tool (`tool_id == "Quizzes 2"`), not from the url containing "quizzes". `set_return_url` reads the referer, and the rubric dialog, rubric section and `rubrics_component` are skipped. Students, `new_quizzes_native_experience` and site admin `new_quizzes_navigation_updates` still fall back, as does a tag tool that disagrees with the matched tool.
  - `external_tool no matching tool` (1): the shared LTI `find_tool_from_url` now returns the preferred (tag) tool when it `matches_host?` the url, unless the matched tool is 1.3 and the preferred one is 1.1, as `ToolFinder.from_url` does. A module item at `http://what.example.org/A` for a tool at `http://what.example.org` now launches.
  - Shared change: `routes/lti/launches.rs` (`AssignmentLaunchArgs` gains `quiz_lti` and `quiz_return_url`, constructed only by `tool_page.rs`; the matcher change above). Parity scripts: `rust/scripts/assignments-show/quiz_lti/`.

## Gates
- Gate 1 (`quiz_lti/run.sh`, slot 2, HEAD `34c8e70f54e` plus mine): 12 of 12 identical. Teacher with 7 referers (none, assignments/new?quiz_lti, assignments, gradebook, course, modules, quizzes?quiz_lti), plus student, outsider (401), anonymous, and the module item for a teacher and a student. Masked: oauth nonce, timestamp and signature, tool form id, wrapper uuid. The Rust log shows the teacher, outsider and module item requests served by Rust.
- Gate 2, check-suite ids, rust vs external, both 0 failures: assignments_external_tool 10, assignments_quiz_lti 2, context_modules_external_tools 4, context_modules_progressions 21.
- Gate 3: every quiz_lti and module item request in gate 2 had `served="rust"`. The 2 spec fallbacks belonged to other areas: `lti 1.3 html launch` and `assignment update external tool line items`.
- Gate 4: a build whose `quiz_return_url` ignores the referer gives 6 of 12. All 6 referer cases differ.
- `table_tests` pass.

## Blockers (stay fallbacks)
- `complex override table` (6), `module overrides` (5): Ruby's unstable `sort_by` over rows with no ORDER BY (w13). I found no new approach.
- `plagiarism or annotation or asset_processor` (3) and the unregistered `GET /asset_processors/:id/reports/:id/launch` (1): LTI 1.3 asset processor launches. They need a signed JWT and a random OIDC state, from LTI area code that hasn't landed.
- quiz_lti for students and with the native experience flag: not in the check suite. These stay narrow fallbacks.

## Cost
Rust +140/-27 in 1 commit, plus 85 lines of parity scripts. No new dependencies. The commit includes one shared-layer change, `routes/lti/launches.rs` (above).
