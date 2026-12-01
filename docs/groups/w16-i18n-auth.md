# Wave 16: i18n-auth (slot 5)

Twelve commits move 19 cp15 proxied requests to Rust: every `external/specialized login provider` (CAS 2, `/login/otp` 4), `remember_me`, `SNS push` (3), `CSRF token`, `insufficient scopes`, `course locale` (3), `root account locale` (3) and the unregistered `test_ldap_connections`. The pseudonyms API now nests its 400s like Rails, and the web Add Login answers its own 400s. Gate scripts: `rust/scripts/i18n-auth/w16_diff.py <slot>` (G1), `w16_gate2.sh` (check-suite ids per file).

## Commits (cp15 requests)
- `bf60911a0d4` api: Rails-shaped ErrorReport rows (shared; also used by errors-random), `dbfd0b5f040` its `Accept: */*` Mime.
- `ecc2e60ae00` deps: tokio `net`/`time`, bcrypt (Cargo.lock left to the coordinator).
- `b8a0657008d` i18n catalogue (shared), `d50a454c7ed` `api::locale` settled locale and ICU collation (shared; `session.rs` `has_locale`).
- `192205241ee` page: AUT 422 page/JSON and the 500 exception page (shared `page/`, `api/mod.rs` hook) — `CSRF token` 1.
- `10a7eeb8018` auth: insufficient scopes 401 + ErrorReport — 1.
- `004bc5b4fac` auth: CAS 2, `/login/otp` 4, `remember_me` 1, SNS push 3, unregistered `test_ldap_connections` 1 — 11.
- `75b4b73ba6c` pseudonyms: nested 400s, Rails validation order, empty keys count, no `not_email` (an attr_accessor), Rails key order.
- `c2306c92221` courses: users JSON in a course locale with its collation — `course locale` 1.
- `d98baa2af2f` assignments: create/update in a course locale, translated default group — `course locale` 2.
- `da2ab10b569` sections: enrollments and section update under an account/root locale, update flash, sticky SIS fields — `root account locale` 3.
- `d45ddc2f71c` gate scripts.

## How the old blockers were ported
- **Outbound calls (rule 6).** CAS opens the TCP connection `validate_service_ticket` would; refused/unresolvable answers Rails' flash + `/login`, a reachable server goes to Rails before the single-use ticket is sent. OTP opens the SMTP connection `send_otp_via_sms_gateway!` makes (`outgoing_mail.yml`); refused writes the `Errno::ECONNREFUSED` ErrorReport and the 500 page (HTML) or `render_xhr_exception` JSON (the new login UI's fetch). LDAP test does `TCPSocket.open` with the same messages. SNS: `DeveloperKey.sns` is nil without `sns_creds`, so `NoMethodError` 500 + ErrorReport; when credentials may exist (credentials.yml.enc, vault.yml, `credentials.test.yml`), Rails answers. Config sections are read for `test` when `CANVAS_TEST_SERVER_MODE=1` (the Rust container inherits `RAILS_ENV=development`).
- **ErrorReport rows (rule 5).** Shared `api/error_report.rs` (bf60911a0d4, reused by errors-random): same columns and `data` keys in order. Masked: `backtrace` (empty in Rust), `data.hostname`, `pid`, the Mime object `hash`, and random `request_id`/`session_id`.
- **bcrypt (rule 8).** `SessionPersistenceToken` with Authlogic's `$2a$10$`; the cookie is `secure` (Authlogic default), so like Rails it is written only on HTTPS.
- **i18n (rule 9).** `i18n.rs` loads `config/locales/<l>.yml` with Canvas' fallback chain and i18nliner inferred keys. JSON whose success has no translated text answers when a source before the browser settles the locale (`api::locale::settled_locale`: no `browser_locale` write then); errors still fall back. Translated values written: the default assignment group name, the section update flash. Roster sorting uses the locale's ICU collation (`collation()`).

## Gates (final builds rebased on d637ac84d2c; sections again on 10a7eeb8018+)
- **G1** 140/140 identical (+11 after the XHR fixes): scope 3, SNS 4, users locale is/es/de 12, assignment create/update is/es 12, remember_me 12 (http+https, MFA), CAS 9, pseudonym errors 58, CSRF AUT 5, sections en-GB/es/en 18, LDAP 4, OTP 6. Refusals included (student/teacher, logged out, other user's channels). Allowed differences: layout whitespace in HTML, JSON object key order (sections web JSON was already unordered).
- **G2** check-suite ids, Rust vs Rails-only, slot 5: auth 34, sign_in_page 11, communication_channels 21, token_scoping 9, courses_api 427, assignments 118, course_sections 19, speedgrader_comment_library 4, pseudonyms_api 45, people/users 15, enrollments_api 221, sections_api 79, admin_authentication_providers 10: 0 failures in Rust. Rails-only failed speedgrader_comment_library 1. course_sections `[1:9]` failed once in Rust (the browser never sent the form), passed 2/2 on rerun in both modes. otp_page_spec (not in the suite) fails 4/4 in both modes (Rails answers 500).
- **G3** 0 fallbacks for any target reason in the final runs; `/login/otp` 4/4, CAS 2/2 (full auth_spec), section enrollments 40, users 62, logins 33, push 16, scoped files 28, AUT 422 by Rust.
- Sections re-gated after rebasing onto errors-random's role-not-found change (G1 18/18, G2 course_sections 19, enrollments_api 221, sections_api 79 with 0 failures); `role`/`role_id` keep the English path, since that 400 writes an ErrorReport first.
- **G4** forcing the root collation fails `courses_api_spec.rb:4389` (Icelandic sort). Reverted.

## Left
- HTML pages in another locale (3): `/profile/settings` in `es`, the section page under an `en-GB` root, `/login/canvas` under a `ca` root. They need the layout and page strings through the catalogue (`t_inferred` is there) plus the shell's locale ENV and moment/translation bundles.
- Student error answers under a course or account locale still fall back (error text is translated; not mapped string by string).

| Cost | |
|---|---|
| Wall clock | 2026-12-01 04:47 to 13:37 UTC |
| Rust lines | +1486 / -163 in crates, +434 gate scripts; deps tokio (net, time), bcrypt |
| Shared-layer changes | `api/error_report.rs`, `api/outgoing_mail.rs`, `api/locale.rs`, `api/mod.rs` (AUT hook), `i18n.rs`, `page/mod.rs` + `page/error_pages.rs`, `session.rs` (`has_locale`), `auth.rs`/`ctx.rs` (`ScopeRefused`); handlers owned by others: courses users, assignments create/update, sections update and enrollments (sticky SIS fields fix), db `courses_rows`, `assignments_store`, `enrollments_store`. |
| Slowed by | 20-30 min release builds under load (10), one rebase, ErrorReport/Psych details |
