# Wave 27 Rake inventory

At f8f61656ae6, the test web container's `bundle exec rake -W` and the
RSpec declarations in `lib/tasks/rspec.rake` give 86 distinct Canvas tasks,
including generated spec selectors. Of these, 13 are JS-only or migration
and test database work. The other 73 start without a Rust CLI.

The 21 files under `lib/tasks` include the i18nliner processor and the
Stormbreaker loader. The latter loads an installed gem in CI
(`Jenkinsfile.axe:121`). The only tracked gem task file is i18n.
No SIS, analytics, account report or jobs namespace was registered.
The standalone canvas_stringex gem runs refresh_db from its test.sh.
Framework tasks and gem-local test Rakefiles are outside the Canvas CLI.

## Task references

Paths are relative to the repository root. References include prerequisites,
build graph edges, comments, specs and operator instructions. A dash means
no literal caller was found. Dynamic RSpec selectors share their declaration.
The deployment comment on brand_configs:generate_and_upload_all identifies
the job server as its caller. No shared harness changes are required.

| Task | Definition | References |
|---|---|---|
| `brand_configs:generate_and_upload_all` | lib/tasks/brand_configs.rake:22 | — |
| `brand_configs:write` | lib/tasks/brand_configs.rake:6 | lib/tasks/brand_configs.rake:14, lib/tasks/brand_configs.rake:24, lib/tasks/canvas.rake:41 |
| `canvas:cdn:upload_to_s3` | lib/tasks/canvas/cdn.rake:6 | — |
| `canvas:compile_assets` | lib/tasks/canvas.rake:25 | Dockerfile.jenkins.webpack-runner:28, Dockerfile.production:75, build/Dockerfile.template:97, build/README.md:98, build/new-jenkins/library/vars/buildDockerImageStage.groovy:298, db/migrate/937157303960263479_regenerate_brand_files_based_on_new_defaults_predeploy.rb:38, doc/docker/developing_with_docker.md:383, doc/i18n.md:99, doc/ui/working_with_webpack.md:102, inst-cli/doc/docker/developing_with_docker.md:328, lib/tasks/canvas.rake:96, script/nuke_node.sh:13, spec/models/brand_config_spec.rb:310 |
| `canvas:compile_assets_dev` | lib/tasks/canvas.rake:91 | script/common/canvas/build_helpers.sh:19, script/install_assets.sh:22 |
| `canvas:quizzes:create_event_partitions` | lib/tasks/canvas/quizzes.rake:64 | — |
| `canvas:quizzes:dump_events` | lib/tasks/canvas/quizzes.rake:26 | — |
| `canvas:quizzes:generate_events_from_snapshots` | lib/tasks/canvas/quizzes.rake:6 | — |
| `canvas:seed_consul` | lib/tasks/canvas.rake:116 | doc/docker/consul.md:12, doc/docker/consul.md:23 |
| `canvas:seed_vault` | lib/tasks/canvas.rake:132 | doc/docker/vault.md:18 |
| `canvas:upload_sentry_sourcemaps` | lib/tasks/canvas.rake:100 | — |
| `ci:disable_structure_dump` (excluded) | lib/tasks/ci.rake:11 | — |
| `ci:discard_past_quiz_event_partitions` | lib/tasks/ci.rake:22 | — |
| `ci:prepare_test_shards` (excluded) | lib/tasks/ci.rake:5 | — |
| `ci:reset_database` (excluded) | lib/tasks/ci.rake:15 | build/new-jenkins/docker-compose-setup-databases.sh:10 |
| `coverage:report` | lib/tasks/coverage_report.rake:24 | Jenkinsfile.coverage:105 |
| `css:compile` | lib/tasks/css.rake:11 | lib/tasks/canvas.rake:42 |
| `css:styleguide` | lib/tasks/css.rake:5 | Dockerfile.jenkins.final:19, build/new-jenkins/linters/run-gergich-linters.sh:74, lib/tasks/canvas.rake:43 |
| `db:clear_ignored_columns` | lib/tasks/db.rake:23 | spec/lib/tasks/db_rake_spec.rb:191, spec/lib/tasks/db_rake_spec.rb:192, spec/lib/tasks/db_rake_spec.rb:237 |
| `db:configure_account_name` | lib/tasks/db_load_data.rake:193 | — |
| `db:configure_admin` | lib/tasks/db_load_data.rake:86 | — |
| `db:configure_default_settings` | lib/tasks/db_load_data.rake:182 | — |
| `db:configure_statistics_collection` | lib/tasks/db_load_data.rake:151 | lib/tasks/db_load_data.rake:174 |
| `db:create_default_accounts` | lib/tasks/db_load_data.rake:74 | — |
| `db:create_user` | lib/tasks/db_create_data.rake:5 | — |
| `db:evaluate_notification_templates` | lib/tasks/db_load_data.rake:45 | — |
| `db:generate_data` | lib/tasks/db_load_data.rake:188 | — |
| `db:generate_security_key` | lib/tasks/db_load_data.rake:24 | — |
| `db:get_ignored_columns` | lib/tasks/db.rake:30 | spec/lib/tasks/db_rake_spec.rb:147, spec/lib/tasks/db_rake_spec.rb:148, spec/lib/tasks/db_rake_spec.rb:236 |
| `db:initial_setup` | lib/tasks/db_load_data.rake:223 | doc/docker/developing_with_docker.md:91, rust/bench/README.md:58, rust/bench/seed/build.sh:2, rust/bench/seed/build.sh:21, rust/bench/seed/seed.rb:7, script/common/canvas/build_helpers.sh:96, script/docker_pull_image.sh:39 |
| `db:load_environment` | lib/tasks/db_load_data.rake:34 | lib/tasks/db_load_data.rake:41 |
| `db:load_initial_data` | lib/tasks/db_load_data.rake:218 | lib/tasks/db_load_data.rake:229, lib/tasks/db_nuke.rake:30 |
| `db:load_notifications` | lib/tasks/db_load_data.rake:60 | app/messages/_notes.txt:2, spec/selenium/helpers/notifications_common.rb:51 |
| `db:migrate:predeploy` (excluded) | lib/tasks/canvas.rake:190 | lib/tasks/canvas.rake:229, lib/tasks/db.rake:11 |
| `db:nuke` | lib/tasks/db_nuke.rake:4 | lib/tasks/db_nuke.rake:8 |
| `db:pending_migrations` (excluded) | lib/tasks/canvas.rake:159 | lib/tasks/canvas.rake:229 |
| `db:reset_encryption_key_hash` | lib/tasks/db_load_data.rake:39 | gems/canvas_security/lib/canvas_security.rb:357 |
| `db:set_ignored_columns` | lib/tasks/db.rake:39 | spec/lib/tasks/db_rake_spec.rb:28, spec/lib/tasks/db_rake_spec.rb:29, spec/lib/tasks/db_rake_spec.rb:235 |
| `db:skipped_migrations` (excluded) | lib/tasks/canvas.rake:173 | lib/tasks/canvas.rake:229 |
| `db:test:reset` (excluded) | lib/tasks/canvas.rake:203 | .claude/skills/squash-migrations/SKILL.md:38, .claude/skills/squash-migrations/SKILL.md:45, db/migrate/20101201000099_validate_migration_integrity.rb:46, db/migrate/99999999999999999999_ensure_test_db_empty.rb:37, gems/canvas_security/lib/canvas_security.rb:346 |
| `default` | lib/tasks/rspec.rake:37 | — |
| `doc:api` | lib/tasks/docs.rake:94 | Dockerfile.jenkins.final:19, build/new-jenkins/linters/run-gergich-linters.sh:74, doc/api/README.md:101, doc/api/fulldoc/html/api_scopes/scope_mapper_template.erb:23, lib/tasks/canvas.rake:44, script/lint_commit_message:138 |
| `doc:openapi` | lib/tasks/openapi.rake:27 | doc/api/README.md:111, lib/swagger_yard/open_api_generator.rb:26, lib/tasks/openapi.rake:26, spec/lib/tasks/openapi_rake_spec.rb:21, spec/lib/tasks/openapi_rake_spec.rb:40, spec/lib/tasks/openapi_rake_spec.rb:74, spec/lib/tasks/openapi_rake_spec.rb:266 |
| `graphql:schema` | lib/tasks/graphql.rake:5 | Jenkinsfile:228, build/new-jenkins/linters/run-gergich-graphql-schema.sh:6, build/new-jenkins/linters/run-gergich-graphql-schema.sh:31, build/new-jenkins/linters/run-gergich-linters.sh:34, build/new-jenkins/linters/run-gergich-linters.sh:37, build/new-jenkins/linters/run-ts-type-check.sh:17, ui/shared/graphql-query-mock/index.js:26, ui/shared/graphql-query-mock/index.js:83 |
| `i18n:autoimport` | gems/i18n_tasks/lib/tasks/i18n.rake:345 | — |
| `i18n:check` | gems/i18n_tasks/lib/tasks/i18n.rake:55 | bin/wip_open_source_lint.sh:25, build/new-jenkins/linters/run-gergich-linters.sh:42, doc/i18n.md:108, doc/i18n.md:144, doc/ui/working_with_webpack.md:112, gems/i18n_tasks/lib/tasks/i18n.rake:82, package.json:401 |
| `i18n:check_js` | gems/i18n_tasks/lib/tasks/i18n.rake:80 | gems/i18n_tasks/lib/tasks/i18n.rake:56 |
| `i18n:check_rb` | gems/i18n_tasks/lib/tasks/i18n.rake:62 | gems/i18n_tasks/lib/tasks/i18n.rake:56 |
| `i18n:export` | gems/i18n_tasks/lib/tasks/i18n.rake:186 | doc/i18n.md:111 |
| `i18n:extract` | gems/i18n_tasks/lib/tasks/i18n.rake:90 | Jenkinsfile:531, Jenkinsfile:540, build/new-jenkins/library/vars/buildDockerImageStage.groovy:298, build/new-jenkins/linters/run-misc-js-checks.sh:12, build/new-jenkins/package-translations/README.md:10, build/new-jenkins/package-translations/sync-translations.sh:18, doc/i18n.md:99, doc/i18n.md:109, doc/i18n.md:143, doc/i18n.md:162, gems/i18n_tasks/lib/tasks/i18n.rake:108, gems/i18n_tasks/lib/tasks/i18n.rake:112, gems/i18n_tasks/lib/tasks/i18n.rake:113, gems/i18n_tasks/lib/tasks/i18n.rake:250, package.json:402, packages/canvas-media/package.json:10, packages/canvas-rce/package.json:27 |
| `i18n:extract_js` | gems/i18n_tasks/lib/tasks/i18n.rake:107 | gems/i18n_tasks/lib/tasks/i18n.rake:91, gems/i18n_tasks/lib/tasks/i18n.rake:118 |
| `i18n:generate` | gems/i18n_tasks/lib/tasks/i18n.rake:114 | doc/i18n.md:110, gems/i18n_tasks/lib/tasks/i18n.rake:111 |
| `i18n:generate_js` | gems/i18n_tasks/lib/tasks/i18n.rake:117 | doc/i18n.md:113, doc/ui/working_with_webpack.md:99, lib/tasks/canvas.rake:48, lib/tasks/canvas.rake:52 |
| `i18n:generate_lolz` | gems/i18n_tasks/lib/tasks/i18n.rake:137 | doc/i18n.md:114, doc/i18n.md:120 |
| `i18n:i18n_environment` | gems/i18n_tasks/lib/tasks/i18n.rake:50 | — |
| `i18n:import` | gems/i18n_tasks/lib/tasks/i18n.rake:293 | doc/i18n.md:112 |
| `i18n:lock` | gems/i18n_tasks/lib/tasks/i18n.rake:394 | doc/i18n.md:115, gems/i18n_tasks/lib/tasks/i18n.rake:400 |
| `js:gulp_rev` (excluded) | lib/tasks/js.rake:42 | lib/tasks/canvas.rake:41, lib/tasks/canvas.rake:42, lib/tasks/canvas.rake:46, lib/tasks/canvas.rake:58, lib/tasks/canvas.rake:62 |
| `js:webpack_development` (excluded) | lib/tasks/js.rake:7 | doc/docker/developing_with_docker.md:384, inst-cli/doc/docker/developing_with_docker.md:329, lib/tasks/canvas.rake:58, lib/tasks/js.rake:12 |
| `js:webpack_production` (excluded) | lib/tasks/js.rake:16 | lib/tasks/canvas.rake:62, lib/tasks/js.rake:21 |
| `js:yarn_install` (excluded) | lib/tasks/js.rake:25 | lib/tasks/canvas.rake:45, lib/tasks/canvas.rake:47, lib/tasks/canvas.rake:53, script/common/canvas/build_helpers.sh:116 |
| `lint:render_json` | lib/tasks/canvas.rake:145 | lib/tasks/canvas.rake:150, lib/tasks/canvas.rake:152 |
| `lti:local_vs_binding_diffs` | lib/tasks/lti/registrations.rake:17 | lib/tasks/lti/registrations.rake:11, lib/tasks/lti/registrations.rake:12, spec/lib/tasks/lti/registrations_spec.rb:20, spec/lib/tasks/lti/registrations_spec.rb:23, spec/lib/tasks/lti/registrations_spec.rb:41, spec/lib/tasks/lti/registrations_spec.rb:46, spec/lib/tasks/lti/registrations_spec.rb:93, spec/lib/tasks/lti/registrations_spec.rb:98, spec/lib/tasks/lti/registrations_spec.rb:105, spec/lib/tasks/lti/registrations_spec.rb:140, spec/lib/tasks/lti/registrations_spec.rb:159, spec/lib/tasks/lti/registrations_spec.rb:179 |
| `remove_schema_sig` | lib/tasks/remove_schema_sig.rake:12 | — |
| `remove_schema_signature` | lib/tasks/remove_schema_sig.rake:4 | — |
| `spec` | lib/tasks/rspec.rake | gems/lti-advantage/README.md:29 |
| `spec:controllers` | lib/tasks/rspec.rake | — |
| `spec:coverage` | lib/tasks/rspec.rake | — |
| `spec:db:fixtures:load` (excluded) | lib/tasks/rspec.rake:145 | — |
| `spec:doc` | lib/tasks/rspec.rake | — |
| `spec:helpers` | lib/tasks/rspec.rake | — |
| `spec:lib` | lib/tasks/rspec.rake | — |
| `spec:models` | lib/tasks/rspec.rake | — |
| `spec:plugin_doc` | lib/tasks/rspec.rake | — |
| `spec:plugin_non_parallel` | lib/tasks/rspec.rake | — |
| `spec:plugins:rspec_on_rails` | lib/tasks/rspec.rake | — |
| `spec:selenium` | lib/tasks/rspec.rake | — |
| `spec:selenium_non_parallel` | lib/tasks/rspec.rake:96 | — |
| `spec:server:restart` | lib/tasks/rspec.rake:184 | — |
| `spec:server:start` | lib/tasks/rspec.rake:162 | — |
| `spec:server:status` | lib/tasks/rspec.rake:187 | — |
| `spec:server:stop` | lib/tasks/rspec.rake:173 | — |
| `spec:services` | lib/tasks/rspec.rake | — |
| `spec:statsetup` | lib/tasks/rspec.rake:136 | lib/tasks/rspec.rake:41 |
| `spec:views` | lib/tasks/rspec.rake | — |
| `spec:wipedb` (excluded) | lib/tasks/rspec.rake:84 | — |

