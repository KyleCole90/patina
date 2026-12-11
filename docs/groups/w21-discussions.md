# Wave 21: discussions (slot 12)

Area: `rust/crates/web/src/routes/discussions*`, `rust/crates/web/src/routes/pages*`,
and the shared user-content HTML rewriter (`rust/crates/web/src/user_content.rs`,
`rust/crates/a11y/src/{sanitize,user_content}.rs`, `rust/crates/db/src/user_content_store.rs`).

## Summary Counts

| Metric | Before (`be5a2440620`) | After (`2e64355850e`) | Delta |
|---|---:|---:|---:|
| Unregistered routes (`route-coverage.tsv`) | 0 | 0 | 0 |
| `cp20-rust` proxied hits in scope | 2 | 0 | -2 |
| `cp20-proxied` hits in scope | 0 | 0 | 0 |
| `Fallback(` in `routes/discussions*` | 314 | 269 | -45 |
| `Fallback(` in `routes/pages*` | 89 | 59 | -30 |
| **Area total (`routes/discussions*` + `routes/pages*`)** | **403** | **328** | **-75 (-18.6%)** |
| `Fallback(` in `web/src/user_content.rs` | 33 | 23 | -10 |
| **Area + `user_content.rs` total** | **436** | **351** | **-85 (-19.5%)** |
| All `rust/crates` `Fallback(` | 6,722 | 5,226 | -1,496 |

Check-suite `cp20-rust` proxied hits closed (`2 -> 0`):
- `process_incoming_html_content rewrite` (1 hit, `spec/selenium/wiki/wiki_pages_media_spec.rb[1:2:2:1]`):
  fixed in `488eb1a009e` by porting `MediaTag#as_anchor_node`, `media_attachments_iframe`
  rewriting, and `strip_host` invalid-URI passthrough, and removing stale guards in `pages/json.rs`.
- `api_user_content HTML rewrite` (1 hit, `spec/apis/v1/quizzes/quiz_submission_questions_api_spec.rb[1:3:2:2:7]`):
  fixed in `488eb1a009e` by allowing well-formed `<select>` elements (`option`/`optgroup`/`hr`/text/comments)
  in `canvas_a11y::sanitize` instead of blanket `Unsupported("select-element")`.

## Changed

Commits landed on `rust-port`:

1. **`488eb1a009e`** — `user_content: shared HTML rewriter, select, tracks, escape`
   - Shared helpers in `canvas_a11y::sanitize` (`clean_discussion_entry`, `select_raw_safe`, `select_dom_safe`),
     `canvas_a11y::user_content` (`MediaTrackTag`, `finish_api_user_content_with_tracks`,
     `prepare_html_user_content`, `finish_html_user_content`, `escape_user_content`,
     `incoming_media_comment_ids`, `process_incoming_with_media`), and
     `canvas_db::user_content_store` (`MediaObjectInfo`, `find_active_media_object`,
     `MediaTrackInfo`, `media_tracks_for_object`).
   - `canvas_web::user_content`: removed 16 legacy fallback guards (`escape`, `media comment`,
     `media tracks`, `precise link replacements`, `external file host`, `public_to_auth_users file`,
     file link context/fragment/path/query/location/verifier); added `sanitize_entry` and exposed
     `add_overrides_to_html`.
   - Removed obsolete caller guards in `routes/pages/json.rs` (-389 lines, -5 `Fallback(`),
     `routes/discussions/topics.rs` (-1), and `routes/discussions/entries.rs` (-2).
   - Added Gate 1 harness `rust/scripts/w21-discussions/{run.sh,diff.py,seed.rb,cases.py}`.
2. **`4b59a98f0dd`** — `discussions/pages: mentions, group HTML, pages BCE/API`
   - REST discussion entry mentions on create, reply, and update (`entry_create.rs`, `entries.rs`,
     `discussions_store.rs`): HTML sanitization, `data-mention` extraction, `mentions` inserts,
     sequence-preserving `stream_items` upsert, Psych YAML (`ActiveSupport::TimeWithZone` +
     80-column plain-scalar wrapping via `canvas_core::yaml::encode_ruby`), and the in-memory
     `read_state: "unread"` response quirk when mentions are created on a new entry.
     (GraphQL mention display in `ops_discussions.rs` was coordinated with `graphql-a` and
     landed separately in `78fb2ec58d4`.)
   - Group discussion HTML (`group_edit.rs`, `group_show.rs`, `edit_page.rs`): account groups
     (`course_id: Option<i64>`), group topic attachments (`load_files`), deleted topics, and
     unauthorized responses with `rce_js_env` + `instui_topnav`.
   - Pages HTML and API (`pages/html.rs`, `pages/group_html.rs`, `pages/api_handlers.rs`,
     `pages_store.rs`): eliminated all 9 `block_editor feature flag` sites (wired
     `block_content_editor` / `block_content_editor_eap` + user editor pref), revisions for
     missing pages (`build_new_course_page` / `new_group_page`) and unauthorized redirects/401s,
     `scheduled_page_publication` delayed job, `notify_of_update` title changes, Front Page
     baddies, and JSON `page_comment#destroy` unauthorized.
   - Replaced 23 `Target::load` fallbacks across `routes/discussions/*` with `Target::existing`.
