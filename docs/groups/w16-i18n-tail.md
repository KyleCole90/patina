# Wave 16: i18n-tail (slot 5)

Pages in a locale other than English render in Rust: the shared shell infers the locale as `LocaleSelection#infer_locale` does and renders the layout, nav, tabs, `ENV` locale keys and locale scripts in it; a page renders in a locale once its handler puts its own strings through the catalogue (`Ctx::localized`), and any other page in a locale goes to Rails. All three cp15 requests move to Rust. One of them, profile_spec's "changes pronouns", was a pronouns fallback that shared the shell's locale reason; `/profile/settings` in `es` renders in Rust too. Gate script: `rust/scripts/i18n-tail/tail_diff.py <slot> [--rails-only|--base|--offline] [cases]`.

## Commits (cp15 requests)
- `541ecb39093` i18n: `locales.yml` meta keys (read with a parser that keeps a repeated key's last value, as Psych does; `YamlLoader` refuses the file), plurals, i18nliner's `\*` unescaping and wrappers, `⟦key⟧text⟦/⟧` runs for raw-literal pages.
- `1435e6a608a` page: the page locale, the layout in it, `Ctx::localized`, translated pronouns in the shell, and `auth.rs`'s exact void-session comparison with `AllowVoidedSession` (shared `page/`, `ctx.rs`, `auth.rs`, `api/locale.rs`, db `page_locale.rs`).
- `fd0ed42f004` sections: section page in a locale — `root locale, time zone or services` 1.
- `359964b51b1` auth: `/login/canvas` in a locale; login `new` actions start a fresh session for a void one — `login/canvas non-en locale` 1.
- `58f4131b84f` users: `/profile/settings` in a locale, pronouns translated — `user locale, time zone or pronouns` 1.
- `01bd54e25a4` api: student 401/403 translated under a course or settled locale (the 404 is untranslated in Rails too; other errors still go to Rails), and the `browser_locale` save, on the six actions that fell back.
- `bd39fb7093f` files: `file_session/clear` takes void sessions from `auth.rs`. `0d2d5c456e3` gate scripts.

## How the locale is found
Context from the path (`/courses/:id`, `/accounts/:id`, a group's context), then course locale, user (`not_fake_student_user`), session (Rails), account chain, root, browser (`infer_browser_locale` with aliases), `browser_locale`, `en`. It runs twice, as in Rails: the home crumb is a `before_action` before `get_context`, so its `I18n.t` runs the localizer without the context; that pass saves `browser_locale` and sets the crumb's text, even where the course's locale then wins (checked on Rails for a page and an API call). The API helpers (`course_locale_for`, `settled_locale`) run that pass too. Right-to-left locales stay with Rails. Before, the shell ignored course and sub-account locales.

## Gates (final build: HEAD f395e79d761 + these changes)
- **G1** 113/117 locale and auth requests identical: `/profile/settings` 14 and pronouns 10 in `es`, `en-GB`, `ca`, `is`, `de`, `en` and none (user and root locale); section pages 12 plus course locale, sub-account `is`, browser `es` and the crumb's `browser_locale` save on page and API; `/login/canvas` 6 plus browser `ca`/`fr-CA`/`ar`; student errors 48; void sessions 17. The 4 others are `voided_same_second` (Left). Allowed: whitespace; the session cookie's `SameSite=Lax` and Rails' anonymous login page writing a session cookie (both in HEAD).
- **English stays byte-identical**: `--base english_pages`, HEAD binary vs this one on 26 English pages, raw bodies with random tokens masked: 28/28. Rust-mode selenium sample, 10 check-suite files (303 examples): HEAD 299/303, this 303/303 on b4 and 299/303 on b7, the 4 failures passing on rerun with both binaries (load ~60).
- **G2** rust mode: profile 51, course_sections 19, cdn 1 (in-process: it stubs `Canvas::Cdn.config`), files_toggle 6, login_logout 10, sign_in_page 11 = 98/98; Rails-only 98/98. course_sections `:204` failed once on b5, 2/2 on rerun.
- **G3** during G2: 624 served by Rust, 0 proxied (`/profile/settings` 41, sections 25, `/login/canvas` 27, `/login` 12).
- **G4** `i18n::pronouns` returning the stored value fails profile_spec `:209`; reverted. Unit tests (`i18n`, `page::locale`, `auth`, `table_tests`, ...) 15/15.
- **After landing**, a build of HEAD `8f5eeebbb32`: G2 98/98 with 624 served by Rust and 0 proxied; G1 subset (profile `es`, pronouns `es`, sections `en-GB` and course locale with a browser, login `ca`, errors `de`, void sessions) 22/22.

## Left
- **A session refreshed in the logout's own second** stays valid outside the handlers that reset it, as before this wave; Rails voids it. With Rails' rule everywhere, files_toggle_spec `:85` fails: Rust serves logout → `/login` → `/login/canvas` → `/login` → `/login/canvas` within the logout's second (17:36:00.52-.78), so the spec's next request is void and redirects. Rails passes only because its login pages (~170 ms each) reach the next second first (`log/test.log` 15:24:38-39). The window also keeps alive a session another tab refreshed in that second. A spec that relies on Rails being slow: Kyle decides.
- Section dates in a locale (`friendly_datetime` formats), access tokens on the settings page in a locale, and other pages until their handler sets `Ctx::localized`.
- Seen in HEAD, not changed: Rails' fresh course home lists the "course files" folder, Rust's doesn't; the users profile API's `known_user_json` returns stored pronouns.

| Cost | |
|---|---|
| Wall clock | 2026-12-01 13:39 to 23:07 UTC |
| Rust lines | +1483 / -416 in crates, +403 gate script; no new dependencies |
| Shared-layer changes | `i18n.rs`, `page/` (shell, layout, env, nav, templates, `locale.rs`), `ctx.rs`, `auth.rs`, `api/locale.rs`, db `page_locale.rs`; others' handlers: sections page, profile settings, login pages, file_session, the six `untranslated` callers |
| Slowed by | 7 release builds at 25-40 min under load, two rebases, locales.yml's duplicate keys, the logout timing race |
