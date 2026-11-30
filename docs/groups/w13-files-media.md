# w13 files-media (slot 7)

| Start UTC | End UTC | Rust added (crates) | Commits |
|---|---|---|---|
| 2026-11-29T17:20Z | 2026-11-29T21:50Z | +870 / -47 | `39cc51d0eaf` (shared `page::json_env`), `db0f16f3658` |

**Ported** (about 35 cp12 requests): `services_api#rce_config` (no context or `course_id`, session or token) and the logged-out `kaltura_session` 401; user `/files/folder/*` and `/files/search`; `files#show_relative` for course and user files; the safe files domain redirect (`safe_domain_file_url` with an `sf_verifier` JWT) from downloads and from `files#show` HTML for inline content; `sf_verifier` requests; blueprint `master_course_api_restriction_data` in file JSON (master and child) and the child course's locked folder ids. Moved: `safer files domain redirect` 8, `safe files verifier` 1, `course%20files/...` 6, `/files/:id/download?sf_verifier` 2, blueprint 6 + 5, `/files/folder/courses_*` 3, `rce_config` and `kaltura_session` 401s.

Key fact: the test cache is a `:null_store`, so `AccessVerifier.validate` raises `JtiReused` for every verifier with a `jti` (`safe_files_jti` is on) and Rails ignores it. Rust does the same in test mode. It falls back for expired tokens, tokens without a `jti`, and tokens it can't verify.

**Gates** (final build: HEAD `ae610c624dc` plus these changes)
1. HTTP parity (`rust/scripts/files-media/run.sh`): svc 11/11 (with token auth), uf 10/10, sf 22/22, bp 12/12. Redirects are compared with the `sf_verifier` claims decoded and `jti`/`exp` dropped, because they are random or time-based.
2. Check suite, Rust mode: services_api 5/5 (external 5/5), files_show 2/2, context_modules_progressions 21/21, submissions_api 403/403, speedgrader_teacher_submission 22/22, files_controller_api 144/144, blueprint_files 8/8, folders_controller_api 132/132, new_files 39/39, files_v2 54/54, speedgrader 67/67 (external 67/67), user_content_post_processing 12/12. Flaky on one run, then passing on rerun: files_v2 sort-by-size 1, speedgrader rubric 2, user_content :144 1 (a stale Chrome frame, then 2/2).
3. Served (b4 run, 11 files): no `safer files domain`, `sf_verifier` or blueprint fallbacks were left. Top remaining fallbacks were `submission_comment media_comment` 3 and `files#show HTML inline content` 2.
4. Negative control: with the child folder lock disabled, blueprint_files_spec:67 fails. Reverted.

**Left**
- Blockers: `media_attachments_iframe` (54) and `media_attachments/:id/info` (6): Rails answers 500 because there is no Kaltura client. Logged-in `kaltura_session` (2): Kaltura. `inline_view` POST 422 (4): the CSRF error page writes an `ErrorReport` row and prints its id.
- Not done (no blocker): user `files#show` HTML (`/users/:id/files/:id`, 6), the inline-content show page after `fd_cookie_set` (2), `file_session/clear` (3, session write; two spec cases are 302 for an unknown reason), and the eportfolio HTML and `file_preview` templates.
- rce_config in the spec still falls back on `editor_button markdown description` in page-shell's `page/rce.rs`.
- The `folders_and_files` and folder show endpoints don't add the child-course lock data. That gap already existed before this wave.

**Shared-layer change**: `page::json_env` in `page/layout.rs` (additive, its own commit). `file_store::set_cache_header` was split out of `send_local_file`, and its Cache-Control is now `max-age=86400, private`, which is what Rails sends.

## Pass 2 (2026-11-29T22:20Z to 2026-11-30T00:30Z)

**Commits**
- `4efc460a48c`: `eportfolio_categories#show` and `eportfolio_entries#show`, the named category and page views. In Rails only `eportfolios#show` sets `@owner_view` and the deprecation notice, and the entries controller turns off new math handling. Moved the 5 cp12 `eportfolio HTML page` requests.
- `63a24a7660e`: `files#show` HTML for a user's own files (`/users/:id/files/:id`), keeping `?verifier` in its links, plus the safe-domain redirect for the owner's inline content. Also the inline-content show page after `fd_cookie_set`: its iframe points at the files domain, and the verifier there is the one Rails ignores in test (a `jti` with a null cache). Also the `unauthorized_to_login` redirect for logged-out course files pages, private or without the files right. Moved the 6 `users/:id/files/:id` requests, except those without a login or from another user, and the 2 `files#show HTML inline content` requests.

**Gates** (final build: HEAD `64c0271391d` plus these changes)
1. Parity: user show 11/11, course inline 3/3, logged-out course files 5/5, `rust/scripts/anon/http_diff.sh` 26/26, eportfolio show and named pages 18/18, safe files 22/22 again. `page_diff.py` now compares an `sf_verifier`'s claims without its `jti` and `exp`.
2. Rust mode: eportfolios 16/16, eportfolios_content 5/5, files_show 2/2, user_content_post_processing 12/12, speedgrader_teacher_submission 22/22, files_v2 54/54, new_files 39/39, context_modules_progressions 21/21. In one batch, user_content_post_processing hit the stale Chrome frame failure from pass 1 (7 failures). Run alone, it passed 12/12 twice.
3. Served in that run, on the touched routes: 207 Rust, 11 proxy. The proxied ones: `submissions/show_preview HTML template` 2, `non-HTML format` 2, and 1 each of `submission_json serializer`, `files#show HTML special param`, `files#show HTML iframe sandbox off`, `eportfolio page section HTML`, `eportfolio category without a page` and `ContentZipper delayed job`.

**Still left**
- `file_session/clear` (3): logged in, it rewrites the session and returns `ok`. The 302s that two specs got didn't reproduce on slot 7 (the spec run didn't request the path), so I left it to Rails rather than guess.
- The `file_preview` no_preview and media templates (2): they render the bare `layouts/head` and `layouts/foot` partials with no application layout, which `page/` doesn't provide. That needs page-shell work.
- Eportfolio `submissions/show_preview` (2), `ContentZipper` export (1), and the eportfolio POST forms. Another user's file page (it needs the context's `current_context` rules).
