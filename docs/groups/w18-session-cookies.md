# w18 session-cookies

Goal: Rust and Rails read and write the same encrypted session cookie, so
the session, cookie and flash sites stop falling back to Rails.

`Fallback(` sites in `rust/crates`: the commit removes 157 and adds 15
(-142), 7758 to 7616 on its base. Against the wave 18 start
(7e65e79fcae, 7803) the same work measured 7803 to 7676.
Commits: code 57a1a58d340, gate scripts 163ff82cc66.

## What changed

- The session key loads once at boot, the way `session_store.rb` provisions
  it. The secret comes from `CANVAS_SESSION_SECRET`. Outside test mode it
  falls back to `Setting.get("session_secret_key", SecureRandom.hex(64),
  set_if_nx: true)`, ported as `canvas_db::settings::get_or_set_nx`.
  `AppState::cookie_key` is now a `CookieKey`, not an `Option`, so the
  "missing cookie key" fallbacks are gone.
- Set-Cookie attributes match Rack's. `session::StoreOptions` holds the
  session store's domain, secure, same_site and expire_after. Outside test
  mode they come from Consul `session_store.yml` or
  `config/session_store.yml`, and `force_ssl` gives `secure` with
  `samesite=none`. `_normandy_session`, `log_session_id` and `_csrf_token`
  carry the same attributes Rails sends.
- Flash follows `FlashHash`. `SessionHash::from_ctx` reads the request's
  session. `with_flash` and `flash_redirect` store the flash the way
  Canvas's `redirect_to` keeps it (`flash.keep`) or a render discards it.
  The cookie is written only when the session changed, as the encrypted
  store does. The test-mode-only gates on flash redirects are removed.
- `session_sync` now commits a session cookie that a handler wrote, as
  Rails commits one session per request:
  - `session_id` goes first.
  - load_user's `user_id` comes before the action's own keys, at any
    status.
  - `discard_flash_if_xhr` applies, then a new flash goes last.
  - An unchanged session (compared as a Hash) is not written.
  - `session_sync::Filters` marks a halted `before_action` (no
    after_actions) or a rendered 4xx (after_actions ran).
- `log_session_id` names the id the cookie stores. `Ctx` carries the
  `RequestContext`, and `from_ctx` registers a new session's id.
- Sites ported:
  - collaborations and conferences: `require_collaborations_configured` and
    `require_config` (flash redirect to the context, locale from context)
  - users: `users#new` and `users#create` refusing self registration, and
    `teacher_activity` refusals
  - `users#oauth` (google_drive off)
  - sections: update flash, failed-save redirect and error type
  - eportfolios: category and entry missing-page redirects, the verifier
    session and the category JSON's `unfiled` folder
  - brand_configs: stored flash, unreadable session, a single
    `log_session_id`, `no-store`
  - login/canvas: `session_token` and `require_reacceptance_of_terms`
  - oidc: the `delegated_message` flash redirect (the stored-flash check)
  - the CSRF pad helper (`masked_csrf_token`) and the `InvalidAuthenticityToken`
    page in `page::serve`

## Gates

- Gate 1 (`rust/scripts/session-cookies/run.sh`, slot 5): 112/112
  identical after the fixes. Each case runs with a plain and a
  Rails-minted flash cookie, logged out and unauthorized where it applies.
  The script compares the decoded session, a full DB diff for writes, and
  the flash each server reads from the other's cookie (`ENV.notices`).
  Rust logins are also read by Rails. Not compared: `_csrf_token` (below).
  Rerun after rebasing onto 59c39419029: 112/112, and the six API spec
  files 153/153 in rust mode.
- Gate 2 (`both-modes.sh --only "external rust"`, slot 5): 20 files, 303
  check-suite examples, 0 failures in both modes:
  - API: collaborations, collaboration_json, conferences, eportfolios,
    sections, shared_brand_configs
  - selenium: collaborations x4, conference, course_sections,
    sections_teacher, theme_editor, eportfolios, eportfolios_content,
    login_logout, sign_in_page, people/users, dashboard
- Gate 3: 1350 requests during gate 2, all `served="rust"`, 0 proxied.
- Gate 4 (`gate4.sh`): with `with_flash` storing a redirect's flash as a
  render does (dropping the kept flash), gate 1 drops to 110/112, failing
  the two `teacher_activity ... +flash` cases. Reverted and rebuilt.

## Left, and why

- `api::serve` never sends load_user's `_csrf_token` cookie, and Rails
  sends it on every request. This is project-wide, so it is not changed
  here.
- `inbox::wants_json` and its copies read a browser-like `Accept`
  (`application/json, text/javascript, */*`) without XHR as JSON, and
  Rails reads it as HTML. Only `users#new` is fixed here. The rest is
  project-wide.
- `voided session with remember me` (login.rs, login_pages.rs): needs
  authlogic's `pseudonym_credentials` deletion header.
- `courses#show invitation with a stored flash`, dashboard
  `enrollment_uuid` / `session state` (cards.rs, page_views.rs) and the
  quizzes take POST preview: invitation and quiz session state, not the
  cookie format.
- `eportfolio category without a page` (eportfolios#show first category):
  the category's page, not the session.
- The two `Fallback("CSRF token")` sites in collab_update and conf_join are
  the mapping to the InvalidAuthenticityToken page, not fallbacks.