3. **`a75c20b8f20`** — `discussions/pages: index, options, embed, validations`
   - `routes/discussions/pages.rs`: group index unauthorized (`rce_js_env` + `render_group_unauthorized`),
     account group index (`course_id: None`), course and group `default_discussion_options` +
     `COURSE_DISCUSSION_SETTINGS`, and removed erroneous `post_grades -> append_sis_data` guards.
   - `routes/discussions/group_edit.rs`: `embed=true` mobile embed layout.
   - `routes/discussions/edit_page.rs`: `DEFAULT_DISCUSSION_SETTINGS` on `#new`.
   - `routes/discussions/topics.rs`: `default_discussion_options` granular rights (`edit_discussion_anonymity`,
     `edit_discussion_options`, `edit_discussion_views`) and ActiveRecord 400 validations
     (`title` > 255, invalid `discussion_type`, blank announcement `message`) on create and update.
   - `routes/discussions/state.rs`: replaced `site_admin_id` fallbacks in `migrate_disallow` and
     `update_discussion_types` with `crate::site_admin::id`.
   - `routes/discussions/entries.rs`: supported `include_enrollment_state` / `include_context_card_info`
     on account-group topic views.
   - `routes/pages/{group_html,html}.rs`: removed non-canonical group edit fallback, ported
     deleted-group 404 and missing-wiki creation on group redirect, and ported `page_comment#create`
     message > 65,535 chars (JSON 400 with Canvas `Errors#as_json` + HTML flash redirect).

## Gates

- **Gate 1 (`rust/scripts/w21-discussions/run.sh`, slot 12):** **69 / 69 identical** across all 5 sets:
  - `html_rewriter`: **17/17 identical** (all `(rust)`)
  - `mentions`: **7/7 identical** (5/5 REST `(rust)`, 2 GraphQL `(proxy)` before `graphql-a` landing)
  - `group_html`: **14/14 identical** (13/13 logged-in `(rust)`, 1 logged-out `(proxy)` owned by `accounts-shell`)
  - `pages`: **19/19 identical** (17/17 ported `(rust)`, 2 unported `page_comment#create` `(proxy)`)
  - `commit3`: **12/12 identical** (all `(rust)`, byte-for-byte JSON key order)
  - Also re-ran `w20-discussions/proxied` on Commit 1: **45/47 identical** (only the 2 pre-existing
    proxy `error_reports` `HTTP_X_FORWARDED_FOR` diffs).
- **Gate 2 (`rust/scripts/both-modes.sh --only "external rust"`, slot 12):** exact example-level
  parity (0 new failures across all runs; 0 cp20 HTML rewrite proxied hits):
  - Commit 1 (`both-modes-1`): `quiz_submission_questions_api_spec.rb` (35/2), `wiki_pages_media_spec.rb` (12/11),
    `pages_api_spec.rb` (143/2), `wiki_pages_api_controller_spec.rb` (52/20), `discussion_topics_api_spec.rb` (248/1).
  - Commit 2 (`both-modes-2`): `wiki_pages_controller_spec.rb` (71/50, 128s -> 79s),
    `pages_api_spec.rb` (143/2, 215s -> 87s), `discussion_topics_api_spec.rb` (248/1, 239s -> 215s),
    `discussion_topics_controller_spec.rb` (322/283, 321s -> 251s).
  - Commit 3 (`both-modes-3`): `discussion_topics_api_spec.rb` (248/1, 409s -> 200s),
    `discussion_topics_controller_spec.rb` (322/283).
- **Gate 4 (`gate4.sh`):** verified `locale_display_name("fr")` mutation caught by `w21-discussions/html_rewriter` (14/17, 3 diffs).
- **Unit & static gates:** `canvas-a11y` 23/23 passing; `table_tests` ok; `python3 rust/scripts/write-safety/check.py`
  = `0 fallback(s) after a write` on every commit.

## Left

Remaining `Fallback(` sites by file (area total: 328; `user_content.rs`: 23):

- **`routes/discussions/topics.rs` (66):** complex topic create/update params (attachments, assignment
  creation/removal/checkpoints/overrides, `lock_all_announcements`, `fancy_midnight` `lock_at`,
  `horizon_course` / `usage_rights_required`, observer alerts, active broadcast/stream edge cases,
  `child_topic` redirect, reorder/duplicate edge cases). Owner: `discussions` (broadcasts shared with `calendar-notify`).
