# Route groups for the Rust port

Goal: split every server route that the check suite reaches into route groups, so that parallel workers can port one group each. "Done" means Rust alone passes the 13,376 examples in `rust/oracle/check-suite.txt`. This plan says what each group owns, what must exist before any group starts, and the order to land them in.

The full action table is in `route-actions.tsv`. The spec-file table is in `route-spec-files.tsv`. Both files are next to this doc. To rebuild both tables and every number below, run `rust/scripts/route-groups/run.sh`. The script needs the `canvas-lms-web-1` container, and it finishes in about 10 seconds. To regroup, edit `rust/scripts/route-groups/groups.rb` and run the script again.

## How the tables are built

- The input is `rust/oracle/traffic/` from one green external run. It has 89,457 requests from 642 spec files. Each row records one spec file, not one example.
- Rails' own router (`Rails.application.routes.router.recognize`) resolves each method and path to its route template and its `controller#action`. Only 12 unique paths fail to resolve.
- The tables keep only spec files that have at least one check-suite example. That is 623 of the 644 check-suite files. The other 21 files (310 examples, mostly `spec/apis/swagger/*`) send no request to the server. They pass without Rust.
- Sizes are `wc -l` of four parts: the controller files, the ERB views that the hit HTML actions render, the models each group owns, and the `lib/api/v1` serializers its controllers include. The views are the template named after the action plus every partial it renders, followed transitively. An action that renders a template with another name, such as `assignments#index` rendering `new_index`, is missed, so view counts are low. The number in parentheses counts code lines only, without blank lines and comment lines. Canvas controllers are half YARD API docs, so the code count is the better effort signal.
- A model belongs to the group whose controllers name it most often. The owner needs at least 2 references and a strict lead over the next group. "Depends on" lists the groups that own models a group's controllers name. It is inferred from constant references, so treat it as a starting point.

## What the traffic says

- The check suite hits 1,347 routed actions in 218 controllers. Of these, 917 are JSON API actions (60,261 requests) and 428 are HTML actions (19,089 requests). GraphQL adds 2 actions with 9,151 requests.
- Four polling endpoints account for 23,219 requests. The page layout's JavaScript calls them on almost every selenium page. They are the `chrome` group.
- 25,978 responses are `304 Not Modified`, mostly on the polling endpoints. Rust must match the Rails ETag and conditional GET behavior, or those requests change from 304 to 200.
- Static assets never reach the server. The test process serves `/dist`, `/fonts`, `/images`, and `/javascripts` from `public/` before the proxy (`rust/docs/harness-couplings.md`, table B). Only `/favicon.ico` (3 requests, status 200) reaches the server, and Rails serves it from `public/`. Rust needs a `public/` file fallback for it.
- GraphQL operation names are not in the log, because the log does not record request bodies. All 9,150 `POST /api/graphql` requests come from 220 spec files, and those files hold 4,221 check-suite examples. The frontend defines 155 queries and 94 mutations under `ui/`. To split GraphQL by operation, log `operationName` in the proxy and rerun `run.sh`.

The paths below appear in the traffic but match no route in `config/routes.rb`. Rails answers 404 for all of them except `/favicon.ico`. Rust must return the same status codes.

| Method | Path | Requests | Status | Cause |
|---|---|---|---|---|
| GET | `/api/session` | 51 | 404 | Frontend probe for a route that OSS Canvas does not define |
| GET | `/favicon.ico` | 3 | 200 | Static file served from `public/` |
| GET | `/some/image`, `/image.jpg`, `/courses/:id/pages/title/some/image` | 6 | 404 | Relative image URLs in test rich content |
| GET | `/courses/:id/{pages/math_focus,quizzes/:id}/fonts/KaTeX_Main-Regular.woff2` | 2 | 404 | KaTeX font URLs resolved relative to the page |
| GET, POST | `/api/lti/assignments/:id/.../originality_report` | 4 | 404 | Malformed URLs that a spec builds on purpose |
| GET | `/profile/null` | 1 | 404 | Frontend bug |

These actions have the most requests. Each one is a shared dependency for many spec files.