## Rails runner sites

The following file and line index includes inline commands, piped seeds,
wrapper definitions, comments and diagnostic matches. Paths below rust/scripts
are relative to that directory. The coordinator owns the gate switch.
Docker Compose documents two DynamoDB initializers. The build helper checks
the Active Record connection. The fault gate checks Rails boot.

- `docker-compose/dynamodb.override.yml:4,5`
- `a11y/check_diff.sh:17`
- `a11y/ruby_check.rb:3`
- `accessibility/gen-rules.rb:4`
- `accessibility/http_setup.rb:1`
- `accounts-a/run.sh:21`
- `accounts-lazy/run.sh:19`
- `accounts-shell/run.sh:21`
- `accounts-users/run.sh:16`
- `accounts/http_diff.sh:33`
- `accounts/w14_side.sh:18`
- `activity/diff.sh:28,36`
- `anon/http_diff.sh:18`
- `assignments-show/quiz_lti/run.sh:10`
- `assignments-show/run.sh:9,17`
- `assignments/a2_peer_review/http_diff.sh:11`
- `assignments/annotation/http_diff.sh:9`
- `assignments/api_order_due_at/http_diff.sh:9`
- `assignments/blueprint_pages/http_diff.sh:9`
- `assignments/classic_student/http_diff.sh:9`
- `assignments/complex_params/http_diff.sh:9`
- `assignments/create_course_tz/http_diff.sh:9,15`
- `assignments/create_notifications/http_diff.sh:9,15,17`
- `assignments/create_post_to_sis/http_diff.sh:9,15`
- `assignments/default_tool/http_diff.sh:9,16`
- `assignments/delete_peer_review/http_diff.sh:9,15`
- `assignments/destroys/http_diff.sh:9,15`
- `assignments/discussion_sub_asg/http_diff.sh:9`
- `assignments/edit_deleted_group_set/http_diff.sh:9`
- `assignments/edit_grading_standard/http_diff.sh:9`
- `assignments/edit_mod_prefill/http_diff.sh:11`
- `assignments/grading_standard/http_diff.sh:9,15`
- `assignments/group_category_update/http_diff.sh:9,15`
- `assignments/group_web_create/http_diff.sh:9,15`
- `assignments/groups_grading_periods/http_diff.sh:9`
- `assignments/immersive_reader/http_diff.sh:9,16`
- `assignments/index_grading_periods/http_diff.sh:9`
- `assignments/locked/http_diff.sh:9`
- `assignments/moderated_publish/http_diff.sh:9,15`
- `assignments/module_tag_update/http_diff.sh:9,15`
- `assignments/other_root_pages/http_diff.sh:9`
- `assignments/override_validation/http_diff.sh:9`
- `assignments/peer_review_crud/http_diff.sh:9`
- `assignments/peer_reviews_page/http_diff.sh:9`
- `assignments/quiz_lti/http_diff.sh:9,15`
- `assignments/run.sh:11,13,17,18`
- `assignments/run_blueprint.sh:9`
- `assignments/show_account_rubric/http_diff.sh:9`
- `assignments/show_cr/http_diff.sh:9`
- `assignments/show_flash/http_diff.sh:9`
- `assignments/show_group_filter/http_diff.sh:9`
- `assignments/show_module_locked/http_diff.sh:9`
- `assignments/show_outcome_rubric/http_diff.sh:9`
- `assignments/show_reupload/http_diff.sh:9`
- `assignments/show_rqd_grade/http_diff.sh:9,16`
- `assignments/show_rubric/http_diff.sh:9`
- `assignments/sub_asg/http_diff.sh:9`
- `assignments/syllabus/http_diff.sh:9`
- `assignments/teacher_can_submit/http_diff.sh:9`
- `assignments/unauthorized_pages/http_diff.sh:9`
- `assignments/w13/run.sh:9,17`
- `assignments/w14/run.sh:9,17`
- `assignments/w15/grp_ov/run.sh:8,11`
- `assignments/w15/run.sh:9,17`
- `assignments/w16/run.sh:9,17`
- `assignments/w16a_404/http_diff.sh:9`
- `assignments/w16a_versions/http_diff.sh:9`
- `assignments/w16tail/run.sh:12,20`
- `assignments/w16tail2/run.sh:11,19`
- `assignments/web_create/http_diff.sh:8`
- `audit/run_http_diff.sh:22,24`
- `audit/w15/run.sh:9,20`
- `audit/w16/run.sh:9,20`
- `auth-a/gate1.sh:10`
- `auth-admin-routes/batch2_diff.py:53,58`
- `auth-admin-routes/batch3_diff.py:52,57`
- `auth-admin-routes/consul_diff.py:104`
- `auth-admin-routes/gate_batch1.sh:20,27`
- `auth-admin-routes/inst_access_diff.py:67,72`
- `auth/http_diff.sh:34`
- `blueprint-fallbacks/http_diff.sh:22`
- `brand-theme/rails_only.sh:11`
- `brand-theme/side.sh:18`
- `calendar-a/pages_diff.py:54`
- `calendar-dash/run.sh:18`
- `calendar-notify/run.sh:18`
- `calendar-w24/run.sh:18`
- `calendar/http_diff.sh:18,33`
- `chrome/http-diff.sh:13`
- `chrome/http_setup.rb:1`
- `courses-a/run.sh:21`
- `courses-groups/pagediff.py:19`
- `courses-groups/w13-categories/http_diff.py:29`
- `courses-groups/w13-claim/http_diff.py:18`
- `courses-groups/w13-copy/http_diff.py:25`
- `courses-groups/w13-nav-links/http_diff.py:38`
- `courses-groups/w14-batch/http_diff.py:27`
- `courses-groups/w14-conclude/http_diff.py:26`
- `courses-groups/w14-difftag/http_diff.py:29`
- `courses-groups/w14-enroll-accept/http_diff.py:31`
- `courses-groups/w14-homeroom/http_diff.py:62`
- `courses-groups/w14-settings-api/http_diff.py:29`
- `courses-groups/w14-settings-form/http_diff.py:58`
- `courses-groups/w14-syllabus/http_diff.py:26`
- `courses/http_diff.sh:29,37`
- `courses/w10-copy/http_diff.sh:22`
- `courses/w10-create/http_diff.sh:22`
- `courses/w10-roster/http_diff.sh:22`
- `courses/w10-student-view/http_diff.sh:22`
- `courses/w10-update/http_diff.sh:22`
- `courses/w11-alerts/http_diff.sh:22`
- `courses/w11-copy-post/http_diff.sh:22`
- `courses/w11-home/http_diff.sh:22`
- `courses/w11-unenroll/http_diff.sh:22`
- `courses/w12-blueprint/http_diff.sh:18`
- `courses/w12-comingup/http_diff.py:16`
- `courses/w12-conclude/http_diff.sh:18`
- `courses/w12-delete/http_diff.py:16`
- `courses/w12-details/http_diff.sh:18`
- `courses/w12-enroll/http_diff.py:16`
- `courses/w12-feed/http_diff.py:14`
- `courses/w12-feedback/http_diff.sh:18`
- `courses/w12-invite/http_diff.py:16`
- `courses/w12-modprog/http_diff.sh:18`
- `courses/w12-p5/http_diff.py:16`
- `courses/w12-ping/http_diff.py:15`
- `courses/w12-progress/http_diff.sh:18`
- `courses/w12-recalc/http_diff.sh:18`
- `courses/w12-reload/http_diff.sh:22`
- `courses/w12-reset/http_diff.py:14`
- `courses/w12-reset/http_diff.sh:31`
- `courses/w12-restore/http_diff.sh:18`
- `courses/w12-roster-user/http_diff.sh:18`
- `courses/w12-selrel/http_diff.sh:18`
- `courses/w12-syllabus/http_diff.sh:18`
- `courses/w12-tail/http_diff.py:17`
- `courses/w12-webjson/http_diff.sh:18`
- `courses/w12-wiki/http_diff.sh:18`
- `courses/w7-settings/http_diff.sh:24`
- `courses/w8-settings/http_diff.sh:24`
- `courses/w9-home/http_diff.sh:24`
- `cp12-fixup/esc_diff.sh:15`
- `cp12-real/http_diff.sh:6`
- `cp18-tail/run.sh:19`
- `cp8-fix/http_diff.sh:16`
- `dashboard/http_diff.sh:11`
- `dev-keys/gen-scopes.rb:1`
- `dev-keys/gen-scopes.sh:6`
- `dev-keys/http_diff.py:21`
- `dev-keys/http_setup.rb:1`
- `discussions-a/run_gate.sh:27`
- `discussions-groups/collab_masq.py:12`
- `discussions-groups/page_run.sh:20`
- `discussions-groups/run_gate.sh:23`
- `discussions-notifications/child_pin.sh:19`
- `discussions-notifications/run_gate.sh:23`
- `discussions-notifications/wiki_notify.sh:19`
- `discussions-pages/http_diff_api_user_content.sh:20`
- `discussions-pages/http_diff_blueprint_pages.sh:20`
- `discussions-pages/http_diff_brand_view.sh:21`
- `discussions-pages/http_diff_csp.sh:21`
- `discussions-pages/http_diff_entries_write.sh:21`
- `discussions-pages/http_diff_graded_update.sh:21`
- `discussions-pages/http_diff_group_writes.sh:21`
- `discussions-pages/http_diff_groups.sh:21`
- `discussions-pages/http_diff_horizon.sh:21`
- `discussions-pages/http_diff_messageable.sh:21`
- `discussions-pages/http_diff_mobile_embed.sh:21`
- `discussions-pages/http_diff_module_prog.sh:21`
- `discussions-pages/http_diff_pages_cr.sh:21`
- `discussions-pages/http_diff_quick_wins.sh:21`
- `discussions-pages/http_diff_show_redirect.sh:20`
- `discussions-pages/http_diff_topic_att.sh:20`
- `discussions-pages/http_diff_topic_create.sh:21`
- `discussions-pages/http_diff_tz.sh:21`
- `discussions-pages/http_diff_unauth.sh:20`
- `discussions-pages/probe_add_assignment.sh:13`
- `discussions-pages/probe_duplicate_page.sh:13`
- `discussions-users-files/anontopic.py:10`
- `discussions-users-files/become.py:12`
- `discussions-users-files/rosterown.py:8`
- `discussions-users-files/run_gate.sh:23`
- `discussions/http_diff.sh:20`
- `discussions/run_diff.sh:14`
- `duf-tail/run_gate.sh:23`
- `enrollments/http_diff.sh:31,38`
- `eportfolios/http_diff.sh:11`
- `errors-random/run_gate.sh:23`
- `errors2/run.sh:21`
- `fault-gate/boot.sh:16`
- `fault-gate/run.sh:53`
- `files-a/run.sh:23`
- `files-eportfolios/run.sh:20`
- `files-media/run.sh:20`
- `files-smalls/cd_diff.sh:22`
- `files-smalls/f_diff.sh:22`
- `files-smalls/g_diff.sh:22`
- `files-smalls/http_diff.sh:24,35,42`
- `files-smalls/w12/run.sh:23`
- `files-submissions-lti/run.sh:20`
- `files-submissions-lti/zip_diff.py:55`
- `files/http_diff.py:17`
- `files/http_setup.rb:1`
- `files/policy_diff.sh:17`
- `files/record_policy.rb:1`
- `files/serializer_diff.sh:18`
- `fixups/run.sh:21`
- `flags/differential.sh:10`
- `flags/fixture.rb:1`
- `flags/http_setup.rb:1`
- `flags/write_diff.sh:14`
- `flags/write_setup.rb:1`
- `fuc-tail/run.sh:21`
- `fuc-tail2/run.sh:21`
- `fuc-tail3/run.sh:21`
- `gradebook/grade_calc_diff.sh:25,42`
- `gradebook/run.sh:14`
- `grading-a/run.sh:10`
- `grading-callbacks/common.sh:14,22`
- `grading-content-tail/http_diff.sh:22`
- `grading-fallbacks/common.sh:14,22`
- `grading-lti-quizzes/gs_graph_diff.sh:9,12`
- `grading-lti-quizzes/mt_diff.sh:10`
- `grading-lti-quizzes/pg_publish_diff.sh:9`
- `grading-lti-quizzes/pg_select_diff.sh:9`
- `grading-lti-quizzes/xt_diff.sh:10`
- `grading-lti/http_diff_bad_requests.sh:11`
- `grading-lti/http_diff_blueprint.sh:13`
- `grading-lti/http_diff_borderless_lti.sh:11`
- `grading-lti/http_diff_crosslist_check.sh:11`
- `grading-lti/http_diff_deleted_course_token.sh:11`
- `grading-lti/http_diff_enroll_uuid.sh:11`
- `grading-lti/http_diff_eula.sh:11`
- `grading-lti/http_diff_grade_summary_checkpoints.sh:11`
- `grading-lti/http_diff_grade_summary_rubrics.sh:11`
- `grading-lti/http_diff_gradebook_csv.sh:11`
- `grading-lti/http_diff_gradebook_history.sh:11`
- `grading-lti/http_diff_gradebook_show_csv.sh:11`
- `grading-lti/http_diff_gradebook_unauth.sh:11`
- `grading-lti/http_diff_lti2_plugins.sh:11`
- `grading-lti/http_diff_lti_apps_mc.sh:11`
- `grading-lti/http_diff_lti_context_controls.sh:11`
- `grading-lti/http_diff_lti_registrations.sh:11`
- `grading-lti/http_diff_membership_slm.sh:11`
- `grading-lti/http_diff_mock_lti.sh:11`
- `grading-lti/http_diff_numeric_pagination.sh:11`
- `grading-lti/http_diff_originality_attempt.sh:11`
- `grading-lti/http_diff_outcome_assoc.sh:11`
- `grading-lti/http_diff_outcomes_sanitize.sh:11`
- `grading-lti/http_diff_pacing_term_override.sh:11`
- `grading-lti/http_diff_period_404.sh:11`
- `grading-lti/http_diff_periods.sh:13`
- `grading-lti/http_diff_plagiarism_overrides.sh:11`
- `grading-lti/http_diff_points_scheme.sh:11`
- `grading-lti/http_diff_post_grades.sh:11`
- `grading-lti/http_diff_provisional.sh:11`
- `grading-lti/http_diff_resource_selection.sh:11`
- `grading-lti/http_diff_rubric_alignment.sh:11`
- `grading-lti/http_diff_rubric_clone.sh:11`
- `grading-lti/http_diff_rubric_format.sh:11`
- `grading-lti/http_diff_rubric_replace.sh:11`
- `grading-lti/http_diff_rubrics.sh:13`
- `grading-lti/http_diff_rubrics_index_xctx.sh:11`
- `grading-lti/http_diff_section_writes.sh:11`
- `grading-lti/http_diff_submissions_upload.sh:11`
- `grading-lti/http_diff_submissions_zip.sh:11`
- `grading-lti/http_diff_temp_destroy.sh:11`
- `grading-lti/http_diff_tool_msg_settings.sh:11`
- `grading-lti/http_diff_tool_settings.sh:11`
- `grading-lti/http_diff_update_submission.sh:11`
- `grading-lti/http_diff_user_outcome_results.sh:11`
- `grading-lti/http_diff_weighting.sh:11`
- `grading-lti/setup_blueprint.rb:1`
- `grading-lti/setup_borderless_lti.rb:1`
- `grading-lti/setup_grade_summary_checkpoints.rb:1`
- `grading-lti/setup_grade_summary_rubrics.rb:1`
- `grading-lti/setup_lti_context_controls.rb:1`
- `grading-lti/setup_originality_attempt.rb:1`
- `grading-lti/setup_pacing_term_override.rb:1`
- `grading-lti/setup_periods.rb:1`
- `grading-lti/setup_plagiarism_overrides.rb:1`
- `grading-lti/setup_points_scheme.rb:1`
- `grading-lti/setup_post_grades.rb:1`
- `grading-lti/setup_rubric_alignment.rb:1`
- `grading-lti/setup_rubrics.rb:1`
- `grading-lti/setup_user_outcome_results.rb:1`
- `grading-quizzes-smalls/allocate_lock_diff.sh:9`
- `grading-quizzes-smalls/get_diff.sh:10`
- `grading-quizzes-smalls/http_diff_gradebook_csv.sh:11`
- `grading-quizzes-smalls/http_diff_resource_selection.sh:11`
- `grading-quizzes-smalls/media_comment_diff.sh:9`
- `grading-quizzes-smalls/mfe_diff.sh:9`
- `grading-quizzes-smalls/rubric_pr_diff.sh:9`
- `grading-quizzes-smalls/sa_create_diff.sh:7`
- `grading_config/http_diff.sh:14`
- `grading_config/http_setup.rb:1`
- `grafts/run.sh:23`
- `graphql-dashboard/http_diff.sh:18`
- `graphql-discussions/entry_graded.sh:18,25`
- `graphql-discussions/http_diff.sh:18`
- `graphql-discussions/http_diff_account_group.sh:21`
- `graphql-discussions/http_diff_entry_depth.sh:21`
- `graphql-discussions/http_diff_group_graded.sh:21`
- `graphql-discussions/http_diff_group_pages.sh:21`
- `graphql-discussions/http_diff_lockinfo.sh:21`
- `graphql-discussions/http_diff_mut.sh:18`
- `graphql-discussions/http_diff_rest_update.sh:21`
- `graphql-discussions/subscribe_topic.sh:20,27`
- `graphql-discussions/uedit_att.sh:18,25`
- `graphql-grading/http_diff.sh:18`
- `graphql-inbox-outcomes/http_diff.sh:18`
- `graphql-introspection/http_diff.sh:8`
- `graphql-introspection/regen.sh:13`
- `graphql-modules/http_diff.sh:18`
- `graphql-reads/gate1.sh:9`
- `graphql-reads/get_assignments.sh:7`
- `graphql-rest/dump.rb:7`
- `graphql-rest/http_diff.sh:16,26`
- `graphql/exec/gate1.sh:9`
- `graphql/http_diff.sh:19`
- `graphql/w10/course_people.sh:9`
- `graphql/w10/create_entry.sh:9,14`
- `graphql/w10/create_topic.sh:9,14`
- `graphql/w10/disc_fallbacks.sh:9`
- `graphql/w11/create_entry.sh:9,14`
- `graphql/w11/educator_courses.sh:9`
- `graphql/w11/entries_read_state.sh:9,14`
- `graphql/w11/entry_muts.sh:9,14`
- `graphql/w11/pr_modules.sh:9`
- `graphql/w11/student_comments.sh:9`
- `graphql/w12/ckcreate.sh:9,14`
- `graphql/w12/ckupdate.sh:9,14`
- `graphql/w12/delconv.sh:9,14`
- `graphql/w12/entry.sh:9,14`
- `graphql/w12/gccreate.sh:9,14`
- `graphql/w12/gcreate.sh:9,14`
- `graphql/w12/gcupdate.sh:9,14`
- `graphql/w12/grades.sh:9,14`
- `graphql/w12/gtopic.sh:9,14`
- `graphql/w12/import.sh:9,14`
- `graphql/w12/inbox.sh:9,14`
- `graphql/w12/labels.sh:9,14`
- `graphql/w12/lockmsg.sh:9,14`
- `graphql/w12/outcomes.sh:9,14`
- `graphql/w12/override.sh:9,14`
- `graphql/w12/pin.sh:9,14`
- `graphql/w12/pr.sh:9,14`
- `graphql/w12/readstate.sh:9,14`
- `graphql/w12/score.sh:9,14`
- `graphql/w12/topic.sh:9,14`
- `graphql/w12/uedit.sh:9,14`
- `graphql/w14/bulk.sh:9,14`
- `graphql/w14/ctx.sh:9,14`
- `graphql/w14/isc.sh:9,14`
- `graphql/w14/report.sh:10,14`
- `graphql/w15/accept_diff.py:34`
- `graphql/w15/modtag.sh:9,14`
- `graphql/w15/tools.sh:9`
- `graphql/w15/udt.sh:11,16`
- `graphql/w16/gbmod.sh:8`
- `graphql/w16/misc.sh:8`
- `graphql/w16/notif.sh:9,12`
- `graphql/w16/people.sh:9`
- `graphql/w16/progress.sh:8`
- `graphql/w16/raised.sh:19`
- `graphql/w16/reviewer.sh:8`
- `graphql/w16/vars.sh:16`
- `graphql/w16b/gate1.sh:10`
- `graphql/w17c/run.sh:19`
- `graphql/w17d/run.sh:15,22`
- `graphql/w18-args/gate1.sh:9`
- `graphql/w20a/gate1.sh:11`
- `graphql/w26/redirect.py:58`
- `graphql/w7_http_diff.sh:8,14`
- `graphql/w8_entry_state.sh:9,11,16`
- `graphql/w9/post_policy.sh:9,14`
- `groups-a/run.sh:21`
- `groups-collab/http_diff.py:32`
- `groups-collab/http_setup.rb:1`
- `groups-collab/w12/collab_diff.sh:16`
- `helpers-b/run.sh:21`
- `helpers-misc/run.sh:21`
- `hits-auth/run.sh:17`
- `html-b/fragment_corpus.rb:11`
- `html-b/run.sh:21`
- `html-content/run.sh:21`
- `html-content/slug_corpus.rb:7`
- `i18n-auth/w16_diff.py:37`
- `i18n-tail/tail_diff.py:48,303`
- `i18n-tail2/diff.py:52`
- `ids-a/run.sh:26`
- `inbox/http_diff.sh:12`
- `jobs/separation.rb:8`
- `jobs_ruby/diff.sh:32`
- `jobs_ruby/proof_http_worker.sh:19`
- `layout-dashboard/ag_slot_diff.py:13`
- `layout-dashboard/ag_update_diff.py:13`
- `layout-dashboard/ag_users_diff.py:13`
- `layout-dashboard/announcements_diff.py:37,39,45`
- `layout-dashboard/cal_update_diff.sh:17`
- `layout-dashboard/cards_session_diff.py:13`
- `layout-dashboard/dash_conf_diff.py:13`
- `layout-dashboard/dash_invite_diff.py:13`
- `layout-dashboard/feed_diff.py:37,39,45`
- `layout-dashboard/http_diff.sh:21`
- `layout-dashboard/mfe_diff.py:15`
- `layout-dashboard/p2_diff.py:14`
- `layout-dashboard/page_views_diff.py:51,53,59,212,223`
- `layout-dashboard/planner_pr_diff.py:37,39,45`
- `layout-dashboard/reserve_diff.py:14`
- `layout-dashboard/rrule_diff.py:13`
- `layout-dashboard/sanitize_diff.py:44,46,52,55`
- `layout-dashboard/show_diff.py:13`
- `layout-dashboard/sidebar_diff.py:37,39,45`
- `layout-dashboard/stream_diff.py:13`
- `layout-dashboard/tail_diff.py:37,39,45`
- `layout-dashboard/timetable_diff.py:16`
- `layout-dashboard/todo_quiz_diff.py:37,39,45`
- `layout-dashboard/tutorial_diff.py:39,41,47`
- `layout-dashboard/wc_json_diff.py:14`
- `layout-dashboard/wc_write_diff.py:18`
- `lti-a/az.sh:10`
- `lti-a/common.sh:14,22`
- `lti-b/common.sh:16,24`
- `lti-gates/run.sh:10`
- `lti-hits/global_nav_perms_diff.py:27,29,90`
- `lti-hits/gp_gate.sh:14`
- `lti-launch/run.sh:22`
- `lti-reg-writes/dump_schemas.rb:3`
- `lti-reg-writes/run.sh:12`
- `lti-reg-writes/schema_corpus.rb:2`
- `lti-routes/run.sh:23`
- `lti-tail/common.sh:14,22`
- `lti-tail2/common.sh:14,22`
- `lti-tools/ags_w21_gate.sh:16`
- `lti-tools/batch2a_gate.sh:16`
- `lti-tools/gp_w21_gate.sh:16`
- `lti-tools/run.sh:21`
- `lti/crypto_diff.rb:9`
- `lti/crypto_diff.sh:31,36`
- `lti/http_diff.sh:22`
- `lti13/ap_diff.sh:9`
- `lti13/au_diff.sh:10`
- `lti13/az_diff.sh:10`
- `lti13/lt_diff.sh:9`
- `lti13/nf_diff.sh:9`
- `lti13/rr_diff.sh:9`
- `lti13/tp_diff.sh:9`
- `lti13/tt_diff.sh:9`
- `masquerade-fallbacks/collab_inbox_lti_diff.py:42,47`
- `masquerade-fallbacks/files_diff.py:42,47`
- `masquerade-fallbacks/pages_diff.py:39,44`
- `masquerade-fallbacks/rest_graphql_diff.py:44,49`
- `masquerade-fallbacks/shared_diff.py:41,46`
- `masquerade-fallbacks/users_diff.py:42,47`
- `media-services/run.sh:20`
- `media-tail/run.sh:20`
- `media/run.sh:20`
- `migrations/http_diff.sh:33,39`
- `migrations/http_setup.rb:2`
- `module-progression/common.sh:14,22`
- `modules-a/run.sh:21`
- `modules-locks/http_diff.sh:32`
- `modules-menu-tools/http_diff.sh:32`
- `modules-migrations/http_diff.sh:32`
- `modules-migrations/w14/diff.sh:32`
- `modules-tail/http_diff.sh:32`
- `modules-url-show/http_diff.sh:32`
- `modules/add_item_diff.sh:32`
- `modules/api_items_write_diff.sh:35`
- `modules/api_modules_write_diff.sh:35`
- `modules/html_diff.sh:34`
- `modules/http_diff.sh:32`
- `modules/item_sequence_cyoe_diff.sh:33`
- `modules/update_item_diff.sh:32`
- `notify-a/run_gate.sh:26`
- `notify-b/run_gate.sh:26`
- `notify-c/run.sh:19`
- `ordering-rest/run.sh:3,12`
- `outcomes-rubrics/http_diff.sh:32`
- `pacing/http_diff.sh:27`
- `page-auth/anon_course_diff.py:19`
- `page-auth/anon_pages_diff.py:18,99`
- `page-auth/auth_tail_diff.py:13`
- `page-auth/flash_keep_diff.py:19`
- `page-auth/login_ldap_diff.py:14`
- `page-auth/login_redirect_diff.py:31`
- `page-auth/logout_oob_diff.py:18`
- `page-auth/masquerade_diff.py:27,29,35`
- `page-auth/masquerade_page_diff.py:18`
- `page-auth/mfa_login_diff.py:20`
- `page-auth/oauth_commons_diff.py:18`
- `page-auth/scoped_tokens_diff.py:12`
- `page-auth/session_token_diff.py:19`
- `page-auth/terms_required_diff.py:22`
- `page-auth/unauthorized_flash_diff.py:26,28,34`
- `page-env/http_diff.sh:20`
- `page-env/setup.rb:1`
- `page-k5/http_diff.sh:21`
- `page-k5/observer_diff.sh:21`
- `page-k5/subject_diff.sh:21`
- `page-k5/subpages_diff.sh:21`
- `page-k5/w11_cal_acct_diff.sh:23`
- `page-k5/w11_creation_diff.sh:23`
- `page-k5/w11_settings_diff.sh:23`
- `page-k5/w11_subpages_diff.sh:23`
- `page-k5/w12_horizon_diff.sh:23`
- `page-k5/w12_k5_diff.sh:23`
- `page-parity/run.sh:19`
- `page-parity/setup.rb:1`
- `page-shell/any_root_account_diff.py:38,40,46`
- `page-shell/api_session_diff.py:40,42,48`
- `page-shell/asset_processor_w12_diff.py:26,28,34`
- `page-shell/avatars_diff.py:46,48,54,133,141`
- `page-shell/brand_account_w12_diff.py:26,28,34`
- `page-shell/course_any_root_diff.py:27,29,35`
- `page-shell/csp_w12_diff.py:26,28,34`
- `page-shell/csrf_diff.py:28,30,36`
- `page-shell/default_creation_diff.py:24,26,33,81`
- `page-shell/file_tools_w12_diff.py:27,29,35`
- `page-shell/global_nav_w13_diff.py:25,27,88`
- `page-shell/help_links_diff.py:47,49,55,145,169`
- `page-shell/inbox_embed_w12_diff.py:26,28,34`
- `page-shell/jobs_page_w12_diff.py:26,28,34`
- `page-shell/jwts_refresh_diff.py:18,20,25`
- `page-shell/kill_joy_w12_diff.py:26,28,34`
- `page-shell/login_flash_diff.py:39,41,47`
- `page-shell/lti13_noplacement_w12_diff.py:27,29,35`
- `page-shell/lti13_selection_w12_diff.py:27,29,35`
- `page-shell/lti_nav_w12_diff.py:26,28,34`
- `page-shell/lti_tools_diff.py:38,40,46`
- `page-shell/lti_tools_w11_diff.py:62,64,70`
- `page-shell/method_override_w12_diff.py:18`
- `page-shell/multipart_run.sh:17`
- `page-shell/nicknames_w12_diff.py:26,28,34`
- `page-shell/nonhtml_w12_diff.py:26,28,34`
- `page-shell/prefs_w12_diff.py:27,29,35`
- `page-shell/rcs_group_w13_diff.py:27,29,32,36,98`
- `page-shell/root_services_w12_diff.py:26,28,34`
- `page-shell/run.sh:16`
- `page-shell/shell_parity_diff.py:110,112,118,202,204`
- `page-shell/sub_nav_w13_diff.py:25,27,99`
- `page-shell/user_tz_pronouns_diff.py:27,29,35,125`
- `page-shell/w14_login_diff.py:40,42,133`
- `page-shell/w14_sessionless_diff.py:4,30`
- `page-shell/w14_shell_diff.py:26,28,100`
- `page-shell/w15_asg_tz_diff.py:25,27,96`
- `page-shell/w15_lti_next_diff.py:25,27,96,151,158`
- `page-shell/w15_user_tz_diff.py:25,27,96,167`
- `page-tools/pages_diff.py:56`
- `pages/http_diff.sh:23`
- `params-a/run.sh:19`
- `params-b/run.sh:21`
- `params-pages/run.sh:21`
- `pilot-format/run.sh:21`
- `policy/frozen.rb:2`
- `policy/gen-registry.rb:1`
- `policy/gen-registry.sh:7`
- `policy/record.rb:1`
- `policy/record_coursework.rb:1`
- `policy/record_groups.rb:1`
- `policy/record_modules.rb:3`
- `policy/record_outcomes_rubrics.rb:1`
- `policy/record_wiki.rb:1`
- `policy/world.rb:1`
- `policy/world.sh:19`
- `policy/world_coursework.rb:1`
- `policy/world_coursework.sh:20`
- `policy/world_groups.rb:1`
- `policy/world_groups.sh:19`
- `policy/world_modules.sh:19`
- `policy/world_outcomes_rubrics.rb:1`
- `policy/world_outcomes_rubrics.sh:19`
- `policy/world_wiki.sh:19`
- `polls-ai/http_diff.sh:11`
- `quizzes-a/run_gate.sh:27`
- `quizzes/grader_diff.sh:15`
- `quizzes/http_diff.sh:20`
- `quizzes/w12/ac_form_diff.py:10`
- `quizzes/w12/access_diff.py:15`
- `quizzes/w12/anon_backup_diff.py:10`
- `quizzes/w12/api_desc_diff.py:10`
- `quizzes/w12/bank_align_diff.py:10`
- `quizzes/w12/bank_group_diff.py:10`
- `quizzes/w12/bank_unauth_diff.py:10`
- `quizzes/w12/blueprint_diff.py:10`
- `quizzes/w12/bp_edit_diff.py:10`
- `quizzes/w12/dates_diff.py:10`
- `quizzes/w12/destroy_diff.py:10`
- `quizzes/w12/difftag_diff.py:10`
- `quizzes/w12/edit_types_diff.py:10`
- `quizzes/w12/events_diff.py:10`
- `quizzes/w12/events_hist_diff.py:10`
- `quizzes/w12/fimb_edit_diff.py:10`
- `quizzes/w12/fmt_answer_diff.py:10`
- `quizzes/w12/ipf_diff.py:10`
- `quizzes/w12/managed_diff.py:10`
- `quizzes/w12/misc2_diff.py:10`
- `quizzes/w12/misc_diff.py:10`
- `quizzes/w12/moddates_diff.py:10`
- `quizzes/w12/module_diff.py:10`
- `quizzes/w12/new_diff.py:10`
- `quizzes/w12/nq_index_diff.py:11`
- `quizzes/w12/outstanding_diff.py:10`
- `quizzes/w12/preview_api_diff.py:10`
- `quizzes/w12/preview_diff.py:10`
- `quizzes/w12/publish_diff.py:10`
- `quizzes/w12/q2_diff.py:10`
- `quizzes/w12/qfiles_diff.py:10`
- `quizzes/w12/qhtml_diff.py:10`
- `quizzes/w12/qlinks_diff.py:10`
- `quizzes/w12/regrade_diff.py:10`
- `quizzes/w12/regrade_opt_diff.py:10`
- `quizzes/w12/report_abort_diff.py:10`
- `quizzes/w12/results_diff.py:10`
- `quizzes/w12/retry_diff.py:10`
- `quizzes/w12/scores_diff.py:19`
- `quizzes/w12/sis_diff.py:10`
- `quizzes/w12/stats_diff.py:10`
- `quizzes/w12/su_message_diff.py:10`
- `quizzes/w12/sub_status_diff.py:10`
- `quizzes/w12/submit_diff.py:19`
- `quizzes/w12/teasers_diff.py:10`
- `quizzes/w12/unpub_mod_diff.py:10`
- `quizzes/w12/upd_ovs_diff.py:10`
- `quizzes/w12/update_dates_diff.py:10`
- `quizzes/w12/user_banks_diff.py:10`
- `registration-feeds/side.sh:17,21`
- `respondus/run.sh:17`
- `route-coverage/pacing_show_diff.sh:27`
- `route-coverage/rails_routes.rb:1`
- `route-coverage/run.sh:15`
- `route-groups/models.rb:1`
- `route-groups/recognize.rb:1`
- `route-groups/run.sh:18`
- `routes-calendar-groups-comms/run.sh:19`
- `routes-files-users-courses/run.sh:21`
- `routes-grading-content/http_diff.sh:22`
- `routes-media-conf/run.sh:22`
- `routes-rubrics-outcomes/run_gate.sh:23`
- `routes-tail/get_diff.sh:11`
- `routes-unreg-a/run.sh:21`
- `routes-unreg-b/run.sh:19`
- `rubrics-misc/env.sh:11`
- `rubrics-outcomes-tail/run_gate.sh:21`
- `sentinels-a/run.sh:21`
- `sentinels-b/run.sh:21`
- `sentinels-c/run.sh:21`
- `serializers-assignments/run.sh:14`
- `serializers-modules/run.sh:13`
- `serializers/record.rb:1`
- `serializers/run.sh:19`
- `serializers/world.rb:1`
- `session-cookies/gate1.py:52`
- `session-cookies/seed.rb:1`
- `shard-lookups/run.sh:21`
- `shared-errors/run.sh:21`
- `side-effects/http_diff.py:23`
- `sis-jobs/http_diff.sh:31`
- `siteadmin-a/run.sh:19`
- `spec-races/http_diff.sh:20`
- `speedgrader/run.sh:35`
- `student-view/run.sh:21`
- `submissions-reads/discussion_entries_diff.sh:9`
- `submissions-reads/http_diff.sh:9`
- `submissions-reads/http_diff_checkpoints.sh:9`
- `submissions-reads/http_diff_groups.sh:9`
- `submissions-reads/http_diff_gs_anon.sh:8`
- `submissions-reads/http_diff_previews_ext.sh:8`
- `submissions-reads/http_diff_publish.sh:8`
- `submissions-reads/http_diff_ra.sh:9`
- `submissions-reads/http_diff_sgquiz.sh:9`
- `submissions-reads/http_diff_show.sh:9`
- `submissions-reads/http_diff_zip.sh:8`
- `submissions-reads/w12/http_diff_cpshow.sh:9`
- `submissions-reads/w12/http_diff_embed.sh:9`
- `submissions-reads/w12/http_diff_gde.sh:9`
- `submissions-reads/w12/http_diff_gpfs.sh:9`
- `submissions-reads/w12/http_diff_nosub.sh:9`
- `submissions-reads/w12/http_diff_pgapi.sh:9`
- `submissions-reads/w12/http_diff_prs.sh:9`
- `submissions-reads/w12/http_diff_pvflash.sh:9`
- `submissions-reads/w12/http_diff_qhist.sh:9`
- `submissions-reads/w12/http_diff_reps.sh:9`
- `submissions-reads/w12/http_diff_rqd.sh:9`
- `submissions-reads/w12/http_diff_sggg.sh:9`
- `submissions-reads/w12/http_diff_sggp.sh:9`
- `submissions-reads/w12/http_diff_sgorig.sh:9`
- `submissions-reads/w12/http_diff_sgov.sh:9`
- `submissions-reads/w12/http_diff_sgtii.sh:9`
- `submissions-reads/w12/http_diff_sisids.sh:9`
- `submissions-reads/w12/http_diff_tii.sh:9`
- `submissions-reads/w12/http_diff_unauth.sh:9`
- `submissions-reads/w12/http_diff_unsaved.sh:9`
- `submissions-writes/fgo_diff.py:9`
- `submissions-writes/media_diff.sh:9`
- `submissions-writes/moder_diff.sh:9`
- `submissions-writes/pending_diff.sh:9`
- `submissions-writes/quiz_diff.sh:9`
- `submissions-writes/read_diff.sh:9`
- `submissions-writes/sis_diff.sh:9`
- `submissions-writes/upload_diff.sh:9`
- `submissions-writes/ver_diff.sh:9`
- `submissions-writes/w10_diff.py:27`
- `submissions-writes/w11_comments_diff.py:27`
- `submissions-writes/w11_submit_diff.py:26`
- `submissions-writes/w11_url_upload_diff.py:16,25,30,37,101,132`
- `submissions-writes/w8_diff.py:12`
- `submissions/http_diff.py:53`
- `submissions/serializer_diff.sh:14`
- `time-c/run.sh:18`
- `time-yaml/run.sh:18`
- `timeparse/corpus.rb:5`
- `timeparse/run.sh:19`
- `user-content/http_diff.sh:9`
- `user-content/http_diff_incoming.sh:9,18`
- `user-content/http_diff_rubric.sh:9`
- `users-a/run.sh:21`
- `users-accounts/page_views.sh:9,13`
- `users-accounts/run.sh:17`
- `users-accounts/w10_grades_diff.sh:17`
- `users-accounts/w10_impact_diff.sh:17`
- `users-accounts/w10_profile_diff.sh:17`
- `users-accounts/w10_update_api_diff.sh:18`
- `users-accounts/w10_update_diff.sh:18`
- `users-accounts/w10_user_lists_diff.sh:17`
- `users-accounts/w11_acct_t3_diff.sh:18`
- `users-accounts/w12_acct_tz_diff.sh:18`
- `users-accounts/w12_acctusers_diff.sh:16`
- `users-accounts/w12_admins_diff.sh:18`
- `users-accounts/w12_avatar_diff.sh:18`
- `users-accounts/w12_manage_diff.sh:16`
- `users-accounts/w12_messages_diff.sh:16`
- `users-accounts/w12_obscred_diff.sh:18`
- `users-accounts/w12_override_diff.sh:16`
- `users-accounts/w12_profshow_diff.sh:16`
- `users-accounts/w12_regform_diff.sh:16`
- `users-accounts/w12_register_diff.sh:17`
- `users-accounts/w12_rename_diff.sh:18`
- `users-accounts/w12_reparent_diff.sh:16`
- `users-accounts/w12_report_diff.sh:18`
- `users-accounts/w12_reports_diff.sh:16`
- `users-accounts/w12_rmau_diff.sh:18`
- `users-accounts/w12_rtab_diff.sh:16`
- `users-accounts/w12_stats_diff.sh:16`
- `users-accounts/w12_tact_diff.sh:16`
- `users-accounts/w12_theme_diff.sh:16`
- `users-accounts/w12_ucreate_diff.sh:18`
- `users-accounts/w12_ulv1_diff.sh:18`
- `users-accounts/w12_umerge_diff.sh:18`
- `users-accounts/w12_userlist_diff.sh:16`
- `users-accounts/w12_userupd_diff.sh:18`
- `users-accounts/w12_ushow_diff.sh:16`
- `users-accounts/w13_profshow_av_diff.sh:16`
- `users-accounts/w13_proftok_diff.sh:17`
- `users-accounts/w13_side.sh:17`
- `users-accounts/w13_ushow_acct_diff.sh:16`
- `users-accounts/w15/side.sh:17`
- `users-accounts/w9/http_diff.sh:17`
- `users-w20/run.sh:19`
- `users-w21/run.sh:18`
- `users-w22/run.sh:25`
- `users-w24/run.sh:25`
- `users/http_diff.sh:12`
- `users/w14/side.sh:17`
- `users/w14/ushow_admin.sh:16`
- `w20-assignments/run.sh:19`
- `w20-courses/run.sh:21`
- `w20-discussions/run.sh:21`
- `w20-files/run.sh:20`
- `w20-groups/run.sh:22`
- `w20-modules/run.sh:21`
- `w20-quizzes/run.sh:21`
- `w20-submissions/run.sh:10`
- `w21-assignments/run.sh:16`
- `w21-courses/run.sh:21`
- `w21-discussions/run.sh:19`
- `w21-files/run.sh:20`
- `w21-files/run_c3.sh:18`
- `w21-files/run_c4.sh:16`
- `w21-files/run_c5.sh:18`
- `w21-groups/run.sh:22`
- `w21-submissions/run.sh:8`
- `w22-accounts/run-au.sh:14`
- `w22-accounts/run.sh:21`
- `w22-assignments/run.sh:16`
- `w22-auth/run.sh:47`
- `w22-courses/run.sh:21`
- `w22-discussions/run.sh:19`
- `w22-files/run.sh:18`
- `w22-grading/run.sh:14`
- `w22-groups/run.sh:22`
- `w22-lti-tools/ags.sh:7`
- `w22-lti-tools/run.sh:25`
- `w22-lti-tools/tail.sh:21`
- `w22-pages-k5/run.sh:36`
- `w22-quizzes/run.sh:25`
- `w22-quizzes/search_fixture.py:39`
- `w23-assignments/run.sh:16`
- `w23-groups/run.sh:22`
- `w24-assignments/run.sh:16`
- `w24-assignments2/run.sh:16`
- `w24-auth-api/run.sh:47`
- `w24-auth-routes/commons_locale_diff.py:18`
- `w24-auth-routes/run.sh:47`
- `w24-courses/run.sh:21`
- `w24-courses2/run.sh:21`
- `w24-dashboard/run.sh:18`
- `w24-discussions/run.sh:19`
- `w24-grading/run.sh:8`
- `w24-lqp/run.sh:20`
- `w24-saml/run.sh:52`
- `w25-api-users/run.sh:74`
- `w25-assignments/run.sh:16`
- `w25-auth-ldap/run.sh:71`
- `w25-auth-oidc/run.sh:60`
- `w25-calendar-groups/icu_corpus.rb:2`
- `w25-calendar-groups/probe.sh:8`
- `w25-calendar-groups/run.sh:21`
- `w25-courses-home/run.sh:21`
- `w25-courses-writes/run.sh:22`
- `w25-discussions/run.sh:19`
- `w25-lti/run.sh:57`
- `w25-notifications/run_gate.sh:26`
- `w25-other/run.sh:14`
- `w25-shell-dashboard/run.sh:21`
- `w26-assignments-api/run.sh:44`
- `w26-assignments-pages/run.sh:72`
- `w26-discussions/run.sh:21`
- `w26-files-services/run.sh:38`
- `write-safety/ws3_diff.py:34`
- `yaml-compat/run.sh:22`
- `script/common/canvas/build_helpers.sh:49`
