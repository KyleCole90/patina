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