| Method | Path | Action | Requests | Spec files |
|---|---|---|---|---|
| GET | `/api/v1/release_notes/unread_count` | `release_notes#unread_count` | 9,209 | 461 |
| POST | `/api/graphql` | `graphql#execute` | 9,150 | 220 |
| GET | `/api/v1/conversations/unread_count` | `conversations#unread_count` | 7,579 | 462 |
| GET | `/api/v1/users/:user_id/content_shares/unread_count` | `content_shares#unread_count` | 5,852 | 371 |
| GET | `/api/v1/planner/items` | `planner#index` | 2,695 | 89 |
| GET | `/api/v1/calendar_events` | `calendar_events_api#index` | 2,552 | 42 |
| GET | `/api/v1/courses/:course_id/lti_apps/launch_definitions` | `lti/lti_apps#launch_definitions` | 1,804 | 126 |
| GET | `/api/v1/courses/:course_id/sections` | `sections#index` | 1,456 | 75 |
| GET | `/courses/:course_id/modules/items/assignment_info` | `context_modules#content_tag_assignment_data` | 1,358 | 80 |
| GET | `/api/v1/courses/:course_id/assignment_groups` | `assignment_groups#index` | 1,240 | 95 |
| GET | `/api/v1/courses/:course_id/settings` | `courses#api_settings` | 1,237 | 93 |
| GET | `/api/v1/courses/:course_id/module_item_sequence` | `context_module_items_api#item_sequence` | 778 | 114 |
| GET | `/` | `users#user_dashboard` | 714 | 76 |
| GET | `/post_message_forwarding` | `lti/platform_storage#post_message_forwarding` | 480 | 478 |

The rich content editor loads `launch_definitions` on every page that shows it. That one action ties 126 spec files to the `lti` group.

## Shared pieces to build first

Many groups need these pieces, so build them in the shared crates before the swarm starts. The sizes are raw lines, with code lines in parentheses.

1. **Request core in `core`, `web`, and `server`.** This piece is units 1 to 3 of `architecture.md`: sessions, CSRF, auth, `Ctx`, and the test-mode contract. Add ETag and conditional GET here, because 25,978 responses are 304. Add the `public/` file fallback and Rails' 404 page.
2. **API helpers in `web`.** These are `lib/api.rb` and `lib/api/html/*`. They cover `Link` header pagination, `include[]` parsing, string ids, the error JSON shape, and the rewrite of user-content HTML in API output. Size: 5,401 (4,086), counted with the core serializers.
3. **Core serializers in `web`.** These are the `lib/api/v1` modules `Json`, `Course`, `User`, `Enrollment`, `Section`, `Attachment`, `Assignment`, `Submission`, `Avatar`, and `LockedFor`. Nearly every JSON action embeds one of them. `assignment.rb` alone is 1,750 lines.
4. **Permission rules in `policy`.** These are the `AdheresToPolicy` semantics, the `RoleOverride` permission table, and the `set_policy` blocks of `Course`, `Account`, `User`, `Group`, `Assignment`, and `Submission`. Each group then adds the rules for its own models in `policy/src/<model>.rs`.
5. **Core tables in `db`.** These are row structs, scopes, and workflow states for `Course`, `User`, `Account`, `Enrollment` and its subclasses, `Pseudonym`, `Role`, `RoleOverride`, `AccountUser`, `CourseSection`, `EnrollmentTerm`, `ContentTag`, `Attachment`, `Folder`, `FeatureFlag`, `Setting`, `AccessToken`, `Progress`, `Assignment`, `Submission`, `Group`, `GroupMembership`, `BrandConfig`, and `CommunicationChannel`. Size: 30,795 (23,337). Port only the parts that the check suite reaches. Most of `Course#tabs_available`, `User#participating_*`, and the grants is reached.
6. **Page layout in `web`.** This piece is `app/views/layouts/*`, `app/views/shared/*`, `ApplicationController#js_env` with its controller concerns, `ApplicationHelper`, the brand CSS variables, and the course navigation. Every one of the 428 HTML actions renders it. Size: layouts and shared views 5,612 (4,158), `ApplicationController` and concerns 4,435 (3,324), helpers 10,045 (6,896). The parity gate is the `ENV` key-by-key diff from `architecture.md` unit 4.
7. **Feature flag evaluation in `policy` or `db`.** This piece is `lib/feature_flags` plus `config/feature_flags/*.yml`. `js_env` and many actions read flags. The `feature-flags` group owns only the API endpoints.
8. **File storage and uploads.** This piece is the upload preflight, the local `tmp/files` store with the attachment_fu path layout, `Attachment` creation, and file download with verifiers. The `files`, `submissions`, `discussions`, `inbox`, `quizzes`, `migrations`, and `users` (avatar) groups all upload files.
9. **Jobs and `Progress`.** The `jobs` crate and the `Progress` JSON. Content migrations, gradebook uploads, bulk updates, and SIS imports enqueue jobs and poll `/api/v1/progress/:id`.

