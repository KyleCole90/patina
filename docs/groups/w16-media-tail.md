# w16 media-tail (slot 4)

| Start UTC | End UTC | Rust added | Commits |
|---|---|---|---|
| 2026-12-01T13:38Z | 2026-12-01T20:21Z | crates +1896 / -104, scripts +810 | below |

**Ported** (all 15 requests media-services left, cp15 counts):
- `1f6bbf32465` conference `join` (1): `add_attendee`, `restart`, asset access, then the signed BigBlueButton `create`. SUCCESS saves key, passwords, domain and `createTime`, then redirects to the signed `join` URL. `nil` sets the flash error. Non-initiators go to Rails before any write, because `:resume` and `active?` ask BigBlueButton.
- `ec555e6fb10` create with `calendar_event` (1): ISO dates and the course event; `sync_conference` invites the course. `new_event_created` is planned before any write, and a plan with deliveries goes to Rails. With the notification present, Rails picked recipients but sent nothing, so the message body is unverified. Same commit: long-running Wimba `close` (1). Once the clock moves past `ended_at`, `active?` is false. Only a frozen clock, where Rails asks Wimba `statusClass`, goes to Rails.
- `2a864680d26` summary LLM call (3): Bedrock credentials are read the way `Canvas::Credentials` reads them. With no `bedrock_creds`, Rust runs the rate-limit INCR/EXPIRE/DECR, writes the `capture_exception(:discussion_summary)` ErrorReport and answers 422, or 429 at the limit. Credentials, Cedar or an existing summary go to Rails before any write.
- `4899fff7298` insight (1): `needs_processing?`. A stored hash that isn't 64 hex digits can't equal the SHA-256, so Rust answers when no candidate's hash could match. Plausible hashes go to Rails (a GET).
- `b4d6c483483` collaborations update (3): Signet's token POST to Google, made first with Faraday's headers (`canvas_http::faraday_post_form`). On 400/401/403 Rust saves the form (document case) and renders googleauth's 500 in the course layout, recording PUT. XHR and groups go to Rails.
- `75bfedd9f06` Turnitin resubmit (1): text-entry asset reset, the save's writes and jobs, then `submit_to_turnitin`.
- `a0410aac759` submission previews with Canvadocs (2): `canvadocable?` links and `doc_preview_attributes`, with the HMAC-SHA1-signed `canvadoc_session_url` blob.
- `73280c0292d` `rescue.rs` now uses `page/error_pages.rs`'s `error_form` (email is an `Option`). Both outputs are unchanged.

**Gates** (final, on HEAD `9ec3fc72ee6`; `table_tests` ok)
1. `rust/scripts/media-tail/run.sh <setup> <diff>`: join 5/5, plus 5/5 against a fake BigBlueButton during work (TEST-NET docker network, since CanvasHttp blocks private ranges; `create` URLs equal Rails' with passwords and checksum masked). Calendar 7/7 (also with the notification), LLM 3/3, Wimba 2/2, canvadoc 2/2 (each side's HMAC checked against the key), Turnitin 2/2 (job rows equal), collab 4/4, insight 2/2. Rescue regression (media-services iframe) 20/21; the one diff is the proxied case's X-Forwarded-For.
2. Check suite, external and rust, all pass: big_blue_button_conference 17, conference 6, conferences_api 16, discussion_topic_show 35, dashboard 36, assignments_submissions_student 36 (+ the Canvadocs example :419), speedgrader_teacher_submission 22, collaborations teacher 5 / form_teacher 3 / student 4, discussion_insight 6.
3. Served by Rust in those runs: join, conference create, close, previews (44), resubmit (3), collaborations update (all of the specs' POSTs), insights. No fallbacks on these paths.
4. Negative control: disabling the Canvadocs link fails canvadoc parity 0/2 and assignments_submissions_student_spec:419 in rust mode. Reverted.

**Left**: none of the 15. Unverified: the `new_event_created` body (Rust hands deliveries to Rails).
**Shared changes**: `canvas_http.rs` (form POST), `page/error_pages.rs` + `rescue.rs` (one `error_form`). One-line hooks in `discussions/state.rs`, `submissions/previews.rs` and `files_and_comments.rs`.
**For other owners**: Rust's previews page has no breadcrumbs; Rails has them, with Canvadocs on or off. `error_pages`' anonymous AUT page omits the email field's `value=""`; Rails renders it. Kept, per the brief.
**Dependencies added**: none. **Slowed by**: 25–40 minute release builds at load ~45–55, Rails' per-process notification cache, and 3-way conflicts on `db/src/lib.rs`. Fix for the conflicts: base each request on HEAD and keep mod lines apart.
