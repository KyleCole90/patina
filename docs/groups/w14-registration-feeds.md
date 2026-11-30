# Wave 14: registration-feeds (slot 13)

Start `2026-11-30T08:55Z`, end `2026-11-30T14:21Z`. All routes live in a new `routes/registration.rs` (+ `registration/{public,feeds,plugins,media}.rs`) and db files `registration_rows.rs`, `public_feeds_rows.rs`. Gate 1 = `rust/scripts/registration-feeds/side.sh <reg|misc|feed|plugin|media>` (fresh setup per side; status, content type, cookies, body, and DB rows where the action writes). Gate 2 = check-suite ids of each spec file, external vs rust, slot 13. Final gates ran on builds rebased onto HEAD (`38415ff4c86` for commit 3, `66cf5c4b056` for commit 4).

Commits (cp13 proxied requests moved):
- `02b01d3a1b5` `communication_channels#confirm` (`/register/:nonce`, 9: 5 GET, 4 POST) for a logged-out creation_pending user: the form (time zones, subscribe box, terms), password/terms errors (400 JSON), and the register write (user, pseudonym with two logins counted, channel confirm, a new unconfirmed channel when the login is another email, account association, `SessionPersistenceToken`, `update_root_account_ids` job) plus the session login. g1 reg 12/12 with terms on and off (DB rows equal); g2 communication_channels_spec 8/8 both modes; g3 9/9 Rust.
- `e207a75a223` (shared, backwards compatible) `conditional.rs`: a `StaticFile` response extension skips the ETag layer, as `ActionDispatch::Static` answers before `Rack::ETag`.
- `88698c10b3a` `graphql#graphiql` (1), `public/simple_response.json` (2, with the file's Last-Modified), `announcements#public_feed` Atom for `enrollment_` codes (1, `visible_for?` with lock/unlock dates, author or admin), `plugins#show` for canvadocs in the Site Admin shell (1). g1 misc 6/6, feed 8/8, plugin 6/6; g2 graphiql 1/1, quizzes_one_question_at_a_time 16/16, announcements_index_v2 20/20, canvadoc 1/1, all in both modes; g3 graphiql, feed and plugin requests Rust (simple_response is only requested after an AJAX error, none in g2; 4/4 Rust in g1).
- `d4246417e01` `media_objects#create_media_object` (1) for a new object in the caller's own user context (folder, pending attachment, object, `retrieve_details_ensure_codecs` job). g1 media 4/4 (DB rows equal); g2 media_objects_controller_api_spec 2/2 both modes; g3 the spec's POST Rust.

Gate 4: dropping the login cookie from the register POST failed `communication_channels_spec:26` and `:66` (`expect_logout_link_present`); the other 6 passed. Reverted.

Allowed diffs, normalized in the scripts: setup ids, uuids, codes and timestamps; Rails' `log_session_id` and `_normandy_session` for a cookie-less GET (w12); the media attachment namespace is checked as `account_<domain root>` instead of compared.

Left, with reasons:
- `confirmations/:id/re_send/:id` (2): both spec examples create the "Confirm ... Communication Channel" notification first and read `Message` subject/body. Needs the notification writer (not started, see w14-discussions-notifications). Without a notification it is portable.
- `courses/:id/search` (2): `SmartSearch.smart_search_available?` needs a Bedrock client; the spec enables the feature, so the answer depends on the server's AWS config (external service).
- `login/saml` POST (1): auth_spec stubs `SAML2` objects inside Rails; the real path validates a signed SAML response.
- `/some/image` (2): not a Canvas route (an RCE test image with a relative src); Rails' catch-all 404. Rust would have to own every unmatched path.
- Narrowed: `/register` for a registered user, an enrollment invitation or merge candidates; an existing media object (Rails reorders the JSON keys of a changed record); other plugins' settings pages; feeds other than `enrollment_*.atom`.

Note: I used `git stash` in my worktree twice before the coordinator's rule; I checked each entry was mine before popping or dropping it, and only my own entry is gone.

| Cost | |
|---|---|
| Wall clock | 2026-11-30 08:55 to 14:21 UTC |
| Ruby covered | ~1,590 lines (communication_channels, plugins and media_objects controllers, confirm and plugin views, AtomFeedHelper) |
| Rust lines | crates +1193 / -3 over 4 commits, gate scripts +408; 0 new deps |
| Shared changes | `e207a75a223` (`conditional.rs`) |
| Slowed by | 20-60 min release builds at load 15-45, one killed by the 30 min background limit; a stash-based rebase that half-applied |