## Route groups

There are 32 groups, sorted by size. "Files touching" counts the check-suite spec files that send at least one request to the group. "Primary" counts the files whose largest share of non-chrome requests goes to the group, with the check-suite examples in those files.

| Group | Actions | Requests | Files touching | Primary files / examples | Views | Ruby+ERB lines raw (code) | Depends on |
|---|---|---|---|---|---|---|---|
| assignments | 51 | 3447 | 184 | 32 / 654 | 43 | 22827 (13955) | discussions, outcomes-rubrics, quizzes, pages |
| quizzes | 93 | 1570 | 92 | 65 / 645 | 37 | 16209 (9478) | assignments, outcomes-rubrics, accounts, inbox |
| courses | 66 | 4474 | 243 | 29 / 855 | 53 | 14775 (10859) | users, modules, assignments, discussions |
| lti | 52 | 2151 | 151 | 25 / 350 | 2 | 14106 (8505) | assignments, groups-collab, dev-keys, dashboard |
| users | 82 | 2903 | 151 | 22 / 568 | 16 | 12263 (7174) | discussions, courses, calendar, accounts |
| outcomes-rubrics | 82 | 1236 | 34 | 17 / 452 | 11 | 11154 (6689) | assignments, quizzes, chrome, gradebook |
| auth | 60 | 656 | 41 | 21 / 275 | 31 | 10311 (6439) | users, groups-collab |
| accounts | 87 | 1212 | 45 | 19 / 506 | 21 | 10023 (6446) | discussions, users, eportfolios, chrome |
| discussions | 56 | 1730 | 72 | 11 / 380 | 1 | 9980 (6515) | assignments, accessibility |
| submissions | 50 | 2387 | 97 | 9 / 569 | 0 | 9050 (5933) | outcomes-rubrics, users, chrome |
| modules | 50 | 5285 | 203 | 29 / 922 | 11 | 8733 (6236) | quizzes, discussions, pages, lti |
| migrations | 54 | 706 | 26 | 13 / 267 | 4 | 7579 (4743) | outcomes-rubrics, courses, lti, assignments |
| groups-collab | 65 | 1268 | 60 | 15 / 337 | 15 | 7567 (4640) | courses, calendar, assignments, dashboard |
| calendar | 36 | 4067 | 44 | 21 / 631 | 4 | 6755 (4290) | dashboard, groups-collab |
| gradebook | 39 | 4760 | 92 | 48 / 883 | 10 | 5848 (4137) | assignments, grading-config, submissions, calendar |
| files | 87 | 3353 | 72 | 20 / 590 | 2 | 4892 (2874) | calendar, migrations |
| sis-jobs | 28 | 407 | 31 | 7 / 129 | 1 | 3905 (2042) | chrome |
| dashboard | 41 | 5394 | 124 | 45 / 696 | 13 | 3781 (2246) | discussions, users, calendar, pages |
| enrollments | 41 | 2195 | 103 | 10 / 393 | 4 | 3136 (1571) | courses, chrome, groups-collab, grading-config |
| inbox | 20 | 351 | 20 | 3 / 146 | 1 | 3031 (1697) | discussions, chrome, calendar |
| polls-ai | 31 | 157 | 7 | 7 / 100 | 3 | 2881 (1461) | modules, inbox |
| pages | 35 | 1296 | 45 | 21 / 510 | 6 | 2473 (1569) | assignments, modules, eportfolios |
| grading-config | 38 | 700 | 41 | 8 / 96 | 0 | 2314 (1370) | shared only |
| speedgrader | 10 | 873 | 37 | 12 / 221 | 7 | 2273 (1668) | submissions, outcomes-rubrics |
| chrome | 21 | 23219 | 482 | 1 / 2 | 3 | 2035 (1304) | shared only |
| dev-keys | 8 | 190 | 3 | 3 / 41 | 1 | 2008 (1135) | shared only |
| eportfolios | 25 | 201 | 3 | 3 / 50 | 7 | 1932 (1413) | shared only |
| audit | 17 | 264 | 10 | 5 / 102 | 0 | 1752 (917) | submissions, courses |
| pacing | 8 | 390 | 7 | 7 / 97 | 1 | 1664 (839) | calendar, chrome |
| accessibility | 8 | 922 | 8 | 7 / 109 | 0 | 1517 (894) | shared only |
| feature-flags | 14 | 1653 | 37 | 10 / 161 | 0 | 479 (185) | shared only |
| graphql | 2 | 9151 | 220 | 78 / 1329 | 1 | 30855 (18446) | most groups' models |

