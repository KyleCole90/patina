# Grading job producers at 436e786701f

Includes grading calls from course, enrollment, account and user producers for coordination. Each row describes the original call site. S means strand, N means n_strand and U means singleton. An em dash means no explicit key. Production-only delays run synchronously in test by config/initializers/delayed_job.rb:225. A question mark means suite frequency was not measured. HTTP traces do not record queue inserts.

| Site | Method | Scheduling keys | Test enqueues |
|---|---|---|---|
| `app/controllers/assignment_groups_controller.rb:189` | `assignments_bulk_updated` | — | 0 |
| `app/controllers/assignments_api_controller.rb:1772` | `run` | `S assignment_bulk_update:#{@context.global_id}` | ? |
| `app/controllers/assignments_controller.rb:368` | `context_module_action` | — | ? |
| `app/controllers/grading_schemes_json_controller.rb:100` | `recompute_assignments_using_account_default` | `S ["recompute_account_default", @context.global_id]` | 0 |
| `app/controllers/live_assessments/results_controller.rb:133` | `generate_submissions_for` | — | 0 |
| `app/controllers/lti_api_controller.rb:170` | `process` | — | ? |
| `app/controllers/outcome_groups_api_controller.rb:728` | `add_outcome_group_async` | — | ? |
| `app/controllers/quizzes/quiz_submissions_api_controller.rb:196` | `grade_by_ids` | — | 0 |
| `app/controllers/quizzes/quizzes_controller.rb:197` | `grade_by_course` | — | 0 |
| `app/controllers/quizzes/quizzes_controller.rb:599` | `update_quiz_submission_end_at_times` | — | 0 |
| `app/controllers/rubrics_controller.rb:283` | `process_generate_criteria_via_llm` | `N ["Rubric.process_generate_criteria_via_llm", @domain_root_account.global_id]` | ? |
| `app/controllers/rubrics_controller.rb:355` | `process_regenerate_criteria_via_llm` | `N ["Rubric.process_regenerate_criteria_via_llm", @domain_root_account.global_id]` | ? |
| `app/graphql/mutations/hide_assignment_grades.rb:62` | `hide_submissions` | — | ? |
| `app/graphql/mutations/hide_assignment_grades_for_sections.rb:59` | `hide_submissions` | — | ? |
| `app/graphql/mutations/import_outcomes.rb:361` | `execute` | `S import_outcomes_#{target_context.class.name.downcase}_#{target_context.id}_#{context[:domain_root_account].global_id}` | ? |
| `app/graphql/mutations/post_assignment_grades.rb:73` | `post_submissions` | — | ? |
| `app/graphql/mutations/post_assignment_grades_for_sections.rb:64` | `post_submissions` | — | ? |
| `app/models/abstract_assignment.rb:974` | `do_auto_peer_review` | `U assignment:auto_peer_review:#{id}` | ? |
| `app/models/abstract_assignment.rb:1053` | `update_student_submissions` | — | 0 |
| `app/models/abstract_assignment.rb:1210` | `remove_user_as_final_grader_immediately` | `S "Assignment.remove_user_as_final_grader:#{strand_identifier}"` | 0 |
| `app/models/abstract_assignment.rb:1316` | `update_submissions` | — | 0 |
| `app/models/abstract_assignment.rb:1411` | `evaluate_all_progressions` | `N ["evaluate_module_progressions", global_context_id], U "evaluate_module_progressions:#{mod.global_id}"` | 0 |
| `app/models/abstract_assignment.rb:1705` | `refresh_content_participation_counts` | `U refresh_content_participation_counts:#{context.global_id}` | ? |
| `app/models/abstract_assignment.rb:2020` | `touch_assignment_and_submittable` | `U touch_on_unlock_assignment_#{global_id}_#{unlock_at}` | ? |
| `app/models/abstract_assignment.rb:2387` | `grade_students_in_group_by_ids` | `S "AsyncGradeGroup:#{global_id}:#{group.global_id}"` | ? |
| `app/models/abstract_assignment.rb:2840` | `notify_asset_processors` | — | 0 |
| `app/models/abstract_assignment.rb:3101` | `generate_comments_from_files` | — | ? |
| `app/models/abstract_assignment.rb:4139` | `run_if_overrides_changed!` | `S assignment_overrides_changed_for_students_#{global_id} or U assignment_overrides_changed_#{global_id}` | 0 |
| `app/models/abstract_assignment.rb:4401` | `recalculate_module_progressions` | — | 0 |
| `app/models/abstract_assignment.rb:4493` | `disable_post_to_sis` | `U "disable_post_to_sis_on_grading_period_#{gp.global_id}", N ["Assignment#disable_post_to_sis_if_grading_period_closed", Shard.global_id_for(gp.root_account_id)]` | ? |
| `app/models/abstract_assignment.rb:4817` | `call_outcome_alignment_service_clone` | — | 0 |
| `app/models/account.rb:2999` | `regrade_affected_assignments` | `S ["recalc_account_default", Shard.current.database_server.id], U "recalc_account_default:#{course.global_id}"` | 0 |
| `app/models/assignment/bulk_update.rb:107` | `do_notifications!` | — | 0 |
| `app/models/course.rb:1758` | `recompute_student_scores_without_send_later` | `inst_job_opts (course, period, student set)` | 0 |
| `app/models/course.rb:2617` | `send_final_grades_to_endpoint` | `N ["send_final_grades_to_endpoint", global_root_account_id]` | 0 |
| `app/models/course.rb:2619` | `expire_pending_grade_publishing_statuses` | — | ? |
| `app/models/course.rb:2798` | `generate_csv` | — | ? |
| `app/models/custom_gradebook_column_datum.rb:39` | `process_bulk_update_custom_columns` | — | ? |
| `app/models/enrollment.rb:1138` | `recompute_final_score` | `U "Enrollment.recompute_final_score:#{user_id}:#{course_id}:#{opts[:grading_period_id]}"` | 0 |
| `app/models/enrollment_term.rb:98` | `recompute_scores_for_batch` | `N "EnrollmentTerm#recompute_scores_for_batch:#{strand_identifier}"` | 0 |
| `app/models/gradebook_upload.rb:36` | `create_from` | — | ? |
| `app/models/grading_period_group.rb:94` | `recompute_course_scores` | `U grading_period_group:recompute:GradingPeriodGroup:#{g.global_id}` | ? |
| `app/models/grading_period_group.rb:125` | `cleanup_associations_and_recompute_scores` | `S "GradingPeriodGroup#cleanup_associations_and_recompute_scores:Account#{root_account_id}"` | 0 |
| `app/models/learning_outcome.rb:508` | `update_associated_rubrics` | — | 0 |
| `app/models/originality_report.rb:128` | `copy_to_group_submissions!` | `S originality_report_copy_to_group_submissions:#{submission.global_assignment_id}:#{submission.group_id}:#{attachment_id}` | 0 |
| `app/models/outcome_import.rb:92` | `run` | `S "OutcomeImport::run::#{root_account.global_id}"` | ? |
| `app/models/outcome_proficiency.rb:171` | `update_associated_rubrics` | `S "update_rubrics_from_mastery_scales_#{global_id}"` | 0 |
| `app/models/quizzes/quiz.rb:458` | `update_learning_outcome_results` | — | 0 |
| `app/models/quizzes/quiz.rb:462` | `update_learning_outcome_results` | — | 0 |
| `app/models/quizzes/quiz.rb:475` | `set_unpublished_question_count` | — | 0 |
| `app/models/quizzes/quiz.rb:488` | `destroy_related_submissions` | — | 0 |
| `app/models/quizzes/quiz.rb:493` | `update_existing_submissions` | — | 0 |
| `app/models/quizzes/quiz.rb:1457` | `regrade!` | `S "quiz:#{global_id}:regrading"` | ? |
| `app/models/quizzes/quiz.rb:1572` | `run_if_overrides_changed!` | `U "quiz_overrides_changed_#{global_id}"` | 0 |
| `app/models/quizzes/quiz_statistics.rb:96` | `__process_csv_job` | `S csv_job_strand_id` | ? |
| `app/models/quizzes/submission_grader.rb:121` | `update_outcomes` | — | 0 |
| `app/models/rubric_assessment.rb:57` | `update_outcomes_for_assessment` | — | 0 |
| `app/models/rubric_assessment_import.rb:73` | `run` | `N "RubricAssessmentImport::run::#{course.root_account.global_id}", U ["RubricAssessmentImport::run", assignment.global_id, attachment.global_id]` | ? |
| `app/models/rubric_import.rb:71` | `run` | `S "RubricImport::run::#{context.root_account.global_id}"` | ? |
| `app/models/scheduled_smart_alert.rb:28` | `process_due_date_reminder` | — | ? |
| `app/models/split_users.rb:541` | `recompute_due_dates_and_scores` | — | ? |
| `app/models/split_users.rb:542` | `recompute_due_dates_and_scores` | — | ? |
| `app/models/student_enrollment.rb:130` | `restore_submissions_and_scores_now` | `N "Enrollment#restore_submissions_and_scores#{root_account.global_id}"` | 0 |
| `app/models/submission.rb:786` | `multiple_module_actions` | — | 0 |
| `app/models/submission.rb:907` | `check_turnitin_status` | — | ? |
| `app/models/submission.rb:915` | `check_turnitin_status` | — | ? |
| `app/models/submission.rb:942` | `submit_to_turnitin` | `N turnitin` | ? |
| `app/models/submission.rb:964` | `check_turnitin_status` | `N turnitin` | ? |
| `app/models/submission.rb:970` | `submit_to_turnitin` | `N turnitin` | ? |
| `app/models/submission.rb:1306` | `check_vericite_status` | — | ? |
| `app/models/submission.rb:1380` | `check_vericite_status` | `N vericite` | ? |
| `app/models/submission.rb:1390` | `submit_to_vericite` | `N vericite` | ? |
| `app/models/submission.rb:1535` | `submit_to_vericite / submit_to_turnitin` | `N turnitin or vericite` | ? |
| `app/models/submission.rb:1573` | `context_module_action` | `U "submission_context_module_action_#{global_id}"` | ? |
| `app/models/submission.rb:1664` | `submit_to_canvadocs` | `N "canvadocs"` | ? |
| `app/models/submission.rb:1771` | `resubmission_for` | — | 0 |
| `app/models/submission.rb:2032` | `get_web_snapshot` | — | ? |
| `app/models/submission.rb:2386` | `handle_grade_change` | `S conditional_release_grade_change:#{global_assignment_id}` | ? |
| `app/models/submission.rb:2391` | `multiple_module_actions` | `S conditional_release_grade_change:#{global_assignment_id}` | 0 |
| `app/models/submission.rb:3387` | `process_bulk_update` | `N ["submissions_bulk_update", context.global_id]` | ? |
| `app/models/submission.rb:3695` | `update_body_word_count` | `N ["Submission#update_body_word_count", global_root_account_id], U "update_body_word_count#{global_id}"` | ? |
| `app/models/submission.rb:3870` | `extract_text` | `N ["Submission#extract_text", global_root_account_id], U "extract_text#{global_id}-attempt#{attempt}"` | ? |
| `app/services/auto_grade_orchestration_service.rb:41` | `run_auto_grader` | `N n_strand_key, U singleton_key` | ? |
| `app/services/outcomes/account_outcome_rollup_orchestrator.rb:62` | `perform_rollup_calculation` | `U singleton_key` | ? |
| `app/services/outcomes/course_outcome_rollup_calculation_service.rb:39` | `call` | `U "calculate_for_course_outcome:#{course_id}:#{outcome_id}", N "outcome_rollup_course_#{course.global_id}"` | ? |
| `app/services/outcomes/student_outcome_rollup_calculation_service.rb:37` | `call` | `U "calculate_for_student:#{course_id}:#{student_id}"` | ? |
| `lib/api/v1/assignment.rb:1507` | `clear_tool_settings_tools` | — | 0 |
| `lib/api/v1/submission.rb:560` | `process_attachment` | — | ? |
| `lib/basic_lti/basic_outcomes.rb:271` | `fetch_attachment_and_save_submission` | `N Attachment.clone_url_strand(url) + failed` | ? |
| `lib/basic_lti/basic_outcomes.rb:402` | `fetch_attachment_and_save_submission` | `N Attachment.clone_url_strand(url)` | ? |
| `lib/data_fixup/fix_data_inconsistency_in_learning_outcomes.rb:27` | `update_learning_outcome` | `N "Datafix:FixDataInconsistencyInLearningOutcomes:UpdateLearningOutcome#{Shard.current.database_server.id}"` | 0 |
| `lib/data_fixup/resend_plagiarism_events.rb:104` | `trigger_plagiarism_resubmit_by_time` | `S "plagiarism_event_resend"` | ? |
| `lib/feature_flags/hooks.rb:121` | `toggle_feature_flag` | `N [ "outcomes_service_toggle_context_proficiencies_feature_flag", context.global_root_account_id ]` | 0 |
| `lib/feature_flags/hooks.rb:140` | `toggle_feature_flag` | `N [ "outcomes_service_toggle_archive_outcomes_feature_flag", account.global_root_account_id ]` | 0 |
| `lib/gradebook/apply_score_to_ungraded_submissions.rb:35` | `process_apply_score` | — | ? |
| `lib/gradebook/final_grade_overrides.rb:52` | `process_bulk_update` | — | ? |
| `lib/late_policy_applicator.rb:36` | `process` | `U "late_policy_applicator:calculator:Course:#{course.global_id}:AssignmentsHash:#{assignment_hash}", N ["LatePolicyApplicator", course.root_account.global_id]` | 0 |
| `lib/late_policy_applicator.rb:47` | `process` | `U "late_policy_applicator:calculator:Assignment:#{assignment.global_id}", N ["LatePolicyApplicator", assignment.root_account.global_id]` | 0 |
| `lib/missing_policy_applicator.rb:85` | `submissions_bulk_updated` | — | 0 |
| `lib/missing_policy_applicator.rb:89` | `bulk_record_submission_events` | — | 0 |
| `lib/missing_policy_applicator.rb:92` | `create_content_participations` | `S "CreateParticipationsForMissingPolicy:#{assignment.root_account.global_id}"` | 0 |
| `lib/score_statistics_generator.rb:34` | `update_score_statistics` | `U "ScoreStatisticsGenerator:#{course_global_id}", N ["ScoreStatisticsGenerator", global_root_account_id]` | 0 |
| `lib/submission_lifecycle_manager.rb:138` | `recompute` | `S/U cached_due_date:calculator (course or assignment, update_grades)` | 0 |
| `lib/submission_lifecycle_manager.rb:163` | `recompute_users_for_course` | `S/U cached_due_date:calculator (course or assignment, update_grades)` | 0 |
| `lib/submission_lifecycle_manager.rb:169` | `recompute_for_sis_import` | `S/U cached_due_date:calculator (course or assignment, update_grades)` | 0 |
| `lib/submission_lifecycle_manager.rb:174` | `recompute` | `S/U cached_due_date:calculator (course or assignment, update_grades)` | 0 |
| `lib/turnitin/outcome_response_processor.rb:73` | `update_originality_data` | — | ? |
| `lib/turnitin/outcome_response_processor.rb:82` | `new_submission` | — | ? |
| `lib/turnitin/outcome_response_processor.rb:112` | `update_originality_data` | — | ? |
| `lib/user_merge.rb:218` | `recompute_due_dates_and_scores` | — | ? |

