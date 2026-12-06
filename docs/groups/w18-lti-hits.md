# w18 lti-hits: the LTI reasons real traffic hits

Slot 2. Scope: the LTI `Fallback` reasons in `rust/docs/triage/proxied-hits.tsv`
outside `lti/gates.rs` and the `lti_apps` registrations list (lti-gates),
then the `lti*` helper patterns from `helpers-misc.tsv`.

## What changed

| Commit | What |
|---|---|
| cc01f4ad462 | `roxmltree` in `canvas-web` (Cargo.lock left to the coordinator) |
| 4aaaa648d25 | `api::error_report::log_captured`: `Canvas::Errors.capture(String)` inside a request (`Canvas::Errors::Info#to_h`: request env, user, user agent; no backtrace). `insert_captured_request` sits next to c08f7762c51's exception `insert_captured`. |
| cfc701d6e5e | grading: `save_grade_to_submission`'s `opts.slice(:submission_type, :url, :body)` lands between `grade` and `grader_id` in the version and stream item YAML |
| 1e397086063 | `POST /api/lti/v1/tools/:id/grade_passback` and `ext_grade_passback` (`lti_api#grade_passback`, `#legacy_grade_passback`, `BasicLTI::BasicOutcomes`). Unregistered before; real traffic hit them 63 times. |
| 7aea8e23aad | `global_navigation` tools with `required_permissions`: checked on the root account (the `@context \|\| @domain_root_account` of a page without a context); a page with another context falls back from its context shell, before any write |
| f1d91435bce | AGS scores: a JSON integer `userId` (Rails' `where(lti_id:)` casts it); Names and Roles and notice handlers save a missing `lti_context_id` (`opaque_identifier_for`) after every fallback check |

1e397086063 landed before 4aaaa648d25 (a withdrawn request's snapshot
was taken first), so 1e397086063 alone doesn't build: it calls
`log_captured`. The guard built the stack's top, f1d91435bce onward builds.

### Grade passback

- `grade_passback/pox.rs` parses the POX body (`roxmltree`, no DTD) and
  answers Nokogiri's `at_css` for the selectors `BasicOutcomes` uses
  (default-namespace matching, `*:first` under the body). `Pox::to_s` is
  libxml2's serializer for the ErrorReport `xml` extra. The envelope and the
  legacy `message_response` are templates checked against captured Rails
  output.
- Order follows the action: `params` parsing (multipart or malformed JSON
  falls back: Rails 400s before `verify_oauth`), the tool, OAuth with the
  Redis nonce (`lti_api::verify_tool_oauth`), 415, the operation, the
  sourcedid checks in `decode_source_id`'s order, then read, replace or
  delete through `sg::submit_homework` / `sg::grade_student` inside
  `with_module_actions_env`. Failures write the ErrorReport and append
  `\n[EID_n]`. `grade_passback` (not the legacy route) adds the `si`/`sa`
  meta headers and the asset access on a successful replaceResult.
- Falls back, all before any write: JWT sourcedids (`Lti::V1p1::...`
  encrypted), `Quizzes 2` tools, no points possible (submission + comment),
  `resultData` downloads (attachments), text the sanitizer could rewrite,
  a raw Float on a letter or GPA scheme, an XML declaration with another
  encoding/standalone, CDATA.

### Global navigation

`page/shell.rs` evaluates each tool's `required_permissions` on the domain
root account (`canvas_policy` `Account` rules) and keeps the tools whose
rights are all granted. `layout::preflight_global_nav` refuses a page whose
`@context` isn't the root account when any such tool exists; the course,
account and group shells call it at load, `render` checks the page's
contexts, and `rescue` checks before its error report write.

## Gates

- Gate 1 (slot 2, both servers, full DB row diff):
  - `rust/scripts/lti-hits/gp_gate.sh`: 55/55 (50 served by Rust; JSON
    content type, no points possible, letter-grade raw floats proxy).
    Masks: per-world names, OAuth nonce/signature/timestamp, HMAC ids,
    `Mime::Type#hash` in the ErrorReport (`String#hash`, per process).
  - `global_nav_perms_diff.py 2`: 21/24. The 3 are `/profile`, proxied on
    both sides (a `known_user` timestamp moves between the two requests).
    `/courses` and `/accounts/:id` are served by Rust; course, dashboard
    and profile pages proxy.
  - `opaque_diff.py` (on lti-tail2's nrps_setup.rb): 6/6 on a fresh Rails
    server. A rerun shows Rails skipping the account write: its cached
    `Account.default` still holds the id the raw SQL cleared.
  - `ags_int_diff.py` (ags_setup.rb): 6/6. lti-tail2's `nrps_diff` 15/15,
    `pns_diff` 19/19, `ags_diff` 34/36 (the 2 are GradeCalculator float sums,
    `10.79999999999999` vs `10.799999999999999`, untouched here).
- Gate 2 (check-suite ids, both modes): `lti_api_spec` 2/2,
  `external_tools_api_spec` 55/55, `navigation_spec` 11/11,
  `new_navigation_spec` 10/10, `asset_processor_spec` 2/2,
  `submissions_api_spec` 403/403 (shares the grading change),
  `lti_app_api_spec` 21/22 in Rust mode: see "Found".
- Gate 4: `gate4.sh` with pass/fail flipped at 0 (`> 0.0` to `>= 0.0`):
  `gp_gate.sh pass_fail` 0/2.
- write-safety `check.py`: 0.

## Proxied counts (rerun of the four files that hit these reasons)

`lti_api_controllers_spec`, `integration/external_tools_spec`,
`integration/external_tools_controller_spec`, `integration/scores_spec`,
Rust mode, `proxied-hits.py`:

| Reason | before | after |
|---|---:|---:|
| (unregistered) grade_passback + ext_grade_passback | 63 | 0 |
| grade_passback no points possible | - | 2 |
| grade_passback XML declaration Nokogiri handles | - | 1 |
| grade_passback text the sanitizer could rewrite | - | 1 |
| global_navigation tool required_permissions | 17 | 8 (now "in a context") |
| AGS non-string userId | 3 | 0 |

Every Rust-mode failure in those files also fails on Rails alone, except
`external_tools_spec.rb:141` (see "Found") and the two
`lti_api_controllers_spec` examples that stub `Canvas::Errors.capture` and
`Lti::Logging` in the spec process (they can't see a request Rust serves).

`Fallback(` lines: 7,813 at 7e65e79fcae, 7,846 after. Grade passback adds 33
named reasons on routes that proxied unnamed before; NRPS and PNS lose their
3 "saved on read" sites.

## Found, not mine

- `routes/lti/lti_apps.rs` (`launch_definitions`, lti-gates) asks an Account
  for `participate_as_student`; no Account rule names it, so the gate
  profile's `debug_assert` in `Policy::grants` panics and the connection
  drops (`lti_app_api_spec` 1:1:13:2 in Rust mode). Release builds answer
  false.
- `GET /courses/:id/external_tools/:id` (Rust) never sets the active tab to
  the tool's `asset_string` (`set_active_tab @tool.asset_string`), so the
  course nav tab isn't `active` (`external_tools_spec.rb:141`). `Page::
  active_tab` is `Option<&'static str>`; a dynamic tab needs it owned
  (225 call sites).

## Left, and why

- Single-hit launches, each a full LTI launch port: the account-context
  launch (`external_tools launch in an account`), `retrieve`
  (`non-numeric lti id`), `GET /users/:id/external_tools/:id`, and
  `assignments#show external_tool no matching tool`.
- `create_tool_with_verification` App Center call (4 hits): needs the
  `app_center` plugin's HTTP API and a tool from a config URL.
- AGS content items and score reset/preserve (3 hits).
- Grade passback: no points possible (a submission plus a comment), JWT
  sourcedids, attachments.
- Helper patterns: `lti2-or-plugin-tabs` (every enabled plugin's tabs), the
  `lti-required-permissions` launch checks (`visible_with_permission_check?`
  plus `Lti::Errors::UnauthorizedError`'s answer), `lti-custom-variable-
  expansion`, the LTI 1.3 developer key / OIDC / `lti_iss` helpers,
  `conference-selection-lti-placement`, `tool-proxy-plagiarism-
  subscription`. Not reached this wave: grade passback took most of it.