The `graphql` row counts all of `app/graphql` (30,668 raw lines), because the log does not show which operations run. The script reports only the 187-line controller for it. A dependency on a group means a dependency on the `db` and `policy` files that the group owns, not on its routes. The owning group lands those files first, or they land as a separate small change before the dependent group starts.

## What each group owns

Each entry lists the controllers, the tables that the group writes (its own models), the other tables it reads, the main ERB views, and the spec files that depend mostly on it. Every group also reads the core tables from shared piece 5. `route-actions.tsv` lists every action, and `route-spec-files.tsv` lists every spec file with its primary group.

- **chrome.** Controllers: `release_notes`, `conversations#unread_count`, `content_shares#unread_count`, `lti/platform_storage`, `info`, `errors`, `microfrontends_release_tag_override`, `horizon`, `plugins`, and the unrouted 404s. Writes: `error_reports`. Reads: `users` unread counters, `content_shares`, `plugin_settings`. `ReleaseNote` is backed by DynamoDB, which is off in this setup, so `release_notes#unread_count` returns 0 after the permission and role checks. Views: `lti/platform_storage/post_message_forwarding`, `plugins/show`. Specs: almost none alone (`spec/apis/v1/errors_api_spec.rb`), but 482 files need it.
- **feature-flags.** Controllers: `feature_flags`. Writes: `feature_flags`. Views: none. Specs: `spec/selenium/admin/admin_settings_tab_spec.rb`, `spec/selenium/admin/account_admin_settings_spec.rb`, 10 files, 161 examples.
- **grading-config.** Controllers: `grading_periods`, `grading_period_sets`, `grading_standards`, `grading_standards_api`, `grading_schemes_json`, `account_grading_settings`. Writes: `grading_periods`, `grading_period_groups`, `grading_standards`. Reads: `enrollment_terms`. Specs: `spec/apis/v1/grading_standards_api_spec.rb`, `spec/selenium/grades/grading_standards/*`.
- **dev-keys.** Controllers: `developer_keys`, `developer_key_account_bindings`, `scopes_api`. Writes: `developer_keys`, `developer_key_account_bindings`, `lti_tool_configurations`. Views: `developer_keys/index`. Specs: `spec/apis/v1/developer_keys_spec.rb`, `spec/selenium/admin/account_admin_developer_keys_spec.rb`.
- **accessibility.** Controllers: `accessibility`, `accessibility/course_scan`, `accessibility/preview`, `accessibility/issue_summary`, `accessibility/resource_scan`, `accessibility_issues`. Writes: `accessibility_resource_scans`, `accessibility_issues`. Reads: `wiki_pages`, `assignments`, `discussion_topics` (the content it scans). Specs: `spec/selenium/accessibility_checker/**`.
- **eportfolios.** Controllers: `eportfolios`, `eportfolio_categories`, `eportfolio_entries`, `eportfolios_api`. Writes: `eportfolios`, `eportfolio_categories`, `eportfolio_entries`. Reads: `submissions`, `user_profiles`. Views: `eportfolios/show`, `eportfolios/user_index`, and 5 partials. Specs: `spec/apis/v1/eportfolios_api_spec.rb`, `spec/selenium/rcs/eportfolios*_spec.rb`.
- **pacing.** Controllers: `course_paces`, `course_pacing/pace_contexts_api`, `blackout_dates`. Writes: `course_paces`, `course_pace_module_items`, `blackout_dates`. Reads: `enrollments`, `course_sections`. Views: `course_paces/index`. Specs: `spec/selenium/course_paces/*`.
- **audit.** Controllers: `grade_change_audit_api`, `authentication_audit_api`, `course_audit_api`. Reads only: `auditor_grade_change_records`, `auditor_authentication_records`, `auditor_course_records`. Specs: `spec/apis/v1/*_audit_api_spec.rb`.
- **polls-ai.** Controllers: `polling/*`, `ai_experiences`, `ai_conversations`, `smart_search`. Writes: `polling_polls`, `polling_poll_choices`, `polling_poll_sessions`, `polling_poll_submissions`, `ai_experiences`, `ai_conversations`. Views: `ai_experiences/{index,new,edit}`. Specs: `spec/apis/v1/polling/*`.
- **inbox.** Controllers: `conversations` (all actions except `unread_count`), `search`. Writes: `conversations`, `conversation_participants`, `conversation_messages`, `conversation_message_participants`. Reads: `enrollments`, `groups` (the recipient search). Views: `search/all_courses`. Specs: `spec/apis/v1/conversations_api_spec.rb`, `spec/apis/v1/search_api_spec.rb`.
- **sis-jobs.** Controllers: `sis_imports_api`, `sis_import_errors_api`, `sis_api`, `jobs`, `jobs_v2`, `progress`. Writes: `sis_batches`, `delayed_jobs`. Reads: `progresses`, `failed_jobs`. Views: `jobs/index`. Specs: `spec/apis/v1/jobs_v2_api_spec.rb`, `spec/apis/v1/sis_imports_api_spec.rb`.
- **enrollments.** Controllers: `sections`, `enrollments_api`, `terms`, `terms_api`, `temporary_enrollment_pairings_api`. Writes: `enrollments`, `course_sections`, `enrollment_terms`, `temporary_enrollment_pairings`. Views: `sections/show`, `terms_api/index`. Specs: `spec/apis/v1/enrollments_api_spec.rb`, `spec/apis/v1/sections_api_spec.rb`.
- **pages.** Controllers: `wiki_pages`, `wiki_pages_api`, `page_comments`. Writes: `wiki_pages`, `wikis`, `versions`. Views: `wiki_pages/{index,show,edit,revisions}`. Specs: `spec/apis/v1/pages_api_spec.rb`, `spec/selenium/block_content_editor/*`.
- **speedgrader.** Controllers: `gradebooks#speed_grader`, `gradebooks#speed_grader_settings`, `provisional_grades`, `anonymous_provisional_grades`, `moderation_set`, `rubric_assessments`. Writes: `moderated_grading_provisional_grades`, `moderated_grading_selections`, `rubric_assessments`. Views: `gradebooks/speed_grader` and the `shared/_rubric*` partials. Specs: `spec/selenium/grades/speedgrader/*`.
- **files.** Controllers: `files`, `folders`, `usage_rights`, `file_previews`, `media_objects`, `canvadoc_sessions`, `content_shares`. Writes: `attachments`, `folders`, `usage_rights`, `media_objects`, `content_shares`. Views: `files/show`. Specs: `spec/apis/v1/files_controller_api_spec.rb`, `spec/apis/v1/folders_controller_api_spec.rb`.
- **calendar.** Controllers: `calendars`, `calendar_events`, `calendar_events_api`, `appointment_groups`, `account_calendars_api`. Writes: `calendar_events`, `appointment_groups`, `appointment_group_contexts`. Reads: `assignments`, `groups`. Views: `calendars/show`, `calendar_events/{show,new}`. Specs: `spec/apis/v1/calendar_events_api_spec.rb`, `spec/selenium/calendar/*`.
- **dashboard.** Controllers: `planner`, `planner_notes`, `planner_overrides`, `history`, `favorites`, `course_nicknames`, and the dashboard actions of `users` (`user_dashboard`, `dashboard_cards`, `dashboard_sidebar`, `todo_items`, `activity_stream`, `missing_submissions`, and others). Writes: `planner_notes`, `planner_overrides`, `favorites`, `stream_item_instances`. Reads: `assignments`, `discussion_topics`, `calendar_events`, `stream_items`. Views: `users/user_dashboard`, `shared/_dashboard_card`, and 11 more. Specs: `spec/selenium/dashboard/**`, `spec/apis/v1/todo_items_api_spec.rb`.
- **gradebook.** Controllers: `gradebooks` (all actions except SpeedGrader), `gradebook_settings`, `custom_gradebook_columns_api`, `custom_gradebook_column_data_api`, `gradebook_filters_api`, `gradebook_uploads`, `gradebook_csvs`, `gradebook_history_api`, `late_policy`. Writes: `custom_gradebook_columns`, `custom_gradebook_column_data`, `gradebook_uploads`, `gradebook_filters`, `late_policies`, `submissions`. Reads: `grading_periods`, `grading_standards`, `versions`. Views: `gradebooks/grade_summary`, `gradebook_uploads/new`. Specs: `spec/selenium/grades/gradebook/*`, 48 files.
- **groups-collab.** Controllers: `groups`, `group_categories`, `group_memberships`, `collaborations`, `conferences`. Writes: `groups`, `group_categories`, `group_memberships`, `collaborations`, `collaborators`, `web_conferences`. Views: `groups/{index,show}`, `collaborations/index`, `conferences/index`. Specs: `spec/apis/v1/groups_api_spec.rb`, `spec/selenium/groups/*`.
- **migrations.** Controllers: `content_migrations`, `content_imports`, `content_exports`, `content_exports_api`, `migration_issues`, `master_courses/master_templates`, `epub_exports`. Writes: `content_migrations`, `content_exports`, `migration_issues`, `epub_exports`, `master_courses_*`. Views: `content_migrations/index`, `content_exports/index`. Specs: `spec/apis/v1/content_migrations_api_spec.rb`, `spec/apis/v1/master_courses/*`. The import job itself (`lib/cc`, `lib/canvas/migration`) is outside the size numbers.
- **modules.** Controllers: `context_modules`, `context_modules_api`, `context_module_items_api`, `module_assignment_overrides`, `conditional_release/rules`, `conditional_release/stats`. Writes: `context_modules`, `content_tags`, `context_module_progressions`, `conditional_release_rules`. Reads: `assignments`, `quizzes`, `wiki_pages`, `discussion_topics`, `attachments`. Views: `context_modules/index`, `context_modules/items_html`, and 9 partials. Specs: `spec/selenium/context_modules/**`, `spec/apis/v1/context_module*_spec.rb`.
- **submissions.** Controllers: `submissions_api`, `submissions`, `submission_comments_api`, `submission_comments`, `peer_reviews_api`, `submissions/previews`, `submissions/anonymous_previews`. Writes: `submissions`, `submission_comments`, `assessment_requests`, `content_participations`, `scores`. Reads: `rubric_assessments`. Specs: `spec/apis/v1/submissions_api_spec.rb`, `spec/apis/v1/peer_reviews_api_spec.rb`.
- **discussions.** Controllers: `discussion_topics`, `discussion_topics_api`, `discussion_entries`, `discussion_topic_users`, `announcements`, `announcements_api`, `external_feeds`. Writes: `discussion_topics`, `discussion_entries`, `discussion_entry_participants`, `discussion_topic_participants`, `external_feeds`. Views: `announcements/index`. Most discussion pages are GraphQL. Specs: `spec/apis/v1/discussion_topics_api_spec.rb`, `spec/apis/v1/announcements_api_spec.rb`.
- **accounts.** Controllers: `accounts`, `sub_accounts`, `admins`, `role_overrides`, `permissions_help`, `account_notifications`, `account_reports`, `brand_configs`, `shared_brand_configs`, `csp_settings`, `alerts`, `services_api`. Writes: `accounts`, `account_users`, `roles`, `role_overrides`, `account_notifications`, `account_reports`, `brand_configs`, `shared_brand_configs`. Views: `accounts/settings` and 20 partials. Specs: `spec/apis/v1/accounts_api_spec.rb`, `spec/apis/v1/roles_api_spec.rb`, `spec/selenium/admin/*`.
- **auth.** Controllers: `login`, `login/canvas`, `login/cas`, `login/ldap`, `login/saml`, `authentication_providers`, `pseudonyms`, `oauth2_provider`, `tokens`, `communication_channels`, `self_enrollments`. Writes: `pseudonyms`, `authentication_providers`, `access_tokens`, `communication_channels`, `user_observers`. Views: `login/canvas/new`, `authentication_providers/index`, and 29 more. Specs: `spec/apis/auth_spec.rb`, `spec/apis/v1/pseudonyms_api_spec.rb`, `spec/apis/v1/authentication_providers_api_spec.rb`.
- **outcomes-rubrics.** Controllers: `outcome_results`, `outcome_groups_api`, `outcomes_api`, `outcomes`, `outcome_imports_api`, `outcome_proficiency_api`, `outcomes_academic_benchmark_import_api`, `lmgb_user_details`, `learning_mastery_gradebook_settings_api`, `rubrics`, `rubrics_api`, `rubric_associations`, `live_assessments/*`. Writes: `learning_outcomes`, `learning_outcome_groups`, `learning_outcome_results`, `outcome_imports`, `outcome_proficiencies`, `rubrics`, `rubric_associations`. Views: `outcomes/{index,show}`, `rubrics/{index,show}`. Specs: `spec/apis/v1/outcome_groups_api_spec.rb`, `spec/apis/v1/rubrics_api_spec.rb`.
- **users.** Controllers: `users` (all actions except dashboard), `profile`, `user_lists`, `custom_data`, `notification_preferences`, `page_views`, `user_observees`, `observer_alerts_api`, `observer_alert_thresholds_api`, `observer_pairing_codes_api`, `comm_messages_api`, `messages`. Writes: `users`, `user_profiles`, `custom_data`, `notification_policies`, `observer_alerts`, `observer_alert_thresholds`, `observer_pairing_codes`, `user_services`. Reads: `page_views`, `messages`. Views: `profile/show`, `users/show`, and 14 more. Specs: `spec/apis/v1/users_api_spec.rb`, `spec/selenium/profile/profile_spec.rb`. The `users#set_custom_color` action (1,090 requests from 59 files) is here.
- **lti.** Controllers: `lti/lti_apps`, `external_tools`, `lti_api`, `lti/ims/*`, `lti/tool_proxy`, `lti/originality_reports_api`, `lti/plagiarism_assignments_api`, `lti/users_api`, `lti/tool_default_icon`, `lti/asset_processor_launch`, `lti/eula_launch`, `test/mock_lti`. Writes: `context_external_tools`, `context_external_tool_placements`, `lti_resource_links`, `lti_tool_proxies`, `originality_reports`. Views: `lti/tool_default_icon/show`. External tool launches render `lti/*` layouts from shared piece 6. Specs: `spec/apis/lti/originality_reports_api_spec.rb`, `spec/apis/v1/external_tools_api_spec.rb`.
- **courses.** Controllers: `courses` (all actions except `activity_stream_summary`), `context`, `tabs`, `syllabus_api`, `course_tag_conversion`. Writes: `courses`, `asset_user_accesses`, `post_policies`, `master_courses_master_templates`. Reads: everything that course settings and the roster show. Views: `courses/{show,settings,index}`, `context/roster`, and the partials they render. Specs: `spec/apis/v1/courses_api_spec.rb`, `spec/selenium/people/*`. The course home page is the most-reached HTML page after the dashboard.
- **quizzes.** Controllers: `quizzes/*` (20 controllers), `quizzes_next/quizzes_api`, `question_banks`, `assessment_questions`. Writes: `quizzes`, `quiz_questions`, `quiz_groups`, `quiz_submissions`, `quiz_submission_events`, `quiz_statistics`, `assessment_question_banks`, `assessment_questions`. Views: `quizzes/quizzes/{show,new,take_quiz}` and the partials they render. Specs: `spec/apis/v1/quizzes/*`, `spec/selenium/quizzes/*`, 65 files. This group needs the classic quiz grader (`Quizzes::SubmissionGrader`) and the question types.
- **assignments.** Controllers: `assignments`, `assignments_api`, `assignment_groups`, `assignment_groups_api`, `assignment_overrides`, `learning_object_dates`, `external_content`, `assignment_extensions`. Writes: `assignments`, `assignment_groups`, `assignment_overrides`, `assignment_override_students`, `score_statistics`. Views: `assignments/{show,new_index,edit,syllabus}` and the partials they render. Specs: `spec/selenium/assignments/*`, `spec/apis/v1/assignment_overrides_spec.rb`. This group is the largest because it owns the assignment model logic (visibility, overrides, and due dates) and `Api::V1::Assignment` together.
- **graphql.** Controllers: `graphql`. Writes and reads: the tables of most other groups, through `app/graphql/types` and `app/graphql/mutations`. Specs: `spec/selenium/context_modules_v2/*`, `spec/selenium/discussions/*`, 78 files. Split this group by operation once `operationName` is in the log. Each operation can then move to the group that owns its type.