## Cross-domain enqueue sites

A second pass over Ruby producers in `app`, `lib` and `gems` found these
additional sites outside the original domain inventories. Some run jobs
already handled by other domains. A row records the caller even when the
handler is shared. Bare keyword names refer to local Ruby variables.
The last column uses the same convention as the first table.

| Site | Method | Scheduling keys | Test enqueues |
|---|---|---|---|
| `app/controllers/brand_configs_controller.rb:255` | `save_and_sync_to_s3!` | — | ? |
| `app/controllers/calendar_events_api_controller.rb:1504` | `create_or_update_events` | — | ? |
| `app/controllers/calendar_events_api_controller.rb:1578` | `create_or_update_events` | — | ? |
| `app/controllers/conferences_controller.rb:366` | `invite_users_from_context` | — | ? |
| `app/controllers/conferences_controller.rb:391` | `invite_users_from_context` | — | ? |
| `app/controllers/context_modules_api_controller.rb:308` | `batch_update_context_modules` | — | ? |
| `app/controllers/discussion_topics_api_controller.rb:373` | `generate` | `singleton: "discussion_topic:insight_generation_for_topic:#{@topic.id}", n_strand: ["discussion_topic:insight_generation:#{Shard.current.database_server.region}", 1]` | ? |
| `app/controllers/enrollments_api_controller.rb:927` | `bulk_enrollment` | — | ? |
| `app/controllers/errors_controller.rb:175` | `send_to_external` | — | ? |
| `app/controllers/files_controller.rb:1182` | `safe_delete_unused_instfs_uuid` | — | 0 |
| `app/controllers/jobs_v2_controller.rb:344` | `run_unstucker!` | — | ? |
| `app/controllers/lti/asset_processor_controller.rb:66` | `notify_asset_processors_of_discussion` | — | 0 |
| `app/controllers/lti/asset_processor_tii_migrations_api_controller.rb:107` | `perform` | `strand: "tii_migration_account_#{account.global_id}"` | ? |
| `app/models/access_token.rb:273` | `used!` | `singleton: "update_access_token_last_user/#{global_id}"` | ? |
| `app/models/alerts/delayed_alert_sender.rb:27` | `evaluate_courses` | `n_strand: ["delayed_alert_sender_evaluate_courses", account.global_id]` | 0 |
| `app/models/announcement.rb:213` | `create_observer_alerts` | — | ? |
| `app/models/announcement.rb:223` | `create_participants_for_course` | — | 0 |
| `app/models/announcement.rb:235` | `sync_participants_with_visibility` | — | 0 |
| `app/models/announcement.rb:274` | `create_participants_for_course` | — | 0 |
| `app/models/asset_user_access_log.rb:237` | `compact` | `strand: strand_name` | ? |
| `app/models/attachment.rb:288` | `infer_encoding` | — | ? |
| `app/models/attachment.rb:291` | `create_thumbnail_size` | `singleton: "attachment_thumbnail_#{global_id}_#{suffix}"` | 0 |
| `app/models/attachment.rb:469` | `add_media_files` | — | ? |
| `app/models/attachment.rb:1597` | `touch` | `singleton: "clear_attachment_permissions_#{global_id}"` | ? |
| `app/models/attachment.rb:1796` | `users_bulk_updated` | — | 0 |
| `app/models/attachment.rb:1816` | `attachments_bulk_deleted` | — | 0 |
| `app/models/attachment.rb:2179` | `submit_to_canvadocs` | `n_strand: "canvadocs_retries"` | ? |
| `app/models/attachment.rb:2704` | `ingest_to_pine` | `n_strand: ["horizon_file_ingestion", context.global_root_account_id], singleton: "horizon_file_ingestion:#{context.global_id}:#{id}"` | ? |
| `app/models/attachment.rb:2727` | `delete_from_pine_job` | `n_strand: ["horizon_file_deletion", context.global_root_account_id], singleton: "horizon_file_deletion:#{context.global_id}:#{id}"` | ? |
| `app/models/authentication_provider.rb:207` | `soft_delete_pseudonyms` | — | 0 |
| `app/models/authentication_provider.rb:218` | `restore_soft_deleted_pseudonyms` | — | 0 |
| `app/models/brand_config.rb:93` | `clear_dependent_caches` | `singleton: "brand_config_clear_caches_#{shard.id}_#{md5}"` | 0 |
| `app/models/context_external_tool.rb:1296` | `migrate_content_to_1_3` | — | 0 |
| `app/models/context_external_tool.rb:1317` | `prepare_direct_batch_for_migration` | `n_strand: ["ContextExternalTool#migrate_content_to_1_3", tool_id]` | 0 |
| `app/models/context_external_tool.rb:1327` | `prepare_indirect_batch_for_migration` | `n_strand: ["ContextExternalTool#migrate_content_to_1_3", tool_id]` | 0 |
| `app/models/context_external_tool.rb:1338` | `mark_migration_completed` | `n_strand: ["ContextExternalTool#migrate_content_to_1_3", tool_id]` | 0 |
| `app/models/context_external_tool.rb:1540` | `update_unified_tool_id` | — | ? |
| `app/models/context_module.rb:100` | `evaluate_all_progressions` | `n_strand: ["evaluate_module_progressions", global_context_id], singleton: "evaluate_module_progressions:#{global_id}"` | 0 |
| `app/models/context_module.rb:115` | `evaluate_all_progressions` | `n_strand: ["evaluate_module_progressions", global_context_id], singleton: "evaluate_module_progressions:#{global_id}"` | 0 |
| `app/models/context_module.rb:120` | `recalculate_context_module_actions!` | `n_strand: ["evaluate_discussion_topic_progressions", global_context_id], singleton: "evaluate_discussion_topic_progressions:#{dt.global_id}"` | 0 |
| `app/models/context_module.rb:325` | `update_downstreams` | `n_strand: "context_module_update_downstreams"` | 0 |
| `app/models/context_module_progression.rb:353` | `evaluate!` | — | 0 |
| `app/models/context_module_progression.rb:517` | `evaluate!` | `n_strand: ["dependent_progression_reevaluation", context_module.global_context_id]` | 0 |
| `app/models/course_pace.rb:145` | `publish` | `singleton: "course_pace_publish:#{global_id}"` | ? |
| `app/models/developer_key.rb:550` | `manage_external_tools_multi_shard` | — | ? |
| `app/models/developer_key.rb:553` | `manage_external_tools_on_shard` | — | ? |
| `app/models/developer_key.rb:559` | `manage_external_tools_on_shard` | — | ? |
| `app/models/developer_key.rb:726` | `invalidate_access_tokens!` | — | 0 |
| `app/models/discussion_entry.rb:508` | `context_module_action` | — | 0 |
| `app/models/discussion_entry.rb:843` | `notify_asset_processors_of_discussion` | — | 0 |
| `app/models/discussion_entry.rb:853` | `notify_asset_processors_of_discussion` | — | 0 |
| `app/models/discussion_topic.rb:362` | `update_based_on_date` | — | ? |
| `app/models/discussion_topic.rb:379` | `refresh_subtopics` | `singleton: "refresh_subtopics_#{global_id}"` | 0 |
| `app/models/discussion_topic.rb:1319` | `invalidate_all_recent_stream_items` | — | 0 |
| `app/models/discussion_topic/materialized_view.rb:147` | `update_materialized_view` | `singleton: "materialized_discussion:#{Shard.birth.activate { discussion_topic_id }}"` | ? |
| `app/models/discussion_topic/materialized_view.rb:164` | `update_materialized_view` | `singleton: proc` | ? |
| `app/models/enrollment.rb:289` | `re_send_confirmation_if_invited!` | `singleton: "send_enrollment_invitations_#{global_id}"` | ? |
| `app/models/enrollment.rb:778` | `add_to_favorites` | — | 0 |
| `app/models/enrollment/batch_state_updater.rb:259` | `force_recalculation` | `n_strand: [n_strand_root, root_account.global_id]` | 0 |
| `app/models/enrollment_term.rb:85` | `touch_all_courses` | `singleton: "EnrollmentTerm#touch_all_courses_#{global_id}"` | 0 |
| `app/models/enrollment_term.rb:88` | `invalidate_states_for_term` | `singleton: "EnrollmentState.invalidate_states_for_term_#{global_id}_#{enrollment_type}"` | 0 |
| `app/models/epub_export.rb:125` | `export` | — | ? |
| `app/models/epub_export.rb:136` | `mark_exported` | — | ? |
| `app/models/epub_export.rb:143` | `generate` | — | ? |
| `app/models/epub_export.rb:183` | `convert_to_epub` | — | ? |
| `app/models/folder.rb:665` | `clear_downstream_permissions` | `singleton: "clear_downstream_permissions_#{global_id}"` | 0 |
| `app/models/folder.rb:668` | `clear_permissions_cache` | `singleton: "clear_permissions_cache_#{global_id}"` | ? |
| `app/models/folder.rb:669` | `clear_active_users_cache` | `singleton: "clear_active_users_cache_#{global_id}"` | ? |
| `app/models/group_and_membership_importer.rb:39` | `import_groups_from_attachment` | `strand: ["import_groups_from_attachment", import_obj.is_a?(Course) ? import_obj.global_id : import_obj.context.global_id]` | ? |
| `app/models/group_category.rb:541` | `assign_unassigned_members` | — | ? |
| `app/models/institutional_tag.rb:67` | `cascade_archive_associations` | `singleton: "InstitutionalTag#cascade_archive_associations_#{global_id}"` | 0 |
| `app/models/institutional_tag_category.rb:55` | `cascade_archive_tags` | `singleton: "InstitutionalTagCategory#cascade_archive_tags_#{global_id}"` | 0 |
| `app/models/lti/tool_configuration.rb:177` | `update_unified_tool_id` | — | ? |
| `app/models/master_courses/master_migration.rb:72` | `start_new_migration!` | `singleton: "retry_start_master_migration_#{master_template.global_id}"` | ? |
| `app/models/master_courses/master_migration.rb:132` | `perform_exports` | — | ? |
| `app/models/master_courses/master_template.rb:105` | `destroy_subscriptions` | `n_strand: ["master_courses_destroy_subscriptions", course.global_root_account_id]` | 0 |
| `app/models/scheduled_post.rb:59` | `process_scheduled_posts` | — | ? |
| `app/models/scheduled_post.rb:133` | `post_scheduled_submissions` | `n_strand:` | ? |
| `app/models/scheduled_post.rb:152` | `post_scheduled_comments` | `n_strand:` | ? |
| `app/models/scheduled_publication.rb:47` | `publish_if_scheduled` | — | ? |
| `app/models/web_zip_export.rb:42` | `generate` | — | ? |
| `app/models/web_zip_export.rb:62` | `convert_to_offline_web_zip` | — | ? |
| `app/models/wiki_page.rb:762` | `ingest_to_pine` | `n_strand: ["horizon_wiki_ingestion", context.global_root_account_id], singleton: "horizon_wiki_ingestion:#{context.global_id}:#{id}"` | ? |
| `app/models/wiki_page.rb:812` | `delete_from_pine_job` | `n_strand: ["horizon_wiki_deletion", context.global_root_account_id], singleton: "horizon_wiki_deletion:#{context.global_id}:#{id}"` | ? |
| `app/services/accessibility/course_scan_service.rb:43` | `scan` | `n_strand:, singleton:` | ? |
| `app/services/accessibility/course_statistic_calculator_service.rb:35` | `perform_calculation` | `n_strand: [SCAN_TAG, course.account.global_id], singleton: "#{SCAN_TAG}_#{course.global_id}"` | ? |
| `app/services/accessibility/resource_scanner_service.rb:44` | `scan_resource` | `n_strand: [SCAN_TAG, account_id], singleton: singleton_key` | ? |
| `app/services/accessibility/user_course_scan_service.rb:46` | `perform_scan` | `n_strand:, singleton:` | ? |
| `app/services/differentiation_tag/jobs/workers/tag_override_converter_worker.rb:23` | `perform` | — | ? |
| `app/services/lti/platform_notification_service.rb:128` | `post` | `strand: "lti_platform_notification_service_development"` | ? |
| `app/services/video_caption_service.rb:37` | `poll_if_we_can_request_captions_yet` | — | ? |
| `app/services/video_caption_service.rb:67` | `request_to_start_caption_generation` | — | ? |
| `app/services/video_caption_service.rb:69` | `poll_if_we_can_request_captions_yet` | — | ? |
| `app/services/video_caption_service.rb:79` | `check_if_captions_are_ready` | — | ? |
| `app/services/video_caption_service.rb:81` | `request_to_start_caption_generation` | — | ? |
| `app/services/video_caption_service.rb:93` | `check_if_captions_are_ready` | — | ? |
| `app/services/youtube_migration_service.rb:78` | `scan` | `n_strand:` | ? |
| `app/services/youtube_migration_service.rb:233` | `perform_conversion` | `n_strand:` | ? |
| `app/services/youtube_migration_service.rb:260` | `perform_selected_conversions` | `n_strand:` | ? |
| `lib/canvas/live_events_callbacks.rb:184` | `dispatch_live_event` | `singleton: singleton_key` | 0 |
| `lib/canvas_operations/base_operation.rb:94` | `run` | — | 0 |
| `lib/canvas_operations/base_operation.rb:98` | `run` | — | ? |
| `lib/canvas_operations/data_fixup.rb:232` | `process_range` | `n_strand:` | 0 |
| `lib/canvas_operations/data_fixup_concerns/auditing.rb:97` | `delete_audit_attachment` | `n_strand: "data_fixup_audit_cleanup", singleton: "data_fixup_audit_cleanup/#{attachment.global_id}"` | ? |
| `lib/data_fixup/add_attachment_associations_to_all_assets.rb:111` | `process_calendar_event_children_batch` | `n_strand: ["DataFixup::AddAttachmentAssociationsToAssets", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/add_attachment_associations_to_all_assets.rb:151` | `process_discussion_topic_children_batch` | `n_strand: ["DataFixup::AddAttachmentAssociationsToAssets", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/add_attachment_associations_to_all_assets.rb:192` | `filter_data_and_process` | `n_strand: ["DataFixup::AddAttachmentAssociationsToAssets", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/add_attachment_associations_to_assets.rb:58` | `process_model_and_create_attachment_association` | `n_strand: ["DataFixup::AddAttachmentAssociationsToAssets", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/add_media_data_attribute_to_iframes.rb:105` | `update_active_records` | `n_strand: ["DataFixup::AddMediaDataAttributeToIframes", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/add_media_id_and_style_display_attributes_to_iframes.rb:109` | `update_active_records` | `n_strand: ["DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/clear_feature_flags.rb:23` | `run` | `n_strand: "DataFixup::ClearFeatureFlags:#{feature_flag}:#{Shard.current.database_server.id}"` | 0 |
| `lib/data_fixup/create_media_objects_for_media_attachments_lacking.rb:176` | `extract_attachment_ids_and_fix` | `n_strand: ["DataFixup::CreateMediaObjectsForMediaAttachmentsLacking", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/create_media_objects_for_media_attachments_lacking.rb:186` | `main_fix_method` | `n_strand: ["DataFixup::CreateMediaObjectsForMediaAttachmentsLacking", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/get_media_from_notorious_into_instfs.rb:76` | `fix_these` | `n_strand: ["DataFixup::GetMediaFromNotoriousIntoInstfs", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/import_instfs_attachments.rb:121` | `run` | — | ? |
| `lib/data_fixup/move_feature_flags_to_settings.rb:35` | `invalidate_inherited_caches` | — | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:225` | `__send__` | `n_strand: ["root_account_id_backfill", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/populate_root_account_id_on_models.rb:585` | `run` | `singleton: "root_account_id_backfill_strand_#{Shard.current.id}"` | 0 |
| `lib/data_fixup/populate_root_account_ids_on_communication_channels.rb:33` | `update_root_account_ids` | — | 0 |
| `lib/data_fixup/recalculate_section_override_dates.rb:31` | `run_for_shard` | `n_strand: ["RecalculateSectionOverrideDates.run_for_shard", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/replace_media_object_links_for_media_attachment_links.rb:190` | `update_active_records` | `n_strand: ["DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/replace_media_object_links_for_media_attachment_links.rb:207` | `update_dataset` | `n_strand: ["DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/set_sizing_for_media_attachment_iframes.rb:80` | `update_active_records` | `n_strand: ["DataFixup::SetSizingForMediaAttachmentIframes", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/set_sizing_for_media_attachment_iframes.rb:90` | `update_dataset` | `n_strand: ["DataFixup::SetSizingForMediaAttachmentIframes", Shard.current.database_server.id]` | 0 |
| `lib/data_fixup/update_developer_key_scopes.rb:56` | `run_on_range` | `n_strand: ["DataFixup::UpdateDeveloperKeyScopes", Shard.current.database_server.id]` | 0 |
| `lib/feature_flags/hooks.rb:103` | `invalidate_cache_key` | — | 0 |
| `lib/feature_flags/hooks.rb:104` | `invalidate_cache_key` | — | 0 |
| `lib/feature_flags/hooks.rb:154` | `provision_account_for_ai_experiences` | `singleton: "ai_experience_provision:#{context.uuid}"` | ? |
| `lib/feature_flags/hooks.rb:183` | `all_courses` | `n_strand: ["rollback_assignment_states", context.global_id]` | 0 |
| `lib/lti/content_item_util.rb:40` | `__send__` | — | ? |
| `lib/support_helpers/controller_helpers.rb:31` | `monitor_and_fix` | — | 0 |
