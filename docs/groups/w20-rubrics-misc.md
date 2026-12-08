# Wave 20: rubrics-misc (slot 18)

Area: `routes/outcomes_rubrics`, the unregistered rubric routes, the
"27 other areas" of cp19.md, and unregistered routes of controllers no
other worker owns. Base `b6cc6d6f42a`.

## What changed

| SHA | What |
| --- | --- |
| 803c164950f | `policy_flags::enabled`: one context's `feature_enabled?`, shared with block_editor_templates |
| 725ff319bb4 | polling: poll, choice, session and submission validation errors render `record.errors` (400) |
| cd101b11337 | errors: `error_reports` with a session `last_error_id` goes to Rails before any write |
| 7614ac5bd8c | inbox: conversation update `params.require`, invalid `filter_mode` 400 without cache_buster |
| 6f62e0713cc | context pages: undelete 404/401/invalid type, group usage for a member |
| 0dd1361ce83 | rubrics: `RubricAssessmentImportsController` create/show, ActionNotFound rubric routes, user rubrics/outcomes 404/401 pages |
| f283b3e0e26 | security: `/api/lti/security/openid-configuration`, `lti_iss`, shared LTI scopes and expansion keys; developer keys permission-denied redirect |
| 2e4e25e648f | bookmarks API (acts_as_list), ada_chat_popup, study_assist, career enabled/user_experiences, plugins refusals, terms_of_use, privacy_policy, equation_images, discovery_pages |
| dd40c7479b9 | gate 1/2 harness in `rust/scripts/rubrics-misc/` |

Gates:
- Gate 1: `b1.sh b1` 35/35 and `b1.sh b2` 73/75 identical, with rows the same. The two b2 differences are ids of rows each side created.
- Gate 2: in both modes, 0 failures under Rust and no Rust-only failures. The specs are the four polling API specs, errors_api, tool_consumer_profile, usage_rights, conversations_api, the terms_of_use, account_admin_developer_keys, sessions_timeout and conversations selenium specs, and security_controller. security_controller has 7 failures that Rails alone also has.
- Gate 4: a bookmarks `as_json` name->url mutant dropped b2 to 57/75.

Lesson: ApplicationController's global `before_action :require_user` halts every logged-out request before the controller's own filters. The 401 has `WWW-Authenticate` only under `/api`, and it comes before `cache_buster`, so there's no `Pragma`. Outside `/api` every rendered answer gets `cache_buster`'s headers, and a RecordNotFound renders the HTML 404 page even for `format: :json` routes.

## Counts

- `Fallback(` lines in the area paths: 503 -> 481.
- Repo: 6888 -> 6887. The new route files add 21 narrow sites in place of whole routes that were proxied.
- cp19 proxied hits in the area: `openid_configuration body` (9) is now served by Rust.

## Left

- `jwts refresh token` (chrome.rs, 77 cp19 hits): Kyle decided in e2d4cc1bc62 that services JWT bearer tokens go to Rails. Owner: auth-jwt.
- item_banks: the page builds `rce_js_env` before its 404 message, and the error pages don't model that. Owner: page shell (accounts-shell).
- `search#rubrics` evaluates user input as a Ruby regex; `search#all_courses` needs the full Course `as_json`. Owner: courses.
- Notifications markup belongs to calendar-notify, and k5_subject belongs to courses.
- `remove_messages` without `remove`: the implicit render is unverified. An invalid conversation `workflow_state` isn't ported either.
- The gated routes still go to Rails once their flag or setting is on (ada_chatbot, study_assist, horizon accounts, a site admin on plugins). Those are full features behind off-by-default checks.
- `security.rs`: jwks consul errors and rotation_check edge cases; `redirect_proxy` bad state.
