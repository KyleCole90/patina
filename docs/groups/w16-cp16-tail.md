# Wave 16: cp16-tail (slot 10)

Takes the cp16 proxied tail (18 requests, 9 reasons) to Rust. Gate scripts live in
`rust/scripts/cp16-tail/`: `pages.py <slot> [--rails-only] case...` (HTML/JSON twins with
a Rails self-diff), `run_gate.sh NAME` (`NAME_setup.rb` / `NAME.py` / `NAME_rows.sh`
twins: `idu`, `sns`, `tp`), and `udt/run.sh udt_unpub` (GraphQL twins + `verify.rb`).

## Results per reason

| reason (cp16 count) | commit | gate 1 | gate 2 (external / rust) |
|---|---|---|---|
| account users include_deleted_users (1) | `481423c44a7` | `run_gate.sh idu` 4/4, ErrorReport rows a=b | users_api_spec 304/12F/18P both, same list |
| 404 error page on POST rubric_associations (2) | `4d1bccb9aec` | `rubric_assoc_404` 4/4 | discussions_reply_attachment_spec 9/9 both |
| confirm while logged in (1) | `fb6c6fd8471` | `confirm_*` 3/3 incl. channel + policy rows | communication_channels_spec 8/10 (2 ext-only flakes) / 10/10 |
| SNS push endpoint creation (3) | `71ccbe7afc1` | `run_gate.sh sns` 4/4, rows a=b | communication_channels_api_spec 25/3F both, same list |
| submissions#show plagiarism (1) | `2cc454ea1d0` | `plag_vericite` 5/5 | assignments_peer_reviews_spec 30/30 both |
| graphql UpdateDiscussionTopic unpublished (1) | `a8b997573b9` | `udt_unpub` 5/5 + STATE_OK | discussions_edit_page_spec 70/70 both |
| page in a locale, assignments new/edit/show (4) | `92f8f22438d` | `asg_locale_en`/`_is` 10/10 | assignments_spec 122/3F / 122/2F (ext-only :1415) |
| unregistered POST inline_view (3) | `eee1512cca3` | `inline_view` 5/5 (incl. 2 without a `_csrf_token` cookie) | speedgrader_teacher_submission_spec 22/22, speedgrader_spec 67/67 both |
| accept_update ToolProxyService (2) | `48671372fee` | `run_gate.sh tp` 5/5, rows a=b (84 lines) | tool_proxy_api_spec 14/4F both, same list; all tool_proxies requests rust |

Gate 4 (own target dir `/scratch/cargo/w16-cp16-tail-neg`): dropping libpq's `LINE n:`
context from the include_deleted_users ErrorReport made `run_gate.sh idu` report
`DB rows a != b`; the tree, binary and target dir were removed.

## Notes per reason

- **include_deleted_users**: the test schema lacks `users.delete_me_frd`, so Rails 500s.
  The port issues Rails' exact count SQL and, when Postgres rejects it, raises the same
  `ActiveRecord::StatementInvalid` with libpq's message (`users/pg_error.rs` reproduces
  `reportErrorPosition`). Other filters (search_term, sort, ...) still proxy.
- **rubric 404**: XHR/text requests get `render_xhr_exception`'s JSON 404 and
  `last_error_id = nil`; a logged-out request gets `authorized_action`'s 401 first.
- **confirm while logged in**: owner, registered user, email channel, English, no
  enrollments/admin roles, no `return_to`; anything else falls back before the write.
- **SNS**: `auth/sns.rs` makes the SigV4 `CreatePlatformEndpoint` Query call Rails'
  `Aws::SNS::Client` makes. The test env has no `sns_creds`, so both sides take the
  NoMethodError 500 path and the outbound request itself could not be compared;
  encrypted credentials or an HTTP Vault fall back.
- **plagiarism**: VeriCite old-icon score only; Turnitin, the plugin lookup, new icons
  and timed visibility fall back. `peer_reviews_assign_at` is the
  `peer_reviews_due_at` column (a first build's query failed and proxied; gate 1 vs
  served.py caught it).
- **UpdateDiscussionTopic**: an unpublished topic edited with `published` false/absent
  stays unpublished and isn't streamed. Publishing, files and announcements fall back;
  a student author can't update an unpublished topic in Rails either
  (`available_for?`), and that refusal still proxies.
- **locale**: new/edit through `t`/`label`/`t_html` template functions; show's classic
  teacher view too. Student views, the submit form, dated overrides and an active rubric
  still fall back outside English.
- **inline_view**: the doc preview's ping without a CSRF token; renders the AUT 422 page
  through `page::serve_error_page`. A request with a valid token (the real ping) falls back.
- **accept_update**: `lti/ims_services/ims_model.rs` ports the ims-lti models used by a
  tool proxy (`from_json`/`as_json`) and both validators; writes run in one transaction,
  then `CanvasHttp.put(ack_url)`: 200 commits, anything else rolls back (424), a raise
  rolls back and reports it (500 + ErrorReport). The 200 path is unit-tested only: no
  acknowledgement host the test servers may reach answers 200 (private IPs are
  CanvasHttp-blocked). Open question: `tcp_show_action` adds
  `ToolProxyReregistrationRequest` under `lti2_rereg`, Rails' creator adds
  `ToolProxyUpdateRequest`.
