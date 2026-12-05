# w17 proxied-count: Fallback reasons that spec traffic outside the check suite hits

The `Fallback(` grep count (7,858 at `c8c9ae92192`) counts a site no request
reaches the same as one every page load hits. This run sends every HTTP-level
spec file the check suite leaves out to a Rust server and counts which
reasons fire.

## What ran

- Files: every `*_spec.rb` whose requests reach the server (selenium,
  `spec/integration`, `spec/requests`, and any file with `type: :request`,
  including plugin `spec_canvas` dirs and 16 controller spec files that
  contain request examples), minus the 644 files in
  `rust/oracle/check-suite.txt`. That leaves **107 files**: 48 integration,
  30 selenium, 16 controllers, 6 requests, 4 apis, 2 plugins, 1 graphql.
  Plain controller examples run in-process and never reach the server, so
  controller files without request examples are not listed. The brief's
  ~950 counted the whole directories; 644 of them are already in the suite.
- `N=7 rust/scripts/parallel-specs.sh w17-proxied rust <107 files>`, no
  `SUITE` filter, slots 1-7, gate-profile build of `c8c9ae92192`.
  363 s wall, 2,602 examples: 1,225 passed, 445 failed, 932 pending.
- Counted with `rust/scripts/proxied-hits.py` (new): it pairs each
  `fallback="<reason>"` log line with the `served="proxy"` line that follows
  it, calls a proxied request with no reason an unregistered route, and maps
  each reason to its `Fallback("<reason>")` literals in `rust/crates`.
  On `cp16-rust` it reproduces cp16's tail exactly (18 proxied, 9 reasons).
  Rerun: `rust/scripts/proxied-hits.py <out.tsv> rust/runs/<run>...`
- Full table: `rust/docs/triage/proxied-hits.tsv` (reason, site, hits,
  example spec).

## Totals

| | This run (107 files) | cp16 check suite (679 files) |
|---|---:|---:|
| Requests served by Rust | 1,819 | 91,463 |
| Requests proxied to Rails | 880 (33%) | 18 (0.02%) |
| Distinct reasons hit | 107 | 9 |
| of which named `Fallback` literals | 75 reasons, 254 hits | 8 reasons, 15 hits |
| of which named outside a literal (gate macros, `forward_parts`) | 11 reasons, 409 hits | 0 |
| of which unregistered routes | 21 routes, 217 hits | 1 route, 3 hits |

(The cp16 Rust count here is every `served="rust"` line in the logs; cp16.md
reports 90,261.)

Sites hit: of the 7,858 `Fallback(` lines, 7,652 carry a string literal.
**146 of them carry a reason this run hit** (54 of the hit reasons name
exactly one site; the rest share their string with 2-22 sites, so 146 is an
upper bound). **7,712 sites were hit zero times.** The 11 non-literal reasons
come from 11 lines (7 in the `lti/gates.rs` macro table), which are not
`Fallback(` lines. Only one reason overlaps with cp16's tail
(`404 error page`).

Concentration: LTI alone is most of it. The `lti/gates.rs` families
(registrations, controls/deployments, resource links) take 369 of 880 proxied
requests, `lti_registrations list with registrations` 42, the
unregistered LTI 1.1 grade passback routes 63, and
`external/specialized login provider` plus the unregistered
`/login/oauth2/callback` another 60.

## Top 100 reasons by hits

`*` = the reason string is not a `Fallback("..")` literal; the line holds the
string a gate macro or `forward_parts` call passes.

