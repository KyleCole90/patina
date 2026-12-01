# Wave 16: discussions-users-files (slot 8)

Gate scripts: `rust/scripts/discussions-users-files/` (`run_gate.sh NAME` for twin fixtures with a DB dump, `RAILS_ONLY=1` for Rails against itself; the `*.py` page gates run alone). G2 ran check-suite ids in rust and external modes on slot 8.

## Commits (cp15 requests moved: 19)
- `99db5765c41` shared, backwards-compatible: `api::serve_json_upload` hands one multipart file part to the handler; a fallback forwards the original body.
- `73a8da4eac4` (4, `non-form request body`): entries and replies with an uploaded `attachment`. User file in `my files/unfiled` (folders as Rails writes them: root position NULL, root account 0), linked to a same-md5 root or written to the store, renamed past duplicates, `infer_encoding` queued for text. Graded topics, files over 1 KB, images and media fall back. G1 entatt 10/10, 30 DB lines; G2 discussion_topics_api 245 both. G4: dropping the rename fails entatt 2 cases and exactly `[2:19:9:1]` `[2:19:10:1]`.
- `d637ac84d2c` (2): `become_user_id` (load_user's act-as redirect, `can_masquerade` extracted from users#masquerade) and `/api/v1/conversations/unread_count.json` (chrome's handler). G1 become 6/6, including a teacher refused and an unknown user; G2 collaborations_teacher 5, conversations_api 117, people/users 15, new_user_search 17 both.
- `45f4452ba99` shared serializer fix: a request's `verifier` stays in `url` when `disable_adding_uuid_verifier_in_api` keeps the uuid out.
- `450eb6ad613` shared (3, `page without a login`): the router 404 page logged out (`Shell::load_anonymous`), and as JSON without the head consent script or a CSRF cookie. G1 nf404 6/6, all Rust-served.
- `a324e07a84f` (4, `non-HTML format`): files#show JSON for the owner's file (attachment json, `public_url`, nil canvadoc session, user-context AssetUserAccess). G1 ufjson 6/6 with DB rows; G2 user_content_post_processing 12, originality_reports_api 76, files_controller_api 144, folders_controller_api 132 both.
- `ecf8b3af2d8` (2): csp_settings with external tools: Rails' tools SQL without ORDER BY, so `tools_whitelist` keys match; LTI 1.3 and environment overrides fall back. G1 csp 5/5, each case 3 times per side.
- `ff59f9e80d2` (1): accounts#settings with stored integration keys. No key type is registered outside specs, so none renders. G1 eik same with and without keys; G2 csp_settings 25, admin_settings_tab 36 both.
- `2492bf8c91f` (1): roster user page for one's own profile, through `own_profile_main` shared with `/about`. G1 rosterown 4/4; G2 people 75 (rust `:608` failed once on the known `fixDialogButtons` flake, then passed 2 of 2), profile 51 both.
- `77de04bea3f` (1, `page without a login`): the anonymous topic page in a public course (login redirect with return_to). G1 anontopic 8/8; G2 context_modules 49, discussion_topic_show 35 both.

Allowed differences: twin-fixture ids, uuids, timestamps. Every Rust page omits the final newline. On the login redirect, Rust doesn't set the random `_csrf_token` or `log_session_id` cookies (pre-existing in the shared helper). On accounts#settings, ENV.CSP reads an enabled account CSP as off, and one tooltip's indentation differs (both pre-existing, normalized in eik.py).

## Left
- Real blocker (spec relies on Rails being slow): `new_files_folders_spec.rb[1:2:4]` failed 1 of 4 runs with Rust and passed 6 of 6 with Rails. Enter lands on the new folder's name link, which `FolderChild.saveNameEdit` focuses 100 ms after a save. Rails takes 70 to 80 ms per POST and Rust about 5 ms, which shifts that window.
- Portable, not done (each needs new machinery): confirmations re_send (2: Registration messages to a channel and the SMS template), user merge with enrollments (2), group_category_id on an ungraded topic (1: creating the assignment plus group child topics), duplicating a checkpointed topic (1), the SpeedGrader `.text` comment upload (1), `GET /image.jpg` (1: a router miss for format jpg that Rails answers 500 logged out).

| Cost | |
|---|---|
| Wall time | 2026-12-01 04:45Z to 12:25Z |
| Rust lines | crates +973 / -168 (10 commits), gate scripts in `rust/scripts/discussions-users-files/` |
| Shared-layer changes | `api/mod.rs` (99db5765c41), `serializers/attachment.rs` (45f4452ba99), `chrome.rs` (450eb6ad613); single hunks in `inbox.rs`, `groups_collab/collab_writes.rs`, `accounts/*` |
| Slowed by | 20 to 25 minute release builds; a commit lock queue of 40+ minutes |
