ROOT = File.expand_path("../../..", __dir__)
W = ENV.fetch("WORK", "/tmp/route-groups")

# group => controllers or controller#action. Action entries win over controller entries.
GROUPS = {
  "chrome" => %w[release_notes conversations#unread_count content_shares#unread_count lti/platform_storage
                 microfrontends_release_tag_override info errors horizon plugins UNROUTED],
  "auth" => %w[login login/canvas login/cas login/ldap login/saml authentication_providers pseudonyms
               oauth2_provider tokens communication_channels self_enrollments],
  "dev-keys" => %w[developer_keys developer_key_account_bindings scopes_api],
  "dashboard" => %w[planner planner_notes planner_overrides users#user_dashboard users#dashboard_cards
                    users#dashboard_sidebar users#show_k5_dashboard users#todo_items users#todo_item_count
                    users#dashboard_view users#dashboard_stream_items users#activity_stream
                    users#activity_stream_summary users#ignore_item users#ignore_stream_item users#ignore_all_stream_items
                    users#set_dashboard_positions users#get_dashboard_positions users#upcoming_events
                    users#missing_submissions courses#activity_stream_summary history favorites course_nicknames],
  "users" => %w[users profile user_lists custom_data notification_preferences page_views user_observees
                observer_alerts_api observer_alert_thresholds_api observer_pairing_codes_api comm_messages_api messages],
  "courses" => %w[courses context tabs syllabus_api course_tag_conversion],
  "enrollments" => %w[sections enrollments_api terms terms_api temporary_enrollment_pairings_api],
  "accounts" => %w[accounts sub_accounts admins role_overrides permissions_help account_notifications
                   account_reports brand_configs shared_brand_configs csp_settings alerts services_api],
  "feature-flags" => %w[feature_flags],
  "sis-jobs" => %w[sis_imports_api sis_import_errors_api sis_api jobs jobs_v2 progress],
  "audit" => %w[grade_change_audit_api authentication_audit_api course_audit_api],
  "assignments" => %w[assignments assignments_api assignment_groups assignment_groups_api assignment_overrides
                      learning_object_dates external_content assignment_extensions],
  "submissions" => %w[submissions_api submissions submission_comments_api submission_comments peer_reviews_api
                      submissions/previews submissions/anonymous_previews],
  "gradebook" => %w[gradebooks gradebook_settings custom_gradebook_columns_api custom_gradebook_column_data_api
                    gradebook_filters_api gradebook_uploads gradebook_csvs gradebook_history_api late_policy],
  "speedgrader" => %w[gradebooks#speed_grader gradebooks#speed_grader_settings provisional_grades
                      anonymous_provisional_grades moderation_set rubric_assessments],
  "grading-config" => %w[grading_periods grading_period_sets grading_standards grading_standards_api
                         grading_schemes_json account_grading_settings],
  "modules" => %w[context_modules context_modules_api context_module_items_api module_assignment_overrides
                  conditional_release/rules conditional_release/stats],
  "discussions" => %w[discussion_topics discussion_topics_api discussion_entries discussion_topic_users
                      announcements announcements_api external_feeds],
  "pages" => %w[wiki_pages wiki_pages_api page_comments],
  "files" => %w[files folders usage_rights file_previews media_objects canvadoc_sessions content_shares],
  "calendar" => %w[calendars calendar_events calendar_events_api appointment_groups account_calendars_api],
  "inbox" => %w[conversations search],
  "quizzes" => %w[quizzes/quizzes quizzes/quizzes_api quizzes/quiz_assignment_overrides quizzes/quiz_questions
                  quizzes/quiz_groups quizzes/quiz_submissions quizzes/quiz_submissions_api
                  quizzes/quiz_submission_events quizzes/quiz_submission_events_api quizzes/quiz_submission_files
                  quizzes/quiz_submission_questions quizzes/quiz_submission_users quizzes/quiz_reports
                  quizzes/quiz_statistics quizzes/quiz_ip_filters quizzes/outstanding_quiz_submissions
                  quizzes/quiz_extensions quizzes/course_quiz_extensions quizzes_next/quizzes_api
                  question_banks assessment_questions],
  "outcomes-rubrics" => %w[outcome_results outcome_groups_api outcomes_api outcomes outcome_imports_api
                           outcome_proficiency_api outcomes_academic_benchmark_import_api lmgb_user_details
                           learning_mastery_gradebook_settings_api rubrics rubrics_api rubric_associations
                           live_assessments/assessments live_assessments/results],
  "groups-collab" => %w[groups group_categories group_memberships collaborations conferences],
  "lti" => %w[lti/lti_apps external_tools lti_api lti/ims/authorization lti/ims/authentication lti/ims/tool_proxy
              lti/ims/tool_consumer_profile lti/tool_proxy lti/originality_reports_api lti/plagiarism_assignments_api
              lti/users_api lti/tool_default_icon lti/asset_processor_launch lti/eula_launch test/mock_lti],
  "migrations" => %w[content_migrations content_imports content_exports content_exports_api migration_issues
                     master_courses/master_templates epub_exports],
  "accessibility" => %w[accessibility accessibility/course_scan accessibility/preview accessibility/issue_summary
                        accessibility/resource_scan accessibility_issues],
  "pacing" => %w[course_pacing/pace_contexts_api course_paces blackout_dates],
  "eportfolios" => %w[eportfolios eportfolio_categories eportfolio_entries eportfolios_api],
  "polls-ai" => %w[polling/polls polling/poll_choices polling/poll_sessions polling/poll_submissions
                   ai_experiences ai_conversations smart_search],
  "graphql" => %w[graphql],
}
def group_of(ctrl, action)
  @idx ||= GROUPS.flat_map { |g, ms| ms.map { [_1, g] } }.to_h
  @idx["#{ctrl}##{action}"] || @idx[ctrl] || raise("unassigned #{ctrl}##{action}")
end