| # | Reason | Hits | Site(s) at HEAD | Example spec |
|---:|---|---:|---|---|
| 1 | lti registrations action | 194 | `web/src/routes/lti/gates.rs:171*` | `spec/controllers/lti/registrations_controller_spec.rb[1:9:4:1]` |
| 2 | lti context controls or deployments action | 89 | `web/src/routes/lti/gates.rs:175*` | `spec/controllers/lti/deployments_controller_spec.rb[1:1:3:1]` |
| 3 | (unregistered) POST /api/lti/v1/tools/:id/grade_passback | 46 | - | `spec/controllers/lti_api_controllers_spec.rb[1:12]` |
| 4 | lti_registrations list with registrations | 42 | `web/src/routes/lti/lti_apps.rs:125` | `spec/controllers/lti/registrations_controller_spec.rb[1:22:2:1:6:1]` |
| 5 | JSON body that isn't an object | 40 | `web/src/api/mod.rs:312`, `web/src/routes/chrome.rs:733` | `spec/controllers/lti/context_controls_controller_spec.rb[1:4:1:1]` |
| 6 | lti resource links write | 35 | `web/src/routes/lti/gates.rs:188*` | `spec/controllers/lti/resource_links_controller_spec.rb[1:4:4]` |
| 7 | external/specialized login provider | 34 | `web/src/routes/auth/login.rs:118*` | `spec/integration/session_token_spec.rb[1:1]` |
| 8 | (unregistered) POST /api/v1/accounts/:id/lti_registrations/:id/deployments/:id/context_search | 29 | - | `spec/controllers/lti/registrations_controller_spec.rb[1:16:7]` |
| 9 | (unregistered) POST /api/respondus/soap | 28 | - | `gems/plugins/respondus_soap_endpoint/spec_canvas/integration/respondus_endpoint_spec.rb[1:8]` |
| 10 | (unregistered) GET /login/oauth2/callback | 26 | - | `spec/integration/login/openid_connect_controller_spec.rb[1:3:11]` |
| 11 | lti resource links read | 20 | `web/src/routes/lti/gates.rs:183*` | `spec/controllers/lti/resource_links_controller_spec.rb[1:2:4]` |
| 12 | (unregistered) POST /api/lti/v1/tools/:id/ext_grade_passback | 17 | - | `spec/controllers/lti_api_controllers_spec.rb[1:17:7]` |
| 13 | global_navigation tool required_permissions | 17 | `web/src/page/shell.rs:1178` | `spec/integration/external_tools_spec.rb[1:4:2]` |
| 14 | lti registrations next action | 13 | `web/src/routes/lti/gates.rs:172*` | `spec/controllers/lti/registrations_controller_spec.rb[1:9:8]` |
| 15 | (unregistered) GET /courses/:id/assignments/:id/submissions.json | 12 | - | `spec/integration/content_zipper_spec.rb[1:1:4]` |
| 16 | teacher_activity section-limited visibility | 11 | `web/src/routes/users/pages.rs:1219`, `web/src/routes/users/pages.rs:1552` | `spec/integration/users_controller_spec.rb[1:1:6]` |
| 17 | lti registrations unbind | 11 | `web/src/routes/lti/gates.rs:174*` | `spec/controllers/lti/registrations_controller_spec.rb[1:11:6:1]` |
| 18 | item_redirect content that can be locked | 10 | `web/src/routes/modules/web_actions.rs:855` | `spec/integration/context_module_spec.rb[1:4:1]` |
| 19 | openid_configuration body | 9 | `web/src/routes/security.rs:197` | `spec/controllers/security_controller_spec.rb[1:6:4]` |
| 20 | (unregistered) POST /api/v1/accounts/:id/lti_registrations/:id/update_requests/:id | 8 | - | `spec/controllers/lti/registrations_controller_spec.rb[1:19:1:1]` |
| 21 | (unregistered) PATCH /api/v1/courses/:id/sections/:id/pace | 8 | - | `spec/requests/section_paces_spec.rb[1:3:4]` |
| 22 | (unregistered) GET /api/v1/courses/:id/student_enrollments/:id/pace | 7 | - | `spec/requests/student_enrollment_paces_spec.rb[1:1:4]` |
| 23 | (unregistered) PATCH /api/v1/courses/:id/student_enrollments/:id/pace | 7 | - | `spec/requests/student_enrollment_paces_spec.rb[1:3:2:1]` |
| 24 | non-trivial Stringex to_url | 7 | `web/src/routes/pages/api_handlers.rs:1009`, `web/src/routes/pages/api_handlers.rs:1099`, `web/src/routes/pages/api_handlers.rs:1575` (+1) | `spec/controllers/wiki_pages_api_controller_spec.rb[1:1:1:1]` |
| 25 | page without a login | 7 | `web/src/page/shell.rs:332`, `web/src/routes/assignments/pages.rs:5928`, `web/src/routes/auth/login_redirect.rs:50` (+19) | `spec/integration/course_spec.rb[1:1]` |
| 26 | lti registrations history | 7 | `web/src/routes/lti/gates.rs:173*` | `spec/controllers/lti/registrations_controller_spec.rb[1:18:2]` |
| 27 | assignments#syllabus public read_syllabus | 6 | `web/src/routes/assignments/pages.rs:5952` | `spec/integration/syllabus_spec.rb[1:5:1:1]` |
| 28 | delete_push_token SNS delete_platform_endpoint | 5 | `web/src/routes/auth/cc_extra.rs:279` | `spec/controllers/communication_channels_controller_spec.rb[1:9:2]` |
| 29 | (unregistered) GET /api/v1/courses/:id/sections/:id/pace | 5 | - | `spec/requests/section_paces_spec.rb[1:1:5]` |
| 30 | (unregistered) POST /api/v1/courses/:id/sections/:id/paces | 5 | - | `spec/requests/section_paces_spec.rb[1:2:3]` |
| 31 | (unregistered) POST /api/v1/courses/:id/student_enrollments/:id/paces | 4 | - | `spec/requests/student_enrollment_paces_spec.rb[1:2:1]` |
| 32 | files#show HTML locked | 4 | `web/src/routes/files/show_html.rs:251` | `spec/integration/context_module_spec.rb[1:4:5]` |
| 33 | external_tools#create_tool_with_verification App Center call | 4 | `web/src/routes/lti/tools_ctx.rs:198` | `spec/integration/external_tools_controller_spec.rb[1:3:1:2]` |
| 34 | dashboard query params | 4 | `web/src/routes/dashboard/page_views.rs:131`, `web/src/routes/dashboard/page_views.rs:137` | `spec/integration/security_spec.rb[1:6:3]` |
| 35 | observer links | 4 | `web/src/page/shell.rs:458`, `web/src/routes/courses/home_html.rs:390` | `spec/integration/assignments_spec.rb[4:3:1:1]` |
| 36 | (unregistered) DELETE /api/v1/courses/:id/sections/:id/pace | 4 | - | `spec/requests/section_paces_spec.rb[1:4:3]` |
| 37 | (unregistered) POST /courses/:id/quizzes/:id/submissions/ | 3 | - | `spec/integration/quiz_submissions_spec.rb[1:2:2]` |
| 38 | (unregistered) DELETE /api/v1/courses/:id/student_enrollments/:id/pace | 3 | - | `spec/requests/student_enrollment_paces_spec.rb[1:4:1]` |
| 39 | horizon_block_content_editor | 3 | `web/src/routes/pages/api_handlers.rs:271`, `web/src/routes/pages/api_handlers.rs:501`, `web/src/routes/pages/api_handlers.rs:591` | `spec/controllers/wiki_pages_api_controller_spec.rb[1:5:2:2:1]` |
| 40 | courses#destroy web unauthorized HTML | 3 | `web/src/routes/courses/writes.rs:3900*` | `spec/integration/security_spec.rb[1:8:3:6]` |
| 41 | AGS non-string userId | 3 | `web/src/routes/lti/ags_scores.rs:136` | `spec/integration/scores_spec.rb[1:1:1:1]` |
| 42 | 404 error page | 2 | `web/src/routes/grading_config/context.rs:308`, `web/src/routes/speedgrader/rubric_assessments_extra.rs:246` | `spec/controllers/grading_schemes_json_controller_spec.rb[1:1:1:2]` |
| 43 | wiki_page locked_for deep_check needs eval | 2 | `web/src/routes/pages/html.rs:2053`, `web/src/routes/pages/json.rs:786` | `spec/integration/context_module_spec.rb[1:4:4]` |
| 44 | discussion_topics#show module lock needs eval | 2 | `web/src/routes/discussions/pages.rs:1953` | `spec/integration/context_module_spec.rb[1:4:2]` |
| 45 | page formats times in UTC, Time.zone isn't | 2 | `web/src/page/shell.rs:237` | `spec/integration/context_module_spec.rb[1:5:1]` |
| 46 | check_pending_otp | 2 | `web/src/api/mod.rs:329`, `web/src/page/mod.rs:407`, `web/src/routes/auth/login_pages.rs:218` (+2) | `spec/integration/otp_spec.rb[1:1:3]` |
| 47 | profile#update form submission | 2 | `web/src/routes/users/profile_update.rs:105` | `spec/integration/profile_spec.rb[1:1]` |
| 48 | users#show enrollment state or role | 2 | `web/src/routes/users/show_page.rs:386` | `spec/integration/users_controller_spec.rb[1:3:4]` |
| 49 | horizon external_content_reference | 2 | `web/src/routes/pages/api_handlers.rs:2639` | `spec/controllers/wiki_pages_api_controller_spec.rb[1:5:3:1:2]` |
| 50 | versioned attachment_associations | 2 | `web/src/routes/pages/api_handlers.rs:612` | `spec/controllers/wiki_pages_api_controller_spec.rb[1:3:3]` |
| 51 | non-HTML format | 2 | `web/src/page/mod.rs:421` | `spec/integration/content_zipper_spec.rb[1:2:1]` |
| 52 | courses#copy mcc account missing | 2 | `web/src/routes/courses/extra_actions.rs:611` | `spec/integration/security_spec.rb[1:8:3:6]` |
| 53 | roster_user account admin viewer | 2 | `web/src/routes/courses/roster_user.rs:192` | `spec/integration/security_spec.rb[1:8:3:8]` |
| 54 | accounts#settings on site_admin | 2 | `web/src/routes/accounts/settings_page.rs:460` | `spec/integration/security_spec.rb[1:8:1:1]` |
| 55 | permissions page on site_admin | 2 | `web/src/routes/accounts/pages.rs:685` | `spec/integration/security_spec.rb[1:8:1:1]` |
| 56 | conferences web write / BBB plugin | 2 | `web/src/routes/groups_collab/conf_writes.rs:146*` | `spec/integration/conferences_spec.rb[1:1:2]` |
| 57 | unported attachment context_type | 2 | `web/src/routes/files.rs:6180`, `web/src/routes/files.rs:6182`, `web/src/routes/files.rs:6185` (+2) | `spec/integration/files_spec.rb[1:17]` |
| 58 | inline wrap redirect | 2 | `web/src/routes/files.rs:5513` | `spec/integration/files_spec.rb[1:2:3:1]` |
| 59 | files#show in an assessment question | 2 | `web/src/routes/files/ctx_files.rs:294` | `spec/integration/files_spec.rb[1:12:2:1]` |
| 60 | lti_registrations unauthorized | 2 | `web/src/routes/lti/lti_apps.rs:117` | `spec/controllers/lti/registrations_controller_spec.rb[1:2:1:25:1]` |
| 61 | lti_registrations invalid list params | 2 | `web/src/routes/lti/lti_apps.rs:122` | `spec/controllers/lti/registrations_controller_spec.rb[1:2:1:19:5:1]` |
| 62 | wiki_pages#edit complex titleize | 1 | `web/src/routes/pages/group_html.rs:1164`, `web/src/routes/pages/group_html.rs:1166`, `web/src/routes/pages/html.rs:940` (+1) | `spec/integration/wiki_page_spec.rb[1:1]` |
| 63 | wiki_pages#show account group | 1 | `web/src/routes/pages/group_html.rs:261` | `spec/integration/wiki_page_spec.rb[1:4]` |
| 64 | (unregistered) GET /dashbo | 1 | - | `spec/integration/application_spec.rb[1:1]` |
| 65 | javascript_csp | 1 | `web/src/page/shell.rs:496`, `web/src/page/shell.rs:747` | `spec/integration/application_spec.rb[1:7:1]` |
| 66 | (unregistered) GET /:id | 1 | - | `spec/integration/application_spec.rb[1:10:1]` |
| 67 | non-numeric id | 1 | `web/src/routes/assignments.rs:559`, `web/src/routes/calendar.rs:259`, `web/src/routes/dashboard.rs:191` (+8) | `spec/integration/application_spec.rb[1:10:2]` |
| 68 | CSRF token | 1 | `web/src/api/mod.rs:291`, `web/src/api/mod.rs:344`, `web/src/routes/calendar/account_calendars.rs:469` (+2) | `spec/integration/application_spec.rb[1:14:1]` |
| 69 | courses#show format suffix | 1 | `web/src/routes/courses/home_html.rs:335` | `spec/integration/application_spec.rb[1:15:1]` |
| 70 | login/otp authenticator app | 1 | `web/src/routes/auth/otp.rs:71` | `spec/integration/otp_spec.rb[1:1:3]` |
| 71 | quizzes#history needs grading | 1 | `web/src/routes/quizzes/history_page.rs:1321` | `spec/integration/quizzes_spec.rb[1:3:1:4]` |
| 72 | users#grades other user | 1 | `web/src/routes/users/pages.rs:54` | `spec/integration/users_controller_spec.rb[1:5:2]` |
| 73 | course state or root | 1 | `web/src/page/context.rs:294` | `spec/integration/users_controller_spec.rb[1:3:3]` |
| 74 | users#show admin, group, observer, merge or outcome rows | 1 | `web/src/routes/users/show_page.rs:324` | `spec/integration/users_controller_spec.rb[1:3:5]` |
| 75 | (unregistered) GET /courses/:id/media_download.mp4 | 1 | - | `spec/integration/users_controller_spec.rb[1:6:1]` |
| 76 | avatar_image attachment/external location | 1 | `web/src/routes/users/profile_api.rs:2248` | `spec/integration/users_controller_spec.rb[1:4:1]` |
| 77 | (unregistered) POST /courses/:id/collaborations/ | 1 | - | `spec/integration/collaborations_spec.rb[1:1]` |
| 78 | groups#show join/leave | 1 | `web/src/routes/groups_collab/pages.rs:705` | `spec/integration/groups_spec.rb[1:2]` |
| 79 | not authorized for statistics | 1 | `web/src/routes/accounts/pages.rs:1065` | `spec/integration/security_spec.rb[1:8:2:3]` |
| 80 | people tab disabled | 1 | `web/src/routes/courses/html.rs:240` | `spec/integration/security_spec.rb[1:8:3:4]` |
| 81 | groups HTML people tab disabled | 1 | `web/src/routes/groups_collab/pages.rs:80` | `spec/integration/security_spec.rb[1:8:3:4]` |
| 82 | front_page not authorized or tab disabled | 1 | `web/src/routes/pages/html.rs:310` | `spec/integration/security_spec.rb[1:8:3:6]` |
| 83 | files#react_files not authorized or tab disabled | 1 | `web/src/routes/files.rs:4160`, `web/src/routes/files.rs:4376` | `spec/integration/security_spec.rb[1:8:3:6]` |
| 84 | content_exports#index unauthorized | 1 | `web/src/routes/migrations/exports_page.rs:36` | `spec/integration/security_spec.rb[1:8:3:6]` |
| 85 | non-API HTML form submit on sections#create | 1 | `web/src/routes/enrollments/sections.rs:335` | `spec/integration/security_spec.rb[1:8:3:9]` |
| 86 | sections#update unauthorized HTML | 1 | `web/src/routes/enrollments/sections.rs:591` | `spec/integration/security_spec.rb[1:8:3:9]` |
| 87 | content_migrations#index unauthorized | 1 | `web/src/routes/migrations/import_page.rs:76` | `spec/integration/security_spec.rb[1:8:3:7]` |
| 88 | groups#show active/scheduled conferences | 1 | `web/src/routes/groups_collab/pages.rs:768` | `spec/integration/conferences_spec.rb[1:2]` |
| 89 | download file not found HTML | 1 | `web/src/routes/files.rs:5428`, `web/src/routes/files.rs:5436` | `spec/integration/files_spec.rb[1:13]` |
| 90 | files#show bare HTML special param | 1 | `web/src/routes/files/show_html.rs:478` | `spec/integration/files_spec.rb[1:16]` |
| 91 | safe files verifier expired | 1 | `web/src/routes/files/safe_domain.rs:63` | `spec/integration/files_spec.rb[1:6]` |
| 92 | safer files domain redirect | 1 | `web/src/routes/files.rs:5523`, `web/src/routes/files.rs:5531` | `spec/integration/files_spec.rb[1:7]` |
| 93 | instfs hosted file download | 1 | `web/src/file_store.rs:1320` | `spec/integration/files_spec.rb[1:7]` |
| 94 | files#show HTML another user's files | 1 | `web/src/routes/files/show_html.rs:211` | `spec/integration/files_spec.rb[1:18]` |
| 95 | files#reorder HTML | 1 | `web/src/routes/files/fuc_tail.rs:33` | `spec/integration/files_spec.rb[1:15]` |
| 96 | POST /login/:id | 1 | `web/src/routes/auth/login.rs:143*` | `spec/integration/login/openid_connect_controller_spec.rb[1:1:2]` |
| 97 | lti registrations in a sub-account | 1 | `web/src/routes/lti/gates.rs:85` | `spec/controllers/lti/registrations_controller_spec.rb[1:11:9:1]` |
| 98 | not authorized | 1 | `web/src/routes/accessibility.rs:174`, `web/src/routes/context_pages.rs:96`, `web/src/routes/courses/html.rs:166` (+3) | `spec/controllers/account_grading_settings_controller_spec.rb[1:1:2]` |
| 99 | assignments#show limited section visibility | 1 | `web/src/routes/assignments/pages.rs:2485` | `spec/integration/assignments_spec.rb[1:2]` |
| 100 | external_tools launch in an account | 1 | `web/src/routes/lti/tools_ctx.rs:142` | `spec/integration/external_tools_spec.rb[1:4:3:7]` |

