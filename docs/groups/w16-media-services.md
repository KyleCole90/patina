# w16 media-services (slot 4)

| Start UTC | End UTC | Rust added | Commits |
|---|---|---|---|
| 2026-12-01T04:45Z | 2026-12-01T14:10Z | crates +1428 / -24, scripts +495 | below |

**Ported** (cp15 requests moved, 86):
- `9826f48d22e` (61): `media_attachments_iframe/:id` (53) and `media_attachments/:id/info` (6): no Kaltura settings, so `ClientV3#initialize` raises `NoMethodError`. New `rescue.rs` renders `render_rescue_action` (500 page with the action's `@page_title`/`embedded`, XHR JSON, `last_error_id`) over slot 7's `api::error_report` row. Same commit: `canvadoc_sessions#create` (2) for the submitter while Canvadocs is off.
- `4c602ac95cc` kaltura_session (2) and `a2a543f6e89` media_download (1): the same raise, API JSON and rescue page.
- `2e0f141e0b2` recording_ready (3): skips `load_user`, then `nil[:secret_dec]` with no BBB plugin.
- `a3d03a3545a` lockdown browser (3): no plugin registers `:lockdown_browser`, so `require_lockdown_browser` is never true. Quiz-submission create now links `submission_id` as `update_assignment_submission` does (an existing gap).
- `d4cb9caccd0` adds the `tokio-rustls` dependency. `ec33bb87123` then adds `canvas_http.rs` (CanvasHttp.get in `timeout_protection`) and `bbb.rs`, for the conferences page (4) and the long-running create (1). `a03bd67338e` is its missing `collab_writes.rs`: collaborations create (3), where Rust's CSRF check gives slot 7's AUT answer, as Rails does. `ec33bb87123` alone doesn't compile; the stack's guard built the top.
- Shared: `eaaa04224f4` `Page.header_title` and the any-format `info` filter.

**Gates** (each on a rebased HEAD build)
1. Parity: media 21/21 (status, headers, ENV, DOM, JSON, ErrorReport row with `request_id`/`hash`/`hostname`/`pid` masked), recording_ready 4/4, canvadoc 6/6 (twins, launch_id masked), lockdown 5/5 (twins), BBB 3/3. Rust's BBB URLs and checksums equal Rails' `big blue button api call` log lines.
2. Check-suite ids, external and rust: services_api 5, submissions_api 403, wiki_pages_media 1, new_files 39, files_v2 54, assignments 118, conferences_api 16, quiz_submissions_api 46, quiz_submission_questions_api 33, big_blue_button_conference 17, conference 6, collaborations 4/5/3, groups_pages_student 60. All pass in both modes. External services_api failed once (`Invalid access token`, flake).
3. Served: info 4/4, iframe 49/49 (full wiki and rce runs), canvadoc 2/2, conferences index 37 and create 14, collaborations POST 3/3, quiz endpoints 95/95. Fallbacks left: join (1), calendar_event (1).
4. Negative control: dropping canvadoc's launch id fails parity 2/6 and `assignments_spec[1:1:30:3]`. Reverted.

**Left** (portable; not done)
- Conference `join` (1): Rails writes the attendee and asset access, then calls BBB `create`. The success path (XML, save, join URL) needs porting before Rust can serve it.
- Create `calendar_event` (1): a CalendarEvent save with its broadcast policy.
- Collaborations update (3): Google's token refresh answers 400. Rails raises `Google::Auth::AuthorizationError` with Google's body, so this needs a POST in `canvas_http.rs`.
- LLM summary (3) and insight (1): Bedrock/Cedar through the AWS credential chain. Turnitin resubmit (1): Submission save plus job. Previews canvadocs (2): `canvadoc_url` blob/hmac. Wimba long-running close (1).

**Dependencies added**: `tokio-rustls` (ring). **Shared changes**: `page/` header_title (own commit), `api::error_report` used, `rescue.rs`, `canvas_http.rs`.
**Overlap**: slot 7's `page/error_pages.rs` renders the same 500 page for whole-request raises. `rescue.rs` keeps action state; the form markup could share `error_form`.
**Slowed by**: 15 to 25 minute release builds, the commit queue, and two conflicts with slot 7's `error_report.rs`.
