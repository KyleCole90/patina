# Wave 8: courses (slot 9)

One target: `courses#settings react course navigation` (86 proxied
requests at cp7). The `course_settings_navigation_react` flag is
`allowed_on` in CI, so this fallback covered most settings-page GETs.

## What the fallback hid (all fixed)
1. No `authenticity_token` in any settings form when forgery protection
   is on. `masked_csrf_input` used `Csrf.checked`, which is false on
   every GET. The React nav save then got a 422. Fix: new
   `Csrf.protect` field in `ctx.rs` (forgery on), its own commit.
2. `self_enrollment_allowed` read `open_registration`; ported
   `Account#self_enrollment_allowed?` (nearest non-blank
   `self_enrollment`, `manually_created` needs no SIS id).
3. `courses#update_nav` saved only `id`/`hidden`; Rails keeps the whole
   tab hash the React form posts. Rust now hands those to Rails
   (`update_nav full tab hash`); the classic form is still Rust.

## Commits
b906e588dc8 (ctx.rs, shared, +3 lines), 34460288b9a (settings_html.rs,
writes.rs, w8-settings scripts).

## Gates (worktree at 23510ea0fe4 plus this work)
1. HTTP parity, `rust/scripts/courses/w8-settings/http_diff.sh`: 12 of
   12 identical (status, headers, ENV, DOM, script/CSS bundle list,
   token count), with the React nav flag on. Cases: teacher, admin, TA,
   student/observer/outsider (401), logged out (302), unpublished,
   dated course, 404.
2. course_settings_spec, 54 check-suite ids, external and rust: the
   machine was loaded and both modes flaked (`fixDialogButtons is not a
   function` race, 1:1, 1:12:2 in both). Every rust-only failure passed
   alone twice: 1:5:5, 1:5:9, 1:2:4, 1:6:7:2. 1:6:6 (React nav save)
   failed in rust before fixes 1 and 3, passes after.
3. Served during the last gate 2 run: GET settings 42 rust, 13 proxy
   (k5 course 7, masquerading 3, self_enrollment 2, csp 1, ...).
4. Negative control: with fix 1 reverted, 1:6:6 fails (update_nav 422).

## Not fixed, for other owners
`csrf.checked` is used the same wrong way for form tokens in
`routes/enrollments/terms.rs:1110`, `sections.rs:1242` and
`courses/home_html.rs:1066` (page-k5 had that file open; I left it).
They should use `csrf.protect`.

## Remaining (cp7)
courses#show non-empty classic modules (93: needs the modules group's
index renderer made reusable), courses#create (36), update complex
field (26), show stream/tools (25), the rest in fallbacks-by-area.tsv.

## Security
No widening: settings still requires `read_as_admin` first; the new
update_nav check only sends more requests to Rails.
