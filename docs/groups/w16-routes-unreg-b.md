# w16 routes-unreg-b

Rails routes Rust never registered, controllers M through Z
(route-coverage.tsv from 4da44dd6092: 164 rows, 72 defined
controller#actions). Slot 7.

## Commits

| SHA | What |
|---|---|
| a0ff62d7c47 | shared: `web_not_found`, `cache_buster_after_action`, `offline_web_export_enabled`, visibility for `parts_snapshot`, `serialize_epub_export`, `bedrock_creds_missing`; gate 1 scripts in `rust/scripts/routes-unreg-b/` |
| 5fa86ad4ef8 | security#jwks (lti, services, oauth2), openid-configuration 401s, oauth_proxy#redirect_proxy |
| 041080a4d68, 14e1872d3ef | web_zip_exports index/show (missing export: Rails' NoMethodError 500 + ErrorReport), courses#notebook 404 |
| 30233d3a38c | progress#cancel (owner only) |
| 71e6a7ded36 | sis_imports index/show and sub_accounts#show outside /api |
| d7c753aadc0 | tokens#activate |
| 88693055829 | terms PATCH (web form), temporary enrollment pairings index/new/destroy |
| eeb938ae0df | search#recipients at /conversations/find_recipients |
| 6df3559075e | messages#show page; messages index crumbs |
| 270308e2c07 | smart_search log and index_status |

## Gates

- Gate 1 (`rust/scripts/routes-unreg-b/run.sh`, HTTP and full DB row
  diff, logged out and unauthorized cases): b1 60/60, b2 (seed_tep.rb)
  63/63, b3 81/81, b4 59/59 identical.
- Gate 4 (own target dir, progress#cancel owner check removed): 11 diffs
  in b1, so gate 1 catches the missing auth check.
- Gate 2, external and rust: progress_api, smart_search_api, tokens_api,
  terms_api, sis_imports_api, and selenium notifications, accounts,
  temporary_enrollment, account_admin_sis_imports, admin_sub_accounts,
  account_admin_terms, offline_contents. Rust equals external on every
  file. Failing in both modes (environment): smart_search_api :60 :83
  :100, sis_imports_api :901.
- write-safety check.py: 0 fallbacks after a write.

## Fallback( counts (touched files)

354 before, 389 after. The rise is all in routes that were not
registered before (every request went to Rails): security.rs +12,
notebook.rs +3, web_zip_exports.rs +3, smart_search.rs +3, tokens.rs +4,
1-2 in each other file. Each is a case still left to Rails: HTML 404
pages, the feature-disabled 404 template, login redirects, bad redirect
state, the openid-configuration body, token validation saves.

## Left, and why

- grading_standards what_if_grades: needs GradeCalculator with what-if
  scores.
- sections#users: the route is bound to courses#users.
- search#all_courses, the rubrics API: need full Course and Rubric
  as_json. The /rubrics* rows are registered via `every_method()`;
  rust_routes.py can't see them (false negatives).
- plugins: the plugin registry isn't ported.
- External services: microsoft_sync, kaltura, translation, study_assist,
  users#external_tool (LTI launch), oauth_success (Google Drive).
- support_helpers, test/mock_lti: dev and support only.
- messages#create: incoming mail.
- one_time_passwords: random codes.
- pseudonyms confirm_change_password, edit, new, show.
- rubric_assessment_imports and the rubric writes.

## Notes

- The diff output is Rails first (`R:`), Rust second (`S:`).
- Copy files into the shared checkout and run commit-paths.sh in the same
  command: other workers' copies overwrote 5 of mine between a copy and
  a later snapshot. Requests whose owner dies still land.
