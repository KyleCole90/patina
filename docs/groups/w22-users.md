# Wave 22: users and profile

Area: `routes/users.rs`, `routes/users/*.rs`, `routes/profile.rs`.

## Counts

| Metric | Before (`e132e0b48a8`) | After | Delta |
| --- | ---: | ---: | ---: |
| `Fallback(` in the area | 193 | 168 | -25 |
| cp21 proxied hits in the area | 0 | 0 | 0 |
| Unregistered routes in the area | 0 | 0 | 0 |

The one cp21 proxied hit near the area (`course state or root` on
`/courses/:id/users/:id`) is `context#roster_user` in `page/context.rs`,
which the courses area owns.

## Commits

1. `35b410833b2`: shared pieces.
   - `Fallback::REGISTRATION_INCOMPLETE`: `require_registered_user`'s
     HTML page (`shared/registration_incomplete`, 401), rendered by
     `page::error_pages`.
   - `Fallback::RECORD_INVALID`: the 422 page for a bare
     `raise ActiveRecord::RecordInvalid`.
   - `login_redirect::halted_before_cache_buster`: a response a
     before_action rendered keeps Rails' default `no-cache` and no Pragma.
   - `redirect_to_login` answers JSON when the request's format is JSON
     (a `.json` path or a negotiated `Accept`), not only for an XHR.
   - The 500 page of a JSON-format request keeps `application/json`, as
     Rails does.
   - `session_cookie::clean_return_to` is now an exact port of
     `AuthenticationMethods#clean_return_to`: another host's URL keeps
     its path on this origin (it was rejected before), and anything
     `URI.parse` refuses is nil.
   - `serializers::user::last_name_first` and `name_parts_with_prior`:
     `User.last_name_first` with the prior surname. `sortable_name`
     uses it.
   - `View::user_json_is_admin_account` is public.
   - `dashboard::page_views::render_account_notifications_in`: account
     notifications in the viewer's locale.
2. `d3f7274f883`: users and profile.
   - User lists: full ports of `UserList` (`users/user_list_v1.rs`) and
     `UserListV2` (`users/user_list.rs`):
     - parsing;
     - the open, closed and preferred modes;
     - non-unique logins, SMS lookup (and its `NameError`), unconfirmed
       channels;
     - trusted site-admin logins ordered by ICU collation.
   - Ids follow Rails' finders: `api_find` (SIS ids, uuids, `self`),
     `find`, and `where(id:)`, per action (`users.rs` helpers).
   - `EmailAddressValidator.valid?` (`users::email_address_valid`). It
     matched Mail 2.9 on a 42k-string corpus. Quotes, comments, domain
     literals and non-ASCII still go to Rails. Used by `users#create`,
     `users#update` and `users#invite_users`.
   - `users#update`: `override_sis_stickiness`, and a multi-word prior
     surname (`last_name_first`).
   - Remember-me password redirects (`require_password_session`) store
     `return_to` as Rails does: a GET's fullpath, else the Referer.
     Covers `profile#communication`, `profile#update` and `masquerade`.
   - Localized past announcements, and the remaining YAML preference
     values on `profile#communication`.
   - Observers and observees index: the root account is the
     `user_json` context, so admins get login and SIS fields.
   - `invite_users` and `user_lists` run `cache_buster`.

## Gates

- Gate 1 (`rust/scripts/users-w22`, casesets `a`, `ul`, `ulopen`):
  - The user-list and other response bodies all match Rails.
  - One header difference remains: Rails writes `_normandy_session` on
    JSON answers from non-API paths under the test-login header. The
    shared session layer leaves that out on purpose (`ctx.rs`, `store`),
    and a HEAD build shows the same difference.
- Gate 2: 32 check-suite files hit the changed actions. Rust mode had
  2 failures, and both passed on a rerun in both modes:
  - `users_api_spec.rb:1565` is flaky.
  - The `context_modules_teacher_spec` failure came from a concurrent run
    on the same DB.
  - So there are 0 failures that happen only under Rust.
- Gate 4: the email validator mutation (`bad@ex.` accepted) breaks
  gate 1 case `api update email bad@ex.`.
- Unit tests: user-list parsing, the email validator, `clean_return_to`,
  and `last_name_first`.

## Left, and why

- Order-dependent answers Rails leaves to Postgres stay in Rails:
  - `user_list v2 one user in several rows` (`rows.uniq!` on an
    unordered pluck);
  - `messages#index created_at ties`;
  - `teacher_activity submitted_at ties`;
  - `account users sis sort ties`.
- `user_lists v2 search_type ParameterError`: Rails renders its error
  page at 400. The shared rescue only renders 500.
- `profile#show bio with links` (2) and `profile#settings marked text`
  (2) need `HtmlTextHelper#format_message`'s URL extraction
  (`Twitter::TwitterText::Extractor`). That is a shared helper, also
  wanted by `outcomes_rubrics/rubrics_writes.rs`.
- `profile#show non-default locale` (2): the profile form's strings
  aren't localized yet.
- `student view user` (2): reachable only from `courses/roster_user.rs`
  (courses area). `profile#show` itself rejects student view.
- Deep model ports, each its own job:
  - `users#merge` / `users#split` (17);
  - `users#create` side effects (21);
  - observer linking (`observees create`/`destroy`, linked enrollments,
    alerts; 24);
  - `confirmations#re_send` message templates (8).
- `users#update session state` and `users#create session state`: page
  state in the session that the shared session layer doesn't model.
- `teacher_activity referer` (2): an empty `Referer` goes through the
  shared `redirect::back_or`.
- The `Fallback` count also holds unreachable guards: `random token`,
  `message without user`, and `user vanished`.
