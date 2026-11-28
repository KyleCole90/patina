# Wave 12: user-content (slot 17)

One shared port of `Api#api_user_content`, `process_incoming_html_content`, `LinkedAttachmentHandler` and `Sanitize.clean`, in `crates/web/src/user_content.rs` (DB and policy) over `canvas_a11y::user_content` (pure HTML). Calendar's two resolver copies and the wiki page copy now delegate to it.

| Start UTC | End UTC | Ruby covered | Rust added (net) |
|---|---|---|---|
| 2026-11-27T15:31Z | 2026-11-28T05:30Z | `lib/api.rb` user content, `lib/user_content*.rb`, `lib/api/html/*`, `linked_attachment_handler.rb` (~1,300 lines) | +2,556 / -674 |

**Commits (cp11 requests moved)**
- `7578a3157af`, `eb63b61fee2`, `ae5193828b1`: the shared resolver. FilesHandler covers context lookup, replaced files via `FindInContextAssociation`, `hidden`/`no_preview` for files the viewer can't read, verifiers, `location`, and `precise_link_replacements`.
- `d17f58493cd`: `assignments_api#show` descriptions (30).
- `99e5231eaa2`: a `PreRendered` map on `Rows` for the serializers. Covers assignment index and groups (1), course syllabus (5), submission body (3), discussion topics and entries (3 plus 8 file link) and wiki pages (5 url/media, 1 file_association_access).
- `945346868ce`: `process_incoming` and attachment association writes for topics, entries, pages, calendar events and `submissions#create` (7 + 1 + 2 + 1). Rubric outcome rows get `Sanitize.clean` (19), and the legacy criterion now reads ids and `ignore_for_scoring` as ERB does.
- `23a9655df42`: course and group `preview_html` (2 + 3), account notifications (3), eportfolio rich text (5), assignment description writes (3), the GraphQL topic message (1) and quiz question/answer HTML (6).
- `82534c0563d`: `object`/`embed` signed snapshots (`find_user_content`), sessionless-launch and escaped page endpoints, association removal, and the calendar `file_association_access` guards dropped (7 in gate runs).
- `abc0a45433d`: calendar series association sync.

About 112 cp11 requests across 21 reasons moved.

**Gates (final build rebased onto `47a591df23a`)**
1. HTTP parity: `rust/scripts/user-content/http_diff.sh` 66/66 identical, all served by Rust (description, index, groups, syllabus, submission, topics, entries, pages, endpoints, objects, student refusal). `PRECISE=1` 61/61. `http_diff_incoming.sh` 59/59: write paths, preview_html, notifications, quiz question and a refusal. `verify_incoming.rb` found Rails and Rust wrote identical `attachment_associations` for all 40 record pairs. `http_diff_rubric.sh` 4/4. `secure_params` is stripped because it is a per-call random JWT.
2. Check suite, Rust mode, check-suite ids: 1,943/1,943 (16 files), then 832/832 and 269/269 on the final batches. user_content 57, discussion_topics_api 245, submissions_api 403, courses_api 427, calendar_events_api 269, pages_api 140, wiki_pages_api 55, assignment_groups 53, groups_api 117, account_notifications 33, quiz_questions 17, assignments selenium 118, rubric selenium 87, eportfolio 21, rcs 13. No failures, so no Rails-only comparison was needed.
3. Served: 3,686 rust / 297 proxy in the 16-file run. The only user-content reasons left in the gate runs are the three below.
4. Negative control: with the verifier insert dropped in `processed_url`, 12/57 `user_content_spec` examples fail; reverted.

**Left as fallbacks (none hit by cp11 traffic)**
- `attachment association foreign host`: `canvas_url?` compares a link's host with `HostUrl.default_host`, which comes from `X-Canvas-Test-Host`, and `Call` doesn't carry it.
- `api_user_content precise anchor text`: under `precise_link_replacements`, an anchor whose text repeats its href.
- `calendar_event child events attachment associations`: section child events with file links.
- Named content guards: media tracks, youtube_overlay, brand overrides, `equation_image`, script/style.

**Shared-layer changes**: new `user_content.rs` and `user_content_store.rs`. `Rows.user_content` added in serializers. `canvas_a11y::sanitize::clean_default` added. Call sites in pages, discussions, calendar, courses, groups, accounts, quizzes, assignments, eportfolios and graphql were switched to the helpers.

**What slowed this down**: the build queue under memory pressure, one dropped file after a `stash -u` rebase (now `rebase.sh` does per-file 3-way merges), and Spring caching a stale `Account.default` after spec truncation (fixed with `DISABLE_SPRING=1`).
