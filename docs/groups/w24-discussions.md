# Wave 24: discussions and user content

Area: `routes/discussions*` and `web/src/user_content*` (slot 12).

## Counts

| | Before (cp23, `dbbdce41e99`) | After |
|---|---|---|
| `Fallback(` sites in the area | 70 | 54 |
| Proxied requests in the area, check suite | 0 | 0 |
| Proxied requests in the area, outside the check suite | 0 | 0 |

## Landed

- `489e7474671` lock: pin html5ever 0.36.1 for canvas-a11y.
- `3813a2b4ded` Serve discussion mentions and odd user content:
  - html5ever 0.37 and later parse the customizable `<select>`, which
    Nokogiri's Gumbo does not. Version 0.36.1 still has Gumbo's in-select
    insertion mode, so every `<select>` refusal is gone. The sanitize and
    fragment corpora pass with 0 refusals.
  - Gumbo's limits (tree depth above 10,000 for CanvasSanitize and above 400
    for the default config, more than 400 attributes on an element) raise
    Rails' `ArgumentError` through `Fallback::raised`. Behind
    `validate_is_parsable!` (`process_incoming`, `collect_attachment_ids`)
    they raise `Api::Html::UnparsableContentError` with the message
    "X caused by X". `process_incoming` now parses before its
    might-need-modification shortcut, as Rails does.
  - `css_size` follows Ruby's `String#to_f`, `Float#to_s` and the
    FloatDomainError on infinity. A unit test covers 39 Rails cases.
  - Precise anchor text, media comment ids (Ruby `^media_comment_`, CGI and
    path-segment escaping) and media anchors inside svg or math are ported.
  - `api_user_content` contexts use `tableize`.
  - Discussion entry create and update send Discussion Mention through
    graphql's `plan_mentions`, `plan_entry_mentioning` and `send`. A draft
    entry's `grants_right?(:read)` decides which mentioned users get the
    message text (`mention_readers`).
  - Mentions are created in `User.where(id:)` order. The graphql worker's
    `heap_order` (`ad558b720ec`) landed this first. My `users.*` version
    gated the same way and was dropped in its favour.
  - The mention stream items are written one `generate_all` per mention, so
    the instances follow mention order. On create, the author's own mention
    instance stays unread.
  - The entry update queues the materialized view and runs the module
    action before it creates mentions (after_save order). A web entry update
    serializes `discussion_topic_id` after `id` (`EntrySave::WebUpdate`).
  - Gate-1 caseset: `rust/scripts/w24-discussions` (`run.sh gate`).

## Gates

- Gate 1 (`rust/scripts/w24-discussions/run.sh gate`): 31 cases covering
  HTTP and the full DB row diff. They include mentions on create, reply and
  update, anonymous, require-initial-post and group topics, self-mentions,
  mentions of users outside the course, outsider and logged-out posts,
  `<select>`, depth 10,000 and 10,001, 400 and 401 attributes, CSS sizes and
  media anchors. Build 6 matched 31 of 31. The rebased build matched 30 of
  31: the group-topic mention order flips between runs in Rails itself,
  because each stream generation touches users and so reorders the heap.
- Gate 2 (`both-modes.sh`, slot 12), Rails alone and with Rust in front:
  `discussion_topics_api_spec.rb` (248), `announcements_api_spec.rb` (40),
  `discussion_topic_users_controller_spec.rb` (4), `user_content_spec.rb`
  (57), `stream_items_api_spec.rb` (39), `requests/discussion_topics_spec.rb`
  (2), `discussions_threaded_spec.rb` (50) and
  `discussions_reply_attachment_spec.rb` (9). There were no failures in Rust
  mode beyond the 3 that also fail with Rails alone
  (`discussion_topics_api_spec.rb:4148`, `announcements_api_spec.rb:566` and
  `:654`).
- Gate 4 (`gate4.sh`): a mutant that skips the mention send on create fails
  both mention cases, and the case without mentions still matches.
- `cargo test -p canvas-a11y`: 27 lib tests, the fragment corpus (4,052, 0
  refused) and the sanitize corpus (5,986 checks, 0 mismatches) pass.

## Left (54 sites) and owners

- **Graded topics: create, update, entries, edit and show (assignments or
  grading).** `entry_create.rs` 234-260, 573 (attachment image or media:
  files), 732-768; `topics.rs` 709-916, 1438-1543, 1918-1924, 3727-3800;
  `group_edit.rs` 115 and 316; `group_show.rs` 131 and 136; `edit_page.rs`
  555-569. These need assignment creation, overrides, checkpoints and
  `submit_homework`.
- **Topic broadcasts (calendar or notifications).** `topics.rs` 1116, 2144
  and 2147, and `topic_stream.rs` 28. The section-specific broadcasts need
  `gw10::filter_users_with_section_visibility` (graphql) to match Rails'
  `users_with_section_visibility`. Rails' `instructor` scope has no
  designers and checks course state, and `active_or_pending` excludes
  `inactive`. Group, graded and duplicate topics need participant plans.
- **Destroy.** `topics.rs` 2768, 2790 and 2794, and `entries.rs` 1314 (the
  assignment, content tag, paced overrides and submission side effects).
- **Duplicate.** `topics.rs` 3051 and 3272 (model duplication).
- **Accessibility checker.** `announcements.rs` 441 and 756: `check_content`
  Unsupported in the a11y rules (accessibility worker).
- **LTI asset processors.** `pages.rs` 2150, `group_show.rs` 512 and
  `entry_create.rs` 234 (lti).
- **Other.** `discussions.rs` 1724 is `_method` override: Rack
  MethodOverride belongs in a shell-wide layer. In `pages.rs`, 240 is
  referer send_broken_content, 1953 is a page without a login, and 2138 is
  the enhanced_rubrics env. `llm_summary.rs` 201 and 213 need Vault and
  encrypted credentials.
- **The `user_content.rs` residual (`html_error`).** API equation images
  need a Ritex LaTeX-to-MathML port. Also left: `~` shard ids, the course
  link trailing slash, `process_incoming` host-link URI edge cases, the
  associable link scheme or shard, and a second precise anchor rewrite.

No new crates.
