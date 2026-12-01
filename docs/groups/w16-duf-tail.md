# Wave 16: duf-tail (slot 8)

The predecessor's "portable, not done" list. Gate scripts: `rust/scripts/duf-tail/` (`run_gate.sh NAME`; `RAILS_ONLY=1` for Rails against itself). Final gate 1 ran on a build of `ec555e6fb10` plus these changes.

## Commits (cp15 requests moved: 9 of 9; nothing left)
- `a596cf2c3d0` spec (`new_files_folders_spec.rb[1:2:4]`): the example counts the name link's focus calls and waits for both of `FolderChild.saveNameEdit`'s timers before the next Enter. A global count failed against Rails, which makes extra link focus calls, so it counts per link. 5/5 external, 5/5 rust. Committed with `commit-paths-any.sh`.
- `8ce50f9f2da` (2) `confirmations/:id/re_send`: `send_confirmation!` for an email or SMS channel and its Registration message (SMS template, `to_email`, DeliverWorker job). G1 resend 13/13, 24 DB lines. G2 the two re_send examples (`[1:1:6,1:1:7]`, not in the check suite) pass in rust mode; external fails both because the Rails server caches the missing Notification before the spec creates it. G4: an SMS body without the code fails only `:106` and the DB rows.
- `4017a0be2b8` (2) user merge with enrollments: past LTI ids, one duplicate enrollment resolved with Rails' keeper SQL (ties to Postgres), the rest moved, merge records. G1 merge 1/1, 93 DB lines. G2 people/users_spec 15 both.
- `fe620ef48fe` (2): `group_category_id` on an ungraded topic (w15 patch plus the assignment from the params, children copy attachment associations; G1 gcat 6/6, 17 lines) and duplicating a graded or checkpointed topic (`insert_at`, checkpoints in `sub_assignments` heap order, the copy's `update_based_on_date` after the assignment's jobs; G1 dupcp 5/5 three times, 1391 lines). G2 discussion_topics_api 245, discussions_index_page_teacher_v2 29, context_module_items_api 121 both.
- `6fae245e039` (1) `GET /image.jpg`: Rails answers the router 404, not a 500, logged out and logged in and on an empty DB, so no ErrorReport exists to port. A browser-like Accept takes the format from `.jpg`. G1 imgjpg 4/4; G2 rce_next 38 both.
- `f395e79d761` (1) SpeedGrader's comment with a file: the assignment's attachment (md5 root or stored), `attachment_ids` and `cached_attachments` YAML, `.text` answered as text/plain whatever the Accept (the browser posts it from a plain form, `attachments[1]`). G1 sgfile 7/7, 314 lines; G2 speedgrader_comments 26 both, 237/237 Rust-served including the upload.
- Shared, backwards-compatible: `dad69c03eeb` (email `layout` visible), `46820cb5a07` (modules `copy_checkpoints` visible), `611081cca7e` (`cached_attachments` TimeWithZone renders its time, not null), `a65ebce4946` (`lti_id` on a submission the comment path creates or posts), `798dd26e347` (`api::serve_json_upload_matching`). Scripts: `926264de0b8`.

G3: discussion_topics_api 327/327, teacher_v2 258/258, context_module_items_api 144/144, users_spec 131/131, communication_channels 54/54 Rust-served; re_send 2/2, merge 2/2, duplicates 15/15 Rust. `table_tests` pass.

Allowed differences: twin-fixture ids, uuids, codes, timestamps; the duplicate response's `checkpoints` sorted by tag (Rails reads `sub_assignments` without ORDER BY, and twin fixtures have different heap layouts); sgfile requests run on the real clock (comments order by `created_at` only, so frozen time leaves ties to the heap).

| Cost | |
|---|---|
| Wall time | 2026-12-01 12:23Z to 20:05Z |
| Rust lines | crates +1382 / -52 in 10 commits; gate scripts +635 |
| Slowed by | 25-minute release builds (10 of them) and a 30-minute commit lock |
