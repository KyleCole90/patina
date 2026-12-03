# w16 users-a: rust/crates/web/src/routes/users

`git grep -c 'Fallback(' -- rust/crates/web/src/routes/users`: 496 before, 455 after (41 sites).

## Commits

- 9f590547749 web: 401 page with an @unauthorized_message
  - `groups_collab::pages::render_unauthorized_message` draws `shared/unauthorized` with a message.
  - `ENV.current_user.fake_student` is set for every Student View user, as `User#fake_student?` does.
- 423a92d1e93 users: port 41 refusals instead of proxying
  - `reject_student_view_student` (13 sites), checked in Rails' before_action order:
    - API routes return a 403 JSON.
    - Web JSON routes use `modules::web_unauthorized`.
    - HTML routes render the 401 page with the Student View message (`users::reject_student_view_page`).
  - `require_password_session` on profile settings/show (`users::password_session_redirect`): flash warning, return_to, 302 to /login.
  - `require_registered_user` JSON 401 (`users::registration_incomplete`).
  - Notification frequency: 422 with blank/inclusion errors. `update_all` saves in order.
  - `enrollment_type`: 400s, using a port of ActiveSupport `camelize` (unit tested).
  - users#show and teacher_activity: 401 pages.
  - teacher_activity students follow Rails' exact enrollment SQL order.
  - Account users `include_deleted_users` with `search_term`: Rails' SQL, giving the same PG error and 500.
  - Pairing code generation retries until the code is unique.
  - Dead sites deleted:
    - "no encryption key" (6): the server refuses to boot without one.
    - Duplicated "database error" maps (6).
    - custom_data encoding (2).
    - Self-observation (3): unreachable in Rails. `common_root_accounts_for` counts distinct users, so observer == student always yields no root accounts.
- 0a2d917ccce scripts: users-a gate 1 cases (`rust/scripts/users-a`, sets student_view, remember_me, misc)

## Gates

- **Gate 1** (slot 9, both servers, HTTP and DB rows):
  - student_view 74/80, remember_me 6/9, misc 54/56.
  - Every remaining diff is a pre-existing, untouched path:
    - Profile page locale `</select>` whitespace and user `updated_at`.
    - qr_mobile_login and masquerade JSON for s1.
    - users#show Casablanca offset.
    - unreg settings, where Rails differs from itself.
- **Gate 2** (external and rust, release build): 0 failures in both modes on all 9 API spec files and all 9 selenium spec files that hit these controllers.
  - A first run on a debug build died on the known debug-only stack overflow on course pages.
- **Gate 4** (own target `/scratch/cargo/users-a-neg`): mutating `invalid_frequency`'s error_code turns 4 misc cases into DIFFs.

## Left and why

- Most of the 455 are one-off reasons (each count is 3 or fewer), so no family is large enough to share code.
  - Biggest: users#create root, non-API bearer token, invalid custom_data jsonb, include_deleted_users edge cases (PG error classes outside the mapped set).
- The 2 "student view user" guards in `profile_settings` render helpers are now unreachable, because the routes reject fake students first. They are left as defense.
- "observees create pairing_code admin unauthorized": Rails destroys the code before the admin check, and that write ordering needs care under the write-safety rules.
