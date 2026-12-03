# w16 lti-a

Slot 10, worktree `/scratch/wt/lti-a`. Log: `/scratch/wave16-leftovers/lti-a/LOG.md`.

## Count
`Fallback(` under `routes/lti`: **508 before (`c5f1a63fe3e`), 503 after (`5c7052860f8`)**. The check suite
reaches none of them: cp16's only LTI fallback, `accept_update`, had been ported already.

The count understates the change. Ported reasons: five OIDC error pages, the missing-cookie
retry and Launch Error screens, the redirect_uri check and its 400, and six find_tool redirects.
Splitting the authorize checks added narrower fallbacks, such as a user whose `lti_context_id`
Rails saves on read.

## What changed
- `df3beccf407` `GET /api/lti/authorize`:
  - A failed OIDC check sets `@oidc_error` as Rails does. Rust then renders the
    auto-submitting form that posts `error`, `error_description` and `state` to the tool.
    Errors covered: `invalid_request_object` (missing params, scope), `login_required`,
    `unauthorized_client` and `launch_no_longer_valid`.
  - A request without a user gets `missing_cookie_fix`, and with `retried=true` the
    401 Launch Error screen.
  - The route's default format is JSON, so the `borderless_lti` layout renders with
    `html_format = false`, which gives `ENV = {}`.
- `15c0d00c955`: Rails' redirect_uri check (Ruby `split("?")` and `CGI.parse`, with unit
  tests checked against Ruby) and its `{"status":"bad_request"}` 400.
- `5c7052860f8`: `find_tool` misses in `external_tools#show` and `#resource_selection`
  (6 sites). Rust writes `flash[:error]` into the session cookie, sets `_csrf_token`, and
  redirects to the course.
- Gate scripts: `rust/scripts/lti-a/` (`az.sh`, `common.sh nf`).

## Gates
- Gate 1, slot 10, both servers:
  - `az.sh`: 17/17 identical. Cases: teacher and student launches (the 500 and its
    ErrorReport), wrong hint, outsider, bad or missing scope, missing params, no state,
    unauthorized client, a consumed launch, logged out with and without retry, bad and
    query-form redirect URIs, and an HTML-escaped state.
  - Compared: status, body with whitespace collapsed (as page-parity does) and CSRF/JWT
    masked, Redis consumption, and the new ErrorReport row.
  - `nf`: 10/10, with a password login. Compared: status, Location, cookie names, and
    the flash shown on the next course page. Outsider (401) and logged-out cases
    included.
- Gate 2, check-suite ids, external and rust, 0 failures in both modes:
  - assignments_external_tool: 10.
  - asset_processor: 2.
  - context_modules_external_tools: 4.
  - quiz_lti: 2.
  - postmessage_listener: 1.
  - blueprint_external_tools: 1.
- Gate 4 (`/scratch/cargo/lti-a-neg`, the login_required description changed): az 13/17.
  Exactly the 4 login_required cases differ.
- write-safety `check.py`: 0.

## Left, and why
- About 500 sites. Most are one-off reasons, such as report and EULA launch edge cases,
  ims-lti model shapes, and NRPS or PNS validations.
- Infrastructure families: `missing encryption key` (15), `redis unavailable`/`setex` (12),
  and `no lti_iss`/`no jwt key`. Rails raises on these too, but gate 1 can't reach them
  without breaking the shared Redis or the config of both servers.
- authorize: a user whose `lti_context_id` is saved on read, a public course without a
  user, a configured signing key (RS256), and a nil `redirect_uri` (a Rails
  NoMethodError 500).