## Landing order

The order follows three rules. Build the shared pieces first. Land groups with no group dependencies next, smallest first, to prove the pipeline. Then land the groups that cover the most remaining examples.

1. Shared pieces 1 to 9, in the order listed. Gate: unit 4 of `architecture.md`.
2. `chrome` (21 actions). Every selenium page needs it. It covers almost no examples alone.
3. `feature-flags`, `grading-config`, `dev-keys`, `accessibility`. These four are small, have no group dependencies, and are mostly JSON.
4. After those five, land groups by marginal coverage: `accounts`, `outcomes-rubrics`, `enrollments`, `quizzes`, `discussions`, `modules`, `lti`, `pages`, `files`, `auth`, `courses`, `calendar`, `users`, `graphql`, `assignments`, `dashboard`, `groups-collab`, `sis-jobs`, `submissions`, `gradebook`, `migrations`, `speedgrader`, `inbox`, `audit`, `polls-ai`, `pacing`, `eportfolios`.

A spec file counts as covered when every group that it sends requests to is in Rust. The table shows the cumulative coverage after each step.

| After | Check-suite examples covered | Share |
|---|---|---|
| `chrome` and the 4 small groups (5 groups) | 132 | 1.0% |
| + `accounts` through `discussions` (10 groups) | 2,008 | 15.0% |
| + `modules` through `users` (18 groups) | 4,330 | 32.4% |
| + `graphql` through `dashboard` (21 groups) | 6,927 | 51.8% |
| + `groups-collab` through `migrations` (26 groups) | 11,501 | 86.0% |
| all 32 groups | 13,066 | 97.7% |

