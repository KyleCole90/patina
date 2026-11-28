# Wave 12: page-auth (slot 16)

Scope: `auth.rs`, `session.rs`, `routes/auth*`, the masquerade and session parts of `page/`.
~123 cp11 requests moved to Rust in 11 commits. Started 2026-11-27 15:30 UTC, ended 2026-11-28 13:30 UTC. Rust and script lines added: 3,176 (`git diff --stat` over the commits).

| Commit | What | cp11 moved |
|---|---|---:|
| 6958053fa4b | course 401 page sweeps an incoming flash | 17 (`unauthorized with flash`) |
| 19e8a50b153 | session masquerade; masquerade bar/alert, `X-Canvas-Real-User-Id`, ENV `fake_student`, RCE `masq_sub` | 34 (`masquerading` 18, `masquerade permission check` 16) |
| 6ef4b47d377 | `require_user` → `redirect_to_login` on `/`, `/grades`, `/courses` | 6 |
| 4d991e1b59f | tokens whose developer key requires scopes (`validate_scopes`) | 8 of 9 |
| 0517393e798 | terms page (+ ToS row creation), Canvas `redirect_to`'s `flash.keep`, act-as page (bare layout), anonymous course show → login | ~19 |
| 674fa249171 | logout confirm, oauth2 oob page, no LTI forwarding frame on `/login` | 4 |
| bf903e5c8e9 | MFA step of `successful_login` (also closed a gap: required MFA without a secret logged in) | 4 |
| 438e0249a92 | `Shell::load_anonymous`; 404 page for unknown `/login/:id`; course catalog; Commons notice; `require_registered_user`; deleted `as_user_id`; `Account.site_admin` creation | 10 |
| 5a5e70139d0 | restore course statistics student-view guard | 0 |
| 70d603a4802 | `initiate_session_from_token` (pages, sessionless launches); remember-me sessions render | 13 |
| 028bb2059cc | `/login/ldap`; new login page on the shared bare layout (its old ENV/head had drifted); `BROWSER_LIKE_ACCEPTS` | 4 |

Shared-layer changes (all backwards-compatible): `page/shell.rs` (`masquerade`, `acting_as`, `anonymous`, `load_anonymous`, `site_admin_id`), `page/layout.rs` + templates (masquerade bar, `bare.html`, forwarding frame rule, anonymous nav), `page/mod.rs` (`FlashSwept`, redirects keep the flash, terms and session_token hooks, `Page.bare`, `Req::from_parts`), `page/env.rs` (anonymous keys, `fake_student`), `session.rs`, `ctx.rs` (method/path for scopes). Small guards in courses/modules/k5/speedgrader/dashboard/profile files.

Gates: 16 HTTP-parity scripts in `rust/scripts/page-auth/` (all identical on the last build; allowed differences named in each script: pre-existing modules class whitespace, JSON-login body columns/peer IP, Rails' browser-check session keys). Gate 2 per target in rust mode: masquerade 247/248 (the 1 is cp11 rust-only `course_modules2_teacher[1:14:3]`), T2/T3 252/252, scoped 43/43, T6–T9 205/205 + 241/241, T10 28/28, MFA 55/55, T12 84/84, T13 170/170, T15 99/99 (one oauth flake, passes on rerun). Gate 4: removing the terms form's token failed `terms_of_use_spec.rb:136` (PUT 422), fixed by `csrf.protect`.

Blockers left (cp11 requests):
- `page without a login` public course pages (~10) and public discussion show (1): each owner's handler must adopt `Shell::load_anonymous` and anonymous course rights (courses, modules, assignments, files, quizzes, discussions).
- `login/canvas custom brand_config` (5): brand config rendering (layout CSS/variables), owned by theme editor/page-shell.
- `/login/otp` (4): Rails 500s sending the OTP over SMTP (external service). `/login/cas` (2): external CAS server. `SNS push notification endpoint creation` (3): AWS SNS.
- `scoped access tokens` refusal (1): Rails writes an `ErrorReport` (backtrace) — not reproducible.
- `remember_me SessionPersistenceToken` (1): needs bcrypt; no crate in the workspace (parent's call to add one).
- `login/canvas non-en locale` (1): no translation layer in the port.
- `masquerading` in `lti.rs`/`enrollments.rs` (4), `Account.site_admin creation` in `lti.rs` (3), `users#update session state` (1): other areas' code.

Known generic gap: Rails layouts write `session[:browser_key/browser_supported]` (flash_notices' browser check); no Rust page does.
