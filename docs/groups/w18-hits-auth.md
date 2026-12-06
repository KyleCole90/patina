# w18 hits-auth

Non-LTI reasons that real traffic hits (`rust/docs/triage/proxied-hits.tsv`),
in hit order. Slot 3.

## Changes

| SHA | What |
|-----|------|
| c08f7762c51 | shared: `error_report::capture` + `insert_captured` (ErrorReport.log_exception rows); `RequestContext::forget_session_id` |
| 2d027927c68 | OIDC: `GET /login/openid_connect[/:id]` and `GET`/`POST /login/oauth2/callback` in Rust (state JWT, nonce, return_to, validation flashes, token connection failures with their ErrorReport). Login redirects now send Rails' `no-store`, `Pragma`, masked `_csrf_token`, and no `log_session_id` when no session is written; `auth_discovery_url` redirects; a query `?id=` picks the provider. Gate scripts in `rust/scripts/hits-auth/` |
| 6f89242fc19 | section and student enrollment paces (`/api/v1/courses/:id/sections/:id/pace[s]`, `/student_enrollments/:id/pace[s]`): show, create, update, delete |
| 2f5c1f065dc | `teacher_activity` for teachers whose visible enrollments all limit privileges to their sections |

`Fallback(` sites, net over my four commits: +77 (oidc +51 -2, pace +30
-1, teacher_activity +1 -2). Branch total at my base 7e65e79fcae: 7813
(7803 at wave start). The count rises because routes that used to be
proxied whole (unregistered: OIDC login, OIDC callback, section and
student enrollment paces) are now served in Rust, with guards for the
shapes not ported. Per file at my base → after my last commit:
login.rs 39 → 36, oidc.rs 0 → 40, context_paces.rs 0 → 28, writes.rs
31 → 31, users/pages.rs 37 → 38. These include other workers' later edits.

## Gates

- Gate 1 (`rust/scripts/hits-auth/run.sh <set> <seed>`, slot 3, HTTP + full
  DB diff, anonymous, unauthorized and logged-in cases): oidc 47/47, disc
  17/17, pace 44/44, ta 25/25 identical. The OIDC provider is a local fake;
  the token endpoint is never reached (connection failures only). One case
  ("callback no such host") depends on the containers' resolvers: the Rails
  container sometimes answers EAI_AGAIN where the Rust binary gets
  EAI_NONAME, so the error report's message can differ.
- Gate 2 (rust mode, failures compared with the Rails-only run):
  openid_connect_controller 28/34 fail in both modes (the spec stubs the
  provider in-process, which a separate server can't see); section_paces
  3, student_enrollment_paces 2, users_controller 2, login_spec 8 fail in
  both modes. No failure is new in Rust mode.
- Gate 3: build4 served 45 of my routes' spec requests in Rust, 9 proxied
  (the guarded shapes).
- Gate 4: mutating the pace missing-param message failed exactly the two
  gate-1 cases that reach it.
- Pace was rebased onto 6a8d5e8d686 (the shared `params.require`), then
  gate 1 (44/44) and the pace specs (no new failures) were rerun.

## Left, and why

- `POST /api/respondus/soap` (28 hits): needs an XML parser, the
  Marshal/MessageVerifier session contexts, authlogic validation, and
  byte-exact soap4r output.
- item_redirect for locked content (10): needs a full `locked_for?` /
  module prerequisite evaluation port.
- `openid_configuration` (9): LTI dynamic registration with
  VariableExpander keys (LTI area).
- `submissions.json` zip (12): params-pages owns `.json` formats.
- "JSON body isn't an object": lti-gates owns it.
- anonymous wiki pages and the public syllabus: anonymous page rendering.
- SNS delete: an external service.
- `POST /login/:id`, `session_token`: 1 hit each.
- OIDC: the token exchange itself (a reachable token endpoint), discovery
  for a non-absolute or delegated-message URL, and `target_link_uri`
  shapes stay in Rails.
- pace create with `!should_publish` on a new pace, items that keep their
  module item on update, and StudentView rows in a section's count fall
  back.