- **`routes/discussions/pages.rs` (49):** non-HTML format suffixes/accepts (`.atom`/`.rss`/JSON),
  logged-out `page without a login` (owner: `accounts-shell`), filtered HTML index params,
  `group topic overrides` / `course paces`, `group side comments` count, `insights` deleted topic,
  `show` graded date lock / enhanced rubrics / LTI asset processor. Owner: `discussions` / `accounts-shell`.
- **`routes/discussions/entry_create.rs` (33):** `Discussion Mention` broadcast notifications
  (needs `discussion_mention.email*.erb` in `notifications.rs`; owner: `discussions` / `calendar-notify`),
  entry attachments (graded, quota, media/thumbnails, no-extension), complex stream items
  (>14d, delayed/locked/override/inactive), graded topic checkpoints/plagiarism/overrides. Owner: `discussions`.
- **`routes/discussions/w16_b2.rs` (27):** legacy web `discussion_entries` / `discussion_topics`
  form actions (deleted/missing entry/topic HTML flashes, side effects, blueprint child destroy,
  replies/plaintext). Owner: `discussions`.
- **`routes/pages/api_handlers.rs` (19):** `estimated_duration` create/update, `block_editor_attributes`
  malformed shapes, `notify_of_update` on group/concluded/selective-release/locked/module pages,
  empty version YAML edge cases. Owner: `discussions`.
- **`routes/discussions/group_show.rs` (18):** non-HTML/logged-out/mobile-embed unauthorized,
  group graded/root topic show, module locks/items, overrides, section visibility. Owner: `discussions` / `accounts-shell`.
- **`routes/pages/html.rs` (17):** `page without a login` (owner: `accounts-shell`), `horizon`/homeroom
  course states, `wiki_pages#new` unauthorized double-render, `outcome_alignment_non_scoring_content`,
  `immersive_reader_wiki_pages`, `study_assist`/`notebook`, `page_comment#create` unauthorized /
  missing param, `page_comment#destroy` HTML 401. Owner: `discussions` / `accounts-shell`.
- **`routes/discussions/llm_summary.rs` (17):** external LLM summary generation & prompt presenter
  calls. Owner: `discussions` / external AI service.
- **`routes/discussions/state.rs` (11):** `mark_all_topic_read` `context_module_action`,
  `MessageableUser::Calculator`, summary/LLM endpoints, `insight_entry_update` notes > 1024,
  `update_discussion_types` missing array. Owner: `discussions`.
- **`routes/discussions/edit_page.rs` (11):** `root_topic` redirect, `default_due_time`,
  `grading_periods`, section/override visibility, temporary enrollment, conditional release
  assignments, non-admin `assignment_overrides`. Owner: `discussions`.
- **`routes/discussions/entries.rs` (10):** missing/empty materialized view, entry update
  attachments / `plaintext_message` / `root_topic` / mention notifications, entry destroy
  submission/subscription side effects. Owner: `discussions`.
- **`routes/pages/json.rs` (9):** malformed `block_editor` JSON and unexpected version YAML
  field/timestamp shapes (defensive parse guards). Owner: `discussions`.
- **`routes/discussions/topic_stream.rs` (8):** topic broadcast notifications and inactive
  course/group stream guards. Owner: `discussions` / `calendar-notify`.
- **`routes/pages.rs` (6), `routes/pages/group_html.rs` (6), `routes/discussions/group_edit.rs` (6),
  `routes/discussions.rs` (5), `routes/discussions/announcements.rs` (5), `routes/discussions/module_action.rs` (3),
  `routes/pages/assignment_json.rs` (2):** horizon public access, `tab_configuration` YAML errors,
  group new/params/visibility/double-render, group graded/post_to_sis/grading_periods edit,
  account announcements Rails 500s, multi-tag `context_module_action`, missing page assignment rows.
- **`web/src/user_content.rs` (23):** `youtube_overlay`, unknown/media context, brand overrides
  on `api_user_content`, replaced file ambiguous folder/name/path, attachment association foreign
  host / no user, and `html5ever`/`sanitize` `Unsupported` error propagation boundaries.
- **Cross-area callers:** `routes/quizzes/*` (handled by `quizzes`), `routes/submissions/*`
  (handled by `submissions`), `routes/calendar/*` (handled by `calendar-notify`), `routes/accounts/*`
  (handled by `accounts-shell`), `routes/graphql/ops_{discussions,wave7,wave10}.rs` (handled by
  `graphql-a` / `graphql-b`), `routes/accessibility.rs` (handled by `groups`), and
  `routes/lti/grade_passback.rs` (handled by `lti-tools`) can reuse the shared helpers landed in
  `488eb1a009e` without colliding across active wave 21 worktrees.
