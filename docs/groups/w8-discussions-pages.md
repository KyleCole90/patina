# Wave 8: discussions-pages (slot 10)

Timeboxed to about 2 hours. One target done; release builds took ~9 min each.

## Done
- `discussion_topic#update complex params` (38 at cp7), partly. Commit
  "discussions: update topics that carry a file". All 38 came from
  `discussion_topics_api_spec` `PUT 'update'`; 22 were topics that already have
  an attachment but sent no attachment params. Rails' `apply_attachment_parameters`
  only acts on `attachment`/`remove_attachment`, and `sync_attachment_with_publish_state`
  only writes when `workflow_state` or `locked` changes, so Rust now serves the rest
  and falls back as `discussion_topic#update attachment publish sync` otherwise.
  The old reason is split into `assignment params` (14), `attachment params`,
  `attachment publish sync` (7) and `group params` (2).
  Update fallbacks in the spec file: 38 to 30 (the others now reach later checks:
  `message sanitize` 4, `attachment associations` 1, stream items 2).

## Gates
1. `rust/scripts/discussions-pages/http_diff_topic_att.sh` (setup `setup_topic_att.rb`):
   9 of 9 identical (status, headers, JSON with pair ids normalized, and the saved
   topic and attachment rows). Teacher title/message/podcast/type, unpublish and
   lock (both fall back), student, outsider, anonymous (refused).
2. `both-modes.sh --only "external rust"` on the 245 check-suite ids of
   discussion_topics_api_spec: external 245/0 failures, rust 245/0 failures.
3. Rust log during gate 2: 224 served="rust" on discussion_topics paths; update
   fallbacks listed above.
4. Negative control: not run (time; each rebuild is ~9 min).

## Left (largest first)
- `update assignment params` (14), `attachment publish sync` (7), `group params` (2).
- `discussion_topics#index unauthorized HTML` (32), `#show unauthorized redirect` (17):
  need an HTML `shared/unauthorized` page and a session flash writer
  (`session.rs` only reads/strips flash). Neither exists yet; shared work.
- `api_user_content url/media rewrite` (27), `#show mobile_embed` (25), group HTML
  shells (announcements 25, pages 23, topics show 22, index 20, new 11), blueprint UI (21).

## Security notes
No authorization changes; the new path runs after the existing read/update checks.
Gate 1 includes student, outsider and anonymous refusals.

## Cost
Rust: ~20 lines changed in `routes/discussions/topics.rs`. No shared-file changes.
Slowed by: the shared tree not compiling (another worker's courses edit), so builds
ran in a private worktree; 9-minute release builds.