The remaining 310 examples (2.3%) are in the 21 files that send no request. They pass already. The first five groups cover 1.0% because the average spec file touches several groups. 447 of 623 files touch two or more groups other than `chrome`. If you pick the five groups that cover the most examples instead (`accounts`, `outcomes-rubrics`, `enrollments`, `quizzes`, `discussions`, after `chrome`), they cover 1,787 examples (13.4%). Those five groups are 50,502 raw lines, compared with 8,353 raw lines for the small five.

Coverage here is counted per file, so these numbers are a lower bound. One example often needs fewer groups than its whole file. Per-example traffic would raise the early numbers. To get it, log the example id in the proxy.

## Size estimate

These totals count Ruby and ERB lines that the check suite reaches directly. The number in parentheses counts code lines only.

| Part | Raw lines | Code lines |
|---|---|---|
| 32 route groups: controllers, views, owned models, and serializers | 207,440 | 129,358 |
| Shared pieces: core models, API helpers, core serializers, layout, `ApplicationController`, helpers | 56,288 | 41,801 |
| Models that groups name but no group owns (79 models) | 19,930 | 13,293 |
| `app/graphql` | 30,668 | 18,312 |
| **Direct total** | **314,326** | **202,764** |

The direct total leaves out code that the models call. That code is `lib/` outside `lib/api` (89,530 raw lines), `app/services` (17,196), `app/presenters` (3,347), and the in-repo gems under `gems/` (54,035). Together these are 164,108 raw lines. Only part of them is reached. Examples are the content migration importers, `canvas_sanitize`, the SIS importer, and `AdheresToPolicy`. My estimate is that the port covers 200,000 to 300,000 lines of Ruby code (guess, from the direct count plus a third to a half of the transitive code). The hard ceiling is about 480,000 raw lines. For comparison, all of `app/controllers` plus `app/models` is 244,215 raw lines, so the check suite reaches most of Canvas's Rails code. The port does not get smaller by following the check suite.

The biggest risks to these numbers are below.

- **GraphQL.** The `graphql` group is one row with 30,668 raw lines, and it touches 220 files. It needs a Rust GraphQL server whose schema matches the one that the frontend queries.
- **`js_env` and the layout.** Every HTML page depends on the `ENV` JSON matching key by key. The size table counts the layout once in the shared pieces. Each page also adds its own `js_env` keys in its controller action.
- **Model logic.** Assignment visibility, override and due-date resolution, grade calculation (`GradeCalculator`), and the quiz grader each sit behind many actions. Each one must match Rails exactly.