## Routes 100% proxied

Requests per route, ids collapsed to `:id`; none of these was answered by
Rust in this run.

| Proxied | Route |
|---:|---|
| 46 | `POST /api/lti/v1/tools/:id/grade_passback` |
| 33 | `GET /login/openid_connect` |
| 29 | `POST /api/v1/accounts/:id/lti_registrations/:id/controls/bulk` |
| 29 | `POST /api/v1/accounts/:id/lti_registrations/:id/deployments/:id/context_search` |
| 28 | `POST /api/respondus/soap` |
| 26 | `GET /login/oauth2/callback` |
| 17 | `POST /api/lti/v1/tools/:id/ext_grade_passback` |
| 12 | `GET /courses/:id/assignments/:id/submissions.json` |
| 12 | `POST /api/v1/courses/:id/lti_resource_links/bulk` |
| 12 | `POST /api/v1/accounts/:id/lti_registrations/:id/:id` |
| 8 | `GET /users/:id/teacher_activity/student/:id` |
| 8 | `POST /api/v1/accounts/:id/lti_registrations/:id/update_requests/:id` |
| 8 | `PATCH /api/v1/courses/:id/sections/:id/pace` |
| 7 | `GET /api/v1/courses/:id/student_enrollments/:id/pace` |
| 7 | `PATCH /api/v1/courses/:id/student_enrollments/:id/pace` |
| 5 | `GET /courses/:id/modules/items/:id` |
| 5 | `GET /courses/:id/modules/:id/items/first` |
| 5 | `GET /api/v1/courses/:id/sections/:id/pace` |
| 5 | `POST /api/v1/courses/:id/sections/:id/paces` |
| 4 | `POST /api/v1/courses/:id/student_enrollments/:id/paces` |
| 4 | `POST /api/v1/courses/:id/:id` |
| 4 | `DELETE /api/v1/courses/:id/sections/:id/pace` |
| 3 | `POST /courses/:id/quizzes/:id/submissions/` |
| 3 | `DELETE /api/v1/courses/:id/student_enrollments/:id/pace` |
| 3 | `POST /api/lti/courses/:id/line_items/:id/scores` |
| 2 | `PUT /profile` |
| 2 | `PUT /api/v1/courses/:id/pages/placeholder` |
| 2 | `POST /api/v1/courses/:id/pages/placeholder/revisions/:id` |
| 2 | `GET /eportfolios/:id/export.json` |
| 2 | `GET /accounts/:id/role_overrides` |
| 2 | `POST /courses/:id/conferences` |
| 2 | `GET /:id/:id/files/:id/download` |
| 2 | `GET /api/v1/accounts/:id/lti_registrations/:id/update_requests/:id` |
| 1 | `DELETE /api/v1/accounts/:id/lti_registrations/:id/deployments/:id` |
| 1 | `GET /login/session_token` |
| 1 | `GET /courses/:id/pages/windurs%203.won/edit` |
| 1 | `GET /groups/:id/pages/ponies5ever` |
| 1 | `GET /dashbo` |
| 1 | `GET /courses/blah.png` |
| 1 | `GET /users/:id/grades` |
| 1 | `GET /courses/:id/media_download.mp4` |
| 1 | `GET /images/users/26789-9579b66fc9` |
| 1 | `PUT /api/v1/courses/:id/pages/no-ref-page` |
| 1 | `POST /courses/:id/collaborations/` |
| 1 | `POST /courses/:id/sections` |
| 1 | `PUT /courses/:id/sections/:id` |
| 1 | `GET /files/:id` |
| 1 | `GET /courses/:id/files/:id/course%20files/test%20my%20file%3F%20hai!%26.png` |
| 1 | `GET /assignments/:id/files/:id/download` |
| 1 | `POST /courses/:id/files/reorder` |
| 1 | `POST /login/openid_connect` |
| 1 | `DELETE /api/v1/accounts/:id/lti_registrations/:id` |
| 1 | `GET /api/v1/accounts/:id/lti_registrations/by_utid/nonexistent-utid` |
| 1 | `GET /api/v1/accounts/:id/lti_registrations/by_utid/other-utid` |
| 1 | `GET /accounts/:id/external_tools/:id` |
| 1 | `GET /courses/:id/external_tools/retrieve` |
| 1 | `GET /users/:id/external_tools/:id` |

