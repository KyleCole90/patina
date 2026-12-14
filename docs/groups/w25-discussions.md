# Wave 25: discussions and user content

Area: `routes/discussions*` and `web/src/user_content.rs` (slot 9).

## Counts

| | Before (cp24, `c920e64973f`) | After |
|---|---|---|
| `Fallback(` sites in the area | 54 | 36 |
| Proxied requests in the area, check suite | 0 | 0 |
| Proxied requests in the area, outside the check suite | 0 | 0 |

Of the 18 sites removed, 11 are this report's commits (12 removed, 1
added: the node path refusal). The other 7 went with the wave 25 lti,
accessibility and notifications commits (asset processor notices, the
checker's `Unsupported`, broadcasts). The proxied counts are cp24's; checkpoint 25 recounts them.

## Landed

- `3c3f43e1000` api: record a Rack method override on Params
- `802caa24250` a11y: match Ruby's Unicode \b in css values
- `caf57c9205e` discussions: port graded destroy and the rubrics env
- `acd6e2ebb3a` web: parse JSON floats exactly

- `_method`: `Params::rack_override` records a real Rack override (a
  form POST whose `_method` names another verb). Discussions reroute only
  that, in Rust. A `_method` on a GET, in a JSON body, or set to `post`
  is a plain param, as in Rack.
- a11y: the accessibility worker's `dde0fc95cdb` landed the same
  css_parser port while this wave's copy waited, so this report keeps only
  what it adds. A 4,000-style corpus recorded from Ruby
  (`rust/scripts/w25-discussions/css_corpus.rb`) runs as a test. It found
  67 mismatches from an ASCII `\b` where Ruby's is Unicode (`#abcé` is no
  hex color in Ruby), now fixed.
- Topic destroy with an assignment runs `Assignment#destroy` through the
  assignments `DestroyPlan`, split from `destroy_cascade` so a topic can
  plan before its first write. Non-module content tags and their paced
  overrides are destroyed in Rust.
- Entry destroy on a checkpointed topic unsubmits the checkpoint
  submission and aggregates the parent (`update_topic_submission`).
- Show: `enhanced_rubrics_assignments_js_env` through the quiz page's
  helper, behind the site admin `enhanced_rubrics_assignments` flag. A new
  `COURSE_ID` lands after `ACCOUNT_LEVEL_MASTERY_SCALES`, as in Ruby. The
  referer check uses the shared `check_broken_link`.
- Group show of a graded topic: deleted assignments, concluded courses and
  assignments in another course.
- Announcement and topic scans refuse, before the scan is written, an
  issue whose node path is over 1,024 chars: Rails fails that insert into
  a failed scan with an error report.
- `canvas-web` turns on serde_json `float_roundtrip`. The default parser
  can land 1 ulp off (a stored contrast ratio 9.039555596643915 came back
  as 9.039555596643917); Ruby parses exactly. This applies to every JSON
  parse in the web crate.

No new crates.

## Gates

- Gate 1 (`rust/scripts/w25-discussions/run.sh`, slot 9, HTTP plus a full
  DB row diff):
  - `destroy`: 17 of 17 identical. This covers graded, rubric and quiz
    topic destroy, assignment destroy, checkpoint entry destroy, a student
    and logged out, and the `_method` cases. Assignment destroy of an
    assignment with both a topic and a quiz is proxied by the assignments
    area's existing fallback.
  - `pages`: 12 of 12 identical: graded and rubric show pages, the broken
    link referer, and scans of svg, frameset, odd css, and trees 500 to
    1,200 deep (node paths over 1,024 chars, and Rails' stack overflow).
  - `W25_RUBRICS=1 … pages` (rubrics flag on): 12 of 12 identical.
  - All three ran again on `rust-port` at `acd6e2ebb3a`, after the
    landing (C was 3-way merged onto notifications' `topics.rs`), with the
    same results.
- Gate 2 (`both-modes.sh`, slot 9, check-suite examples), external and
  rust: `discussion_topics_api_spec.rb` (245), `announcements_api_spec.rb`
  (37), `discussion_topic_users_controller_spec.rb` (4),
  `stream_items_api_spec.rb` (35), `discussions_threaded_spec.rb` (50) and
  `discussions_reply_attachment_spec.rb` (9): 0 failures in either mode.
  The rust run was repeated on the tree rebased onto lti and a11y work.
- Gate 4 (`gate4.sh`): a mutant that skips the checkpoint aggregate fails
  both checkpoint entry destroy cases (the parent submission), and the
  other 15 cases still match.
- `cargo test -p canvas-a11y`: 28 lib tests (with the css corpus) and the
  fixtures, fragment and sanitize corpora pass.

## Left (36 sites) and owners

- **Graded create, update and entries (mine, not reached).** `topics.rs`
  709-916, 1474-1579, 1954 and 1960, 3798-3871; `entry_create.rs` 235-258
  and 717-753. These need graphql `CreateDiscussionEntry`'s checkpoint and
  group logic, assignment creation and overrides, and `submit_homework`.
  `entry_create.rs` 558 is an image or media attachment (files).
- **Duplicate (mine, not reached).** `topics.rs` 3112 and 3343 (model
  duplication).
- **Observer overrides.** `edit_page.rs` 568 and `group_edit.rs` 115
  (serializer `observer_overrides`).
- **Broadcasts (notifications).** `topics.rs` 1131 and 2201.
- **LLM summary credentials.** `llm_summary.rs` 201 and 213. A port to
  `crate::vault::aws_credentials`/`credential` is drafted but was not
  gated (no fake Bedrock plus Vault run), so it did not land.
- **a11y.** `announcements.rs` 39 is the node path over 1,024 chars.
- `pages.rs` 1947 is a page without a login.
- **`user_content.rs` 1158 (`html_error`).** Equation images need a Ritex
  LaTeX-to-MathML port; not started.