The largest partly served routes are the `lti_registrations` API family
(e.g. `GET /api/v1/accounts/:id/lti_registrations` 46 proxied / 2 Rust),
where Rust answers only the unauthorized cases. Full per-route counts are
printed by `proxied-hits.py`.

## Spec failures

- **Infra: none.** No file timed out, no log shows a DB connection error
  (`too many clients`, `ConnectionNotEstablished`, `PG::`) or a refused
  connection, every file exited 0 or 1, and the Rust logs have no panic or
  ERROR line.
- The 445 failures are spec-side as far as checked: these files fail with
  external servers for the reasons they were left out of the suite. 30 are
  `RSpec::Mocks::MockExpectationError` (an in-process `expect(...).to
  receive` the server process never sees), the controller files run their
  non-request examples without transactions, and selenium files need
  `canvas-rce-api` or features the test env lacks. Biggest:
  `assignment_groups_controller_spec` 47, `communication_channels_controller_spec`
  45, `openid_connect_controller_spec` 28, `tool_setting_api_spec` 27,
  `lti/registrations_controller_spec` 26. Whether any of them pass with Rails
  alone was not measured (out of scope; the traffic counts don't depend on it).

## Notes

- The shared checkout's `.env` was missing, so every `docker compose` call
  failed (`env file .env not found`). Recreated with
  `COMPOSE_FILE=docker-compose.yml:docker-compose.override.yml:docker-compose/selenium.override.yml`,
  the files slot 8's containers were started with.
- Running parallel-specs.sh from a worktree: the spec and server containers
  mount the compose project dir, so set `COMPOSE_PROJECT_NAME=canvas-lms`
  and an absolute `COMPOSE_FILE` into the shared checkout, and symlink the
  worktree's `rust/runs/<run>` to the shared checkout's, since containers
  write results and logs there by relative path.
- Run data: `rust/runs/w17-proxied/` in the shared checkout.
