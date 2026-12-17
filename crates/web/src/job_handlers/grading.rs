//! Grading callbacks that need the application's module progression engine.
mod alert;
mod assessment;
mod asset;
mod autograde;
mod bulk;
mod bulk_job;
pub(super) mod capture;
mod contribution;
mod course_callbacks;
mod criteria;
mod csv;
mod dates;
mod discussion;
mod document;
mod feedback;
mod gradebook_import;
mod insight;
mod lti_download;
mod members;
mod more_callbacks;
mod outcome_graph;
mod outcome_import;
mod outcome_parse;
mod outsvc;
mod pace_publish;
mod plagiarism;
mod portfolio;
mod progression;
mod provider_callbacks;
mod reports;
mod rubric_import;
mod ruby_zip;
pub(super) mod scheduled;
mod small_jobs;
mod state_callbacks;
pub(in crate::job_handlers) mod submit_homework;
mod supplement;
mod text;
mod ticket;
pub(super) mod tii_outcome;
mod tool_jobs;
mod topic_callbacks;
mod zipper;
use super::Call;
use canvas_db::{module_events as events, modules_rows as modules};
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::Clock;
use canvas_web_core::routes::modules::module_action::{self, ActionEnv};

pub(super) const TAGS: &[&str] = &[
    "DiscussionTopicInsight#generate",
    "ContextExternalTool#migrate_content_to_1_3",
    "ContextExternalTool#prepare_direct_batch_for_migration",
    "ContextExternalTool#prepare_indirect_batch_for_migration",
    "ContextExternalTool#mark_migration_completed",
    "DeveloperKey#manage_external_tools_multi_shard",
    "DeveloperKey#manage_external_tools_multi_shard_in_region",
    "ErrorReport#send_to_external",
    "GroupAndMembershipImporter#import_groups_from_attachment",
    "Attachment#safe_delete_unused_instfs_uuid",
    "JobsV2Controller.run_unstucker!",
    "WebConference#invite_users_from_context",
    "BigBlueButtonConference#invite_users_from_context",
    "WimbaConference#invite_users_from_context",
    "LtiConference#invite_users_from_context",
    "Enrollment::BulkUpdate#bulk_enrollment",
    "CoursePace#publish",
    "GroupCategory#assign_unassigned_members",
    "Attachment#touch",
    "Courses::TimetableEventBuilder#create_or_update_events",
    "WikiPage#publish_if_scheduled",
    "DiscussionTopic#refresh_subtopics",
    "DiscussionTopic#update_based_on_date",
    "Announcement#update_based_on_date",
    "Announcement#create_participants_for_course",
    "Announcement#sync_participants_with_visibility",
    "Announcement#create_observer_alerts",
    "DiscussionTopic::MaterializedView#update_materialized_view",
    "AuthenticationProvider::Apple#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::Apple#soft_delete_pseudonyms",
    "AuthenticationProvider::Canvas#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::Canvas#soft_delete_pseudonyms",
    "AuthenticationProvider::CAS#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::CAS#soft_delete_pseudonyms",
    "AuthenticationProvider::Clever#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::Clever#soft_delete_pseudonyms",
    "AuthenticationProvider::Facebook#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::Facebook#soft_delete_pseudonyms",
    "AuthenticationProvider::GitHub#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::GitHub#soft_delete_pseudonyms",
    "AuthenticationProvider::Google#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::Google#soft_delete_pseudonyms",
    "AuthenticationProvider::LDAP#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::LDAP#soft_delete_pseudonyms",
    "AuthenticationProvider::LinkedIn#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::LinkedIn#soft_delete_pseudonyms",
    "AuthenticationProvider::Microsoft#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::Microsoft#soft_delete_pseudonyms",
    "AuthenticationProvider::OpenIDConnect#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::OpenIDConnect#soft_delete_pseudonyms",
    "AuthenticationProvider::SamlIdpDiscovery#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::SamlIdpDiscovery#soft_delete_pseudonyms",
    "AuthenticationProvider::SAML#restore_soft_deleted_pseudonyms",
    "AuthenticationProvider::SAML#soft_delete_pseudonyms",
    "Lti::NavigationCache#invalidate_cache_key",
    "EnrollmentState.invalidate_states_for_term",
    "DeveloperKey#invalidate_access_tokens!",
    "Folder#clear_permissions_cache",
    "Folder#clear_active_users_cache",
    "StudentEnrollment#add_to_favorites",
    "StudentEnrollment#re_send_confirmation_if_invited!",
    "TeacherEnrollment#add_to_favorites",
    "TeacherEnrollment#re_send_confirmation_if_invited!",
    "TaEnrollment#add_to_favorites",
    "TaEnrollment#re_send_confirmation_if_invited!",
    "StudentViewEnrollment#add_to_favorites",
    "StudentViewEnrollment#re_send_confirmation_if_invited!",
    "DesignerEnrollment#add_to_favorites",
    "DesignerEnrollment#re_send_confirmation_if_invited!",
    "ObserverEnrollment#add_to_favorites",
    "ObserverEnrollment#re_send_confirmation_if_invited!",
    "Course#batch_update_context_modules",
    "ContextModule#update_downstreams",
    "AccessToken#used!",
    "EnrollmentTerm#touch_all_courses",
    "ContentZipper.process_attachment",
    "Rubric.process_generate_criteria_via_llm",
    "Rubric.process_regenerate_criteria_via_llm",
    "Turnitin::OutcomeResponseProcessor#new_submission",
    "Turnitin::OutcomeResponseProcessor#update_originality_data",
    "BasicLTI::BasicOutcomes::LtiResponse.fetch_attachment_and_save_submission",
    "BasicLTI::BasicOutcomes::LtiResponse::Legacy.fetch_attachment_and_save_submission",
    "Assignment#generate_comments_from_files",
    "OutcomeImport#run",
    "Mutations::ImportOutcomes.execute",
    "Attachment.submit_to_canvadocs",
    "Attachment#submit_to_canvadocs",
    "Submission#check_turnitin_status",
    "Submission#check_vericite_status",
    "Submission#submit_to_turnitin",
    "Submission#submit_to_vericite",
    "Lti::AssetProcessorDiscussionNotifier.notify_asset_processors_of_discussion",
    "DiscussionEntry#context_module_action",
    "DiscussionTopic#recalculate_context_module_actions!",
    "ContextModuleProgression#evaluate!",
    "ScheduledPost.process_scheduled_posts",
    "Assignment#post_scheduled_submissions",
    "Assignment#post_scheduled_comments",
    "Quizzes::QuizStatistics#__process_csv_job",
    "GradebookImporter.create_from",
    "RubricAssessmentImport#run",
    "RubricImport#run",
    "Lti::AssetProcessorNotifier.notify_asset_processors",
    "AutoGradeOrchestrationService#run_auto_grader",
    "Outcomes::StudentOutcomeRollupCalculationService.call",
    "Outcomes::CourseOutcomeRollupCalculationService.call",
    "Outcomes::AccountOutcomeRollupOrchestrator.perform_rollup_calculation",
    "Assignment#call_outcome_alignment_service_clone",
    "OutcomesService::Service.toggle_feature_flag",
    "AssignmentUtil.process_due_date_reminder",
    "Submission#extract_text",
    "Assignment::BulkUpdate#run",
    "Assignment#do_notifications!",
    "Assignment.remove_user_as_final_grader_immediately",
    "Assignment#do_auto_peer_review",
    "Assignment#grade_students_in_group_by_ids",
    "Assignment#hide_submissions",
    "Assignment#post_submissions",
    "Assignment#multiple_module_actions",
    "Assignment#recalculate_module_progressions",
    "Assignment#run_if_overrides_changed!",
    "Quizzes::OutstandingQuizSubmissionManager.grade_by_course",
    "Quizzes::OutstandingQuizSubmissionManager#grade_by_ids",
    "Quizzes::Quiz#run_if_overrides_changed!",
    "Quizzes::Quiz#destroy_related_submissions",
    "Quizzes::SubmissionGrader#update_outcomes",
    "Quizzes::QuizRegrader::Regrader.regrade!",
    "Quizzes::Quiz#update_existing_submissions",
    "ContextModule#evaluate_all_progressions",
    "ConditionalRelease::OverrideHandler.handle_grade_change",
    "Course#generate_csv",
    "LiveAssessments::Assessment#generate_submissions_for",
    "Gradebook::ApplyScoreToUngradedSubmissions.process_apply_score",
    "Gradebook::FinalGradeOverrides.process_bulk_update",
    "OutcomeProficiency#update_associated_rubrics",
    "OutcomeGroupsApiController.add_outcome_group_async",
    "LearningOutcome#update_associated_rubrics",
    "RubricAssessment#update_outcomes_for_assessment",
    "Submission.process_bulk_update",
    "Submission#context_module_action",
    submit_homework::COPY_WORKER_TAG,
    submit_homework::SUBMIT_WORKER_TAG,
];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if matches!(
        call.tag.as_str(),
        submit_homework::COPY_WORKER_TAG | submit_homework::SUBMIT_WORKER_TAG
    ) {
        return submit_homework::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "AutoGradeOrchestrationService#run_auto_grader"
    ) {
        return autograde::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Lti::AssetProcessorNotifier.notify_asset_processors"
    ) {
        return asset::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "RubricImport#run") {
        return rubric_import::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "RubricAssessmentImport#run") {
        return assessment::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "GradebookImporter.create_from") {
        return gradebook_import::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Quizzes::QuizStatistics#__process_csv_job"
    ) {
        return reports::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "ScheduledPost.process_scheduled_posts"
            | "Assignment#post_scheduled_submissions"
            | "Assignment#post_scheduled_comments"
    ) {
        return scheduled::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "ContextModuleProgression#evaluate!") {
        return progression::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "DiscussionEntry#context_module_action"
            | "DiscussionTopic#recalculate_context_module_actions!"
    ) {
        return discussion::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Lti::AssetProcessorDiscussionNotifier.notify_asset_processors_of_discussion"
    ) {
        return contribution::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Submission#check_turnitin_status"
            | "Submission#check_vericite_status"
            | "Submission#submit_to_turnitin"
            | "Submission#submit_to_vericite"
    ) {
        return plagiarism::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Attachment.submit_to_canvadocs" | "Attachment#submit_to_canvadocs"
    ) {
        return document::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "Mutations::ImportOutcomes.execute") {
        return outcome_graph::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "OutcomeImport#run") {
        return outcome_import::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "Assignment#generate_comments_from_files") {
        return feedback::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "BasicLTI::BasicOutcomes::LtiResponse.fetch_attachment_and_save_submission"
            | "BasicLTI::BasicOutcomes::LtiResponse::Legacy.fetch_attachment_and_save_submission"
    ) {
        return lti_download::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Turnitin::OutcomeResponseProcessor#new_submission"
            | "Turnitin::OutcomeResponseProcessor#update_originality_data"
    ) {
        return tii_outcome::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Rubric.process_generate_criteria_via_llm" | "Rubric.process_regenerate_criteria_via_llm"
    ) {
        return criteria::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "ContentZipper.process_attachment") {
        return zipper::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Course#batch_update_context_modules"
            | "ContextModule#update_downstreams"
            | "AccessToken#used!"
            | "EnrollmentTerm#touch_all_courses"
    ) {
        return supplement::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "DeveloperKey#invalidate_access_tokens!"
            | "Folder#clear_permissions_cache"
            | "Folder#clear_active_users_cache"
            | "StudentEnrollment#add_to_favorites"
            | "StudentEnrollment#re_send_confirmation_if_invited!"
            | "TeacherEnrollment#add_to_favorites"
            | "TeacherEnrollment#re_send_confirmation_if_invited!"
            | "TaEnrollment#add_to_favorites"
            | "TaEnrollment#re_send_confirmation_if_invited!"
            | "StudentViewEnrollment#add_to_favorites"
            | "StudentViewEnrollment#re_send_confirmation_if_invited!"
            | "DesignerEnrollment#add_to_favorites"
            | "DesignerEnrollment#re_send_confirmation_if_invited!"
            | "ObserverEnrollment#add_to_favorites"
            | "ObserverEnrollment#re_send_confirmation_if_invited!"
    ) {
        return more_callbacks::perform(env, call).await;
    }
    if call.tag == "EnrollmentState.invalidate_states_for_term" {
        return state_callbacks::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "AuthenticationProvider::Apple#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::Apple#soft_delete_pseudonyms"
            | "AuthenticationProvider::Canvas#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::Canvas#soft_delete_pseudonyms"
            | "AuthenticationProvider::CAS#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::CAS#soft_delete_pseudonyms"
            | "AuthenticationProvider::Clever#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::Clever#soft_delete_pseudonyms"
            | "AuthenticationProvider::Facebook#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::Facebook#soft_delete_pseudonyms"
            | "AuthenticationProvider::GitHub#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::GitHub#soft_delete_pseudonyms"
            | "AuthenticationProvider::Google#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::Google#soft_delete_pseudonyms"
            | "AuthenticationProvider::LDAP#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::LDAP#soft_delete_pseudonyms"
            | "AuthenticationProvider::LinkedIn#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::LinkedIn#soft_delete_pseudonyms"
            | "AuthenticationProvider::Microsoft#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::Microsoft#soft_delete_pseudonyms"
            | "AuthenticationProvider::OpenIDConnect#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::OpenIDConnect#soft_delete_pseudonyms"
            | "AuthenticationProvider::SamlIdpDiscovery#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::SamlIdpDiscovery#soft_delete_pseudonyms"
            | "AuthenticationProvider::SAML#restore_soft_deleted_pseudonyms"
            | "AuthenticationProvider::SAML#soft_delete_pseudonyms"
            | "Lti::NavigationCache#invalidate_cache_key"
    ) {
        return provider_callbacks::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "WikiPage#publish_if_scheduled"
            | "DiscussionTopic#refresh_subtopics"
            | "DiscussionTopic#update_based_on_date"
            | "Announcement#update_based_on_date"
            | "Announcement#create_participants_for_course"
            | "Announcement#sync_participants_with_visibility"
            | "Announcement#create_observer_alerts"
            | "DiscussionTopic::MaterializedView#update_materialized_view"
    ) {
        return topic_callbacks::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "GroupCategory#assign_unassigned_members"
            | "Attachment#touch"
            | "Courses::TimetableEventBuilder#create_or_update_events"
    ) {
        return course_callbacks::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "CoursePace#publish") {
        return pace_publish::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "Enrollment::BulkUpdate#bulk_enrollment") {
        return bulk_job::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Attachment#safe_delete_unused_instfs_uuid"
            | "JobsV2Controller.run_unstucker!"
            | "WebConference#invite_users_from_context"
            | "BigBlueButtonConference#invite_users_from_context"
            | "WimbaConference#invite_users_from_context"
            | "LtiConference#invite_users_from_context"
    ) {
        return small_jobs::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "GroupAndMembershipImporter#import_groups_from_attachment"
    ) {
        return members::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "ErrorReport#send_to_external") {
        return ticket::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "ContextExternalTool#migrate_content_to_1_3"
            | "ContextExternalTool#prepare_direct_batch_for_migration"
            | "ContextExternalTool#prepare_indirect_batch_for_migration"
            | "ContextExternalTool#mark_migration_completed"
            | "DeveloperKey#manage_external_tools_multi_shard"
            | "DeveloperKey#manage_external_tools_multi_shard_in_region"
    ) {
        return tool_jobs::perform(env, call).await;
    }
    if matches!(call.tag.as_str(), "DiscussionTopicInsight#generate") {
        return insight::perform(env, call).await;
    }
    if call.tag.starts_with("Outcomes::") {
        return canvas_web_grading::routes::outcomes_rubrics::rollup_job(env, call).await;
    }
    if matches!(
        call.method.as_str(),
        "call_outcome_alignment_service_clone" | "toggle_feature_flag"
    ) {
        return outsvc::perform(env, call).await;
    }
    if call.tag == "AssignmentUtil.process_due_date_reminder" {
        return alert::perform(env, call).await;
    }
    if call.tag == "Submission#extract_text" {
        return text::perform(env, call).await;
    }
    if call.tag == "Assignment::BulkUpdate#run" {
        return dates::perform(env, call).await;
    }
    if call.tag == "Assignment#do_notifications!" {
        let R::ActiveRecord { id, .. } = &call.receiver else {
            return Err(JobError::new("Invalid assignment notification receiver"));
        };
        return dates::notify(env, *id).await;
    }
    if call.tag == "OutcomeGroupsApiController.add_outcome_group_async" {
        return canvas_web_grading::routes::outcomes_rubrics::import_group_job(env, call).await;
    }
    if call.tag == "Assignment#grade_students_in_group_by_ids" {
        return bulk::group_batch(env, call).await;
    }
    if call.tag == "Submission.process_bulk_update" {
        return bulk::perform(env, call).await;
    }
    if call.method == "update_associated_rubrics" {
        return update_associated_rubrics(env, call).await;
    }
    if matches!(call.method.as_str(), "grade_by_course" | "grade_by_ids") {
        return grade_outstanding(env, call).await;
    }
    if call.tag == "Gradebook::ApplyScoreToUngradedSubmissions.process_apply_score" {
        return canvas_web_grading::routes::gradebook::apply_score(super::app(), env, call).await;
    }
    if call.tag == "Gradebook::FinalGradeOverrides.process_bulk_update" {
        return canvas_web_grading::routes::gradebook::update_overrides(super::app(), env, call)
            .await;
    }
    let invalid = || JobError::new(format!("Invalid arguments for {}", call.tag));
    if call.tag == "ConditionalRelease::OverrideHandler.handle_grade_change" {
        let [
            R::ActiveRecord { class: p, .. },
            R::ActiveRecord { class, id },
        ] = call.args.as_slice()
        else {
            return Err(invalid());
        };
        if p != "Progress" || class != "Submission" {
            return Err(invalid());
        }
        let submission = canvas_db::submissions_grading::load_submission_by_id(env.pool, *id)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
        if submission.workflow_state != "graded" || submission.posted_at.is_none() {
            return Ok(());
        }
        let course = modules::find_course(env.pool, submission.course_id)
            .await?
            .ok_or_else(|| JobError::not_found("Course"))?;
        let root = canvas_db::accounts::find(env.pool, course.root_account_id)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let service = canvas_web_core::api::Call {
            ctx: canvas_web_core::Ctx::for_service(
                super::app(),
                Clock::Frozen(env.now().and_utc()),
                root,
            ),
            params: Default::default(),
            enc: Default::default(),
            origin: "http://localhost".into(),
        };
        return canvas_web_modules::routes::modules::handle_grade_change(
            &service,
            &course,
            &submission,
        )
        .await
        .map_err(|e| JobError::new(e.0));
    }
    if call.tag == "RubricAssessment#update_outcomes_for_assessment" {
        let R::ActiveRecord { id, .. } = &call.receiver else {
            return Err(invalid());
        };
        let ids = match call.args.as_slice() {
            [] => return Ok(()),
            [R::Array(ids)] if ids.is_empty() => return Ok(()),
            [R::Array(ids)] => ids
                .iter()
                .map(|value| match value {
                    R::Int(id) => Ok(*id),
                    R::Str(s) => s.parse().map_err(|_| invalid()),
                    _ => Err(invalid()),
                })
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err(invalid()),
        };
        return canvas_web_submissions::routes::speedgrader::update_assessment_outcomes(
            super::app(),
            env,
            *id,
            &ids,
        )
        .await;
    }
    if call.tag == "Quizzes::QuizRegrader::Regrader.regrade!" {
        use canvas_db::quizzes_store as quizzes;
        let [R::Hash(opts)] = call.args.as_slice() else {
            return Err(invalid());
        };
        let get = |name: &str| {
            opts.iter()
                .find_map(|(k, v)| matches!(k,R::Str(s)|R::Symbol(s) if s==name).then_some(v))
        };
        let Some(R::ActiveRecord { class, id }) = get("quiz") else {
            return Err(invalid());
        };
        let quiz = quizzes::find_quiz_by_id(env.pool, *id)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
        let version = match get("version_number") {
            Some(R::Int(v)) => *v,
            None | Some(R::Nil) => quizzes::version_number(env.pool, "Quizzes::Quiz", *id).await?,
            _ => return Err(invalid()),
        };
        let course = canvas_db::serializer_rows::courses(env.pool, &[quiz.context_id])
            .await?
            .pop()
            .ok_or_else(|| JobError::not_found("Course"))?;
        let root = canvas_db::accounts::find(env.pool, course.root_account_id)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let ctx = canvas_web_core::Ctx::for_service(
            super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        );
        return canvas_web_quizzes::routes::quizzes::regrade_quiz(&ctx, &course, &quiz, version)
            .await
            .map_err(|e| JobError::new(e.0));
    }
    if call.tag == "Quizzes::SubmissionGrader#update_outcomes" {
        use canvas_db::quizzes_store as quizzes;
        let [R::Array(questions), R::Int(id), R::Int(attempt)] = call.args.as_slice() else {
            return Err(invalid());
        };
        let ids = questions
            .iter()
            .map(|question| match question {
                R::ActiveRecord { class, id } if class == "AssessmentQuestion" => Ok(*id),
                R::Int(id) => Ok(*id),
                _ => Err(invalid()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let qs = quizzes::find_quiz_submission(env.pool, None, *id, false)
            .await?
            .ok_or_else(|| JobError::not_found("Quizzes::QuizSubmission"))?;
        let quiz = quizzes::find_quiz_by_id(env.pool, qs.quiz_id)
            .await?
            .ok_or_else(|| JobError::not_found("Quizzes::Quiz"))?;
        let course = canvas_db::serializer_rows::courses(env.pool, &[quiz.context_id])
            .await?
            .pop()
            .ok_or_else(|| JobError::not_found("Course"))?;
        let root = canvas_db::accounts::find(env.pool, course.root_account_id)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let ctx = canvas_web_core::Ctx::for_service(
            super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        );
        return canvas_web_quizzes::routes::quizzes::update_outcomes(
            &ctx,
            &course,
            &quiz,
            &qs,
            &ids,
            i32::try_from(*attempt).map_err(|_| invalid())?,
        )
        .await
        .map_err(|e| JobError::new(e.0));
    }
    if call.tag == "LiveAssessments::Assessment#generate_submissions_for" {
        let (R::ActiveRecord { id, class }, [R::Array(records)]) =
            (&call.receiver, call.args.as_slice())
        else {
            return Err(invalid());
        };
        let assessment =
            canvas_db::outcomes_rubrics_rows::live_assessments_by_ids(env.pool, &[*id])
                .await?
                .pop()
                .ok_or_else(|| JobError::not_found(class))?;
        let alignments =
            canvas_db::outcomes_rubrics_writes::live_assessment_alignments(env.pool, *id).await?;
        if alignments.is_empty() {
            return Ok(());
        }
        let users = records
            .iter()
            .map(|user| match user {
                R::ActiveRecord { class, id } if class == "User" => Ok(*id),
                _ => Err(invalid()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let root = sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id=$1")
            .bind(assessment.context_id)
            .fetch_one(env.pool)
            .await?;
        canvas_web_grading::routes::outcomes_rubrics::generate_submissions(
            env.pool,
            &assessment,
            root,
            &users,
            &alignments,
            env.now(),
        )
        .await?;
        return Ok(());
    }
    if call.tag == "Assignment.remove_user_as_final_grader_immediately" {
        let [R::Int(user), R::Int(course)] = call.args.as_slice() else {
            return Err(invalid());
        };
        let zone = canvas_web_core::routes::calendar::tz::CalTz::utc();
        for assignment in
            canvas_db::enrollments_store::final_grader_assignment_ids(env.pool, *course, *user)
                .await?
        {
            canvas_web_core::routes::enrollments::callbacks::clear_final_grader(
                env.pool,
                assignment,
                &zone,
                env.now(),
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
        }
        return Ok(());
    }
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(invalid());
    };
    if call.tag == "Course#generate_csv" {
        let [
            R::ActiveRecord {
                class: p,
                id: progress,
            },
            R::ActiveRecord { class: u, id: user },
            options,
            R::ActiveRecord {
                class: a,
                id: attachment,
            },
        ] = call.args.as_slice()
        else {
            return Err(invalid());
        };
        if p != "Progress" || u != "User" || a != "Attachment" {
            return Err(invalid());
        }
        return canvas_web_grading::routes::gradebook::generate_csv(
            super::app(),
            env,
            *id,
            *progress,
            *user,
            options,
            *attachment,
        )
        .await;
    }
    let pool = env.pool;
    let clock = Clock::Frozen(env.now().and_utc());
    let action_env = |root| ActionEnv {
        app: super::app(),
        clock: &clock,
        domain_root_account_id: root,
    };
    if matches!(
        call.method.as_str(),
        "hide_submissions" | "post_submissions"
    ) {
        return visibility(env, call, *id, &clock).await;
    }
    if call.method == "do_auto_peer_review" {
        let (course, root): (i64, i64) = sqlx::query_as(
            "SELECT context_id, root_account_id FROM assignments WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
        return canvas_web_assignments::routes::assignments::auto_assign(
            super::app(),
            course,
            root,
            *id,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0));
    }
    if matches!(
        call.method.as_str(),
        "destroy_related_submissions" | "update_existing_submissions"
    ) {
        let remove = call.method == "destroy_related_submissions";
        let (course, assignment): (i64,Option<i64>) = sqlx::query_as(
            "SELECT context_id, CASE WHEN $2 THEN COALESCE(last_assignment_id,assignment_id) ELSE assignment_id END
             FROM quizzes WHERE id = $1"
        ).bind(id).bind(remove).fetch_optional(pool).await?.ok_or_else(|| JobError::not_found(class))?;
        let Some(assignment) = assignment else {
            return Ok(());
        };
        let course = canvas_db::serializer_rows::courses(pool, &[course])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| JobError::not_found("Course"))?;
        return canvas_web_quizzes::routes::quizzes::common::apply_quiz_links(
            action_env(course.root_account_id),
            None,
            &call.job_id.to_string(),
            &course,
            *id,
            assignment,
            remove,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0));
    }
    if call.tag == "Assignment#run_if_overrides_changed!" {
        let students = match call.args.first() {
            None | Some(R::Nil) => None,
            Some(R::Array(ids)) => Some(
                ids.iter()
                    .map(|v| match v {
                        R::Int(id) => Ok(*id),
                        R::Str(s) => s.parse().map_err(|_| invalid()),
                        _ => Err(invalid()),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            _ => return Err(invalid()),
        };
        let actor = match call.args.get(1) {
            Some(R::ActiveRecord { id, .. }) | Some(R::Int(id)) => Some(*id),
            None | Some(R::Nil) => None,
            _ => return Err(invalid()),
        };
        let asg = events::action_assignment(pool, *id)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
        let course = modules::find_course(pool, asg.context_id)
            .await?
            .ok_or_else(|| JobError::not_found("Course"))?;
        let tags = events::all_context_module_tags(pool, &asg, true).await?;
        let ids = tags.into_iter().filter_map(|(_, id)| id).collect();
        relock(
            env,
            action_env(course.root_account_id),
            &course,
            ids,
            students.as_deref(),
        )
        .await?;
        return env.recompute_after_override(*id, actor).await;
    }
    let (assignment, users, action, score) = match (class.as_str(), call.args.as_slice()) {
        ("Quizzes::Quiz", []) => return relock_quiz(env, *id, &clock).await,
        ("Assignment", [R::Array(submissions)]) => {
            let ids = submissions
                .iter()
                .map(|v| match v {
                    R::Int(id) => Ok(*id),
                    _ => Err(invalid()),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let root: i64 =
                sqlx::query_scalar("SELECT root_account_id FROM assignments WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?
                    .ok_or_else(|| JobError::not_found(class))?;
            return module_action::recalculate_module_progressions(action_env(root), *id, &ids)
                .await
                .map_err(|err| JobError::new(err.0));
        }
        ("ContextModule", []) => {
            let module = modules::context_modules_by_ids(pool, &[*id])
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| JobError::not_found(class))?;
            let course = modules::find_course(pool, module.context_id)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?;
            return module_action::evaluate_all_progressions(
                action_env(course.root_account_id),
                &course,
                &module,
            )
            .await
            .map_err(|err| JobError::new(err.0));
        }
        ("Submission", []) => {
            // Submission#submitted_at uses updated_at when a submission type is set.
            let (assignment, user, score, submitted): (i64, i64, Option<f64>, bool) = sqlx::query_as(
                "SELECT assignment_id, user_id, score::float8,
                        submission_type IS NOT NULL AND COALESCE(submitted_at, updated_at) IS NOT NULL
                 FROM submissions WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
            let action = if score.is_some() {
                "scored"
            } else if submitted {
                "submitted"
            } else {
                return Ok(());
            };
            if !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT FROM users WHERE id = $1)",
            )
            .bind(user)
            .fetch_one(pool)
            .await?
            {
                return Ok(());
            }
            (assignment, vec![user], action, score)
        }
        ("Assignment", [R::Array(ids), R::Symbol(action), points @ ..]) => {
            let score = match points {
                [] | [R::Nil] => None,
                [R::Float(score)] => Some(*score),
                [R::Int(score)] => Some(*score as f64),
                [R::BigDecimal(score)] => {
                    Some(canvas_core::yaml::parse_bigdecimal(score).map_err(|_| invalid())?)
                }
                _ => return Err(invalid()),
            };
            let mut users = Vec::new();
            for value in ids {
                let R::Int(user) = value else {
                    return Err(invalid());
                };
                if !users.contains(user) {
                    users.push(*user);
                }
            }
            (*id, users, action.as_str(), score)
        }
        _ => return Err(invalid()),
    };
    let Some(asg) = events::action_assignment(pool, assignment).await? else {
        return if class == "Assignment" {
            Err(JobError::not_found(class))
        } else {
            Ok(())
        };
    };
    let Some(course) = modules::find_course(pool, asg.context_id).await? else {
        return Ok(());
    };
    for user in users {
        if class == "Assignment" && !events::is_current_student(pool, asg.context_id, user).await? {
            continue;
        }
        module_action::assignment_module_action(
            action_env(course.root_account_id),
            &asg,
            user,
            action,
            score,
        )
        .await
        .map_err(|err| JobError::new(err.0))?;
    }
    Ok(())
}

pub(super) async fn on_permanent_failure(
    env: &Env<'_>,
    call: &Call,
    error: &JobError,
) -> Result<(), sqlx::Error> {
    if matches!(
        call.tag.as_str(),
        submit_homework::COPY_WORKER_TAG | submit_homework::SUBMIT_WORKER_TAG
    ) {
        return submit_homework::on_permanent_failure(env, call, error).await;
    }
    Ok(())
}

// A quiz and its assignment may belong to different modules. Rails walks
// each set of prerequisites independently, guarding against cycles.
async fn relock_quiz(env: &Env<'_>, quiz_id: i64, clock: &Clock) -> Result<(), JobError> {
    let (course_id, assignment): (i64, Option<i64>) =
        sqlx::query_as("SELECT context_id, assignment_id FROM quizzes WHERE id = $1")
            .bind(quiz_id)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("Quizzes::Quiz"))?;
    let course = modules::find_course(env.pool, course_id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let ctx = ActionEnv {
        app: super::app(),
        clock,
        domain_root_account_id: course.root_account_id,
    };

    for (kind, id) in [("Quizzes::Quiz", Some(quiz_id)), ("Assignment", assignment)] {
        let Some(id) = id else { continue };
        let stack = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM context_modules WHERE id IN (
                 SELECT context_module_id FROM content_tags
                 WHERE content_type = $1 AND content_id = $2 AND workflow_state <> 'deleted'
             )",
        )
        .bind(kind)
        .bind(id)
        .fetch_all(env.pool)
        .await?;
        relock(env, ctx, &course, stack, None).await?;
    }
    Ok(())
}

async fn relock(
    env: &Env<'_>,
    ctx: ActionEnv<'_>,
    course: &modules::CourseRow,
    mut stack: Vec<i64>,
    students: Option<&[i64]>,
) -> Result<(), JobError> {
    let all = modules::course_modules(env.pool, course.id, true).await?;
    stack.reverse();
    let mut seen = std::collections::HashSet::new();
    while let Some(mid) = stack.pop() {
        if !seen.insert(mid) {
            continue;
        }
        if canvas_db::assignments_submittable::lock_module_progressions(env.pool, mid, students)
            .await?
            > 0
        {
            if let Some(cm) = modules::context_modules_by_ids(env.pool, &[mid])
                .await?
                .first()
            {
                module_action::evaluate_after_change(ctx, course, cm)
                    .await
                    .map_err(|e| JobError::new(e.0))?;
            }
        }
        for cm in all.iter().rev() {
            let prereqs = modules::parse_prerequisites(cm.prerequisites.as_deref())
                .map_err(|e| JobError::new(format!("{e:?}")))?;
            if prereqs
                .iter()
                .any(|p| p.kind == "context_module" && p.id == mid)
            {
                stack.push(cm.id);
            }
        }
    }
    Ok(())
}

async fn visibility(
    env: &Env<'_>,
    call: &Call,
    assignment: i64,
    clock: &Clock,
) -> Result<(), JobError> {
    use canvas_db::submissions_grading as grades;
    use canvas_jobs::{progress, ruby};
    let pool = env.pool;
    let now = env.now();
    let invalid = || JobError::new("Invalid submission IDs");
    let selected = match call.keyword("submission_ids") {
        None | Some(R::Nil) => None,
        Some(R::Array(values)) => Some(
            values
                .iter()
                .map(|v| match v {
                    R::Int(id) => Ok(*id),
                    R::Str(s) => s.parse().map_err(|_| invalid()),
                    _ => Err(invalid()),
                })
                .collect::<Result<Vec<i64>, _>>()?,
        ),
        _ => return Err(invalid()),
    };
    let (course, root): (i64, i64) =
        sqlx::query_as("SELECT context_id, root_account_id FROM assignments WHERE id = $1")
            .bind(assignment)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found("Assignment"))?;
    let rows: Vec<(i64,i64)> = sqlx::query_as(
        "SELECT id, user_id FROM submissions
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND ($2::bigint[] IS NULL OR id = ANY($2))"
    ).bind(assignment).bind(selected).fetch_all(pool).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let (ids, users): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let skip_time = matches!(call.keyword("skip_updating_timestamp"), Some(R::Bool(true)));
    let skip_refresh = !matches!(
        call.keyword("skip_content_participation_refresh"),
        Some(R::Bool(false))
    );
    let posting = matches!(
        call.method.as_str(),
        "post_submissions" | "post_scheduled_submissions"
    );
    if posting {
        let skip_muted = matches!(call.keyword("skip_muted_changed"), Some(R::Bool(true)));
        let notifications = grades::plan_posted_notifications(pool, assignment, course, now)
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        let ctx = ActionEnv {
            app: super::app(),
            clock,
            domain_root_account_id: root,
        };
        module_action::with_module_actions_env(
            ctx,
            grades::post_submissions(
                pool,
                assignment,
                course,
                Some(&ids),
                skip_time,
                skip_muted,
                skip_refresh,
                notifications,
                now,
            ),
        )
        .await
        .map_err(|e| JobError::new(e.0))?
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    } else {
        grades::hide_submissions(
            pool,
            assignment,
            course,
            &ids,
            &users,
            skip_time,
            skip_refresh,
            now,
        )
        .await?;
    }
    if let Some(R::ActiveRecord { id, .. }) = call.keyword("progress") {
        let posted = if posting && !skip_time {
            ruby::naive_utc_to_time_with_zone(now)
        } else {
            R::Nil
        };
        let results = R::Hash(vec![
            (R::Symbol("assignment_id".into()), R::Int(assignment)),
            (R::Symbol("posted_at".into()), posted),
            (
                R::Symbol("user_ids".into()),
                R::Array(users.into_iter().map(R::Int).collect()),
            ),
        ]);
        let mut conn = pool.acquire().await?;
        progress::set_results(
            &mut conn,
            *id,
            &canvas_core::yaml::encode_ruby(&results),
            now,
        )
        .await?;
    }
    Ok(())
}
async fn grade_outstanding(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    use canvas_db::{feature_flags::ContextRef, quizzes_store as quizzes};
    let invalid = || JobError::new("Invalid outstanding quiz submission job");
    let pool = env.pool;
    let batches = match (&call.receiver, call.args.as_slice()) {
        (R::Object { ivars, .. }, [R::Array(ids)]) => {
            let Some(R::ActiveRecord { class, id }) = ivars
                .iter()
                .find_map(|(k, v)| matches!(k,R::Str(s)|R::Symbol(s) if s=="quiz").then_some(v))
            else {
                return Err(invalid());
            };
            if class != "Quizzes::Quiz" {
                return Err(invalid());
            }
            let ids = ids
                .iter()
                .map(|value| match value {
                    R::Int(id) => Ok(*id),
                    R::Str(s) => s.parse().map_err(|_| invalid()),
                    _ => Err(invalid()),
                })
                .collect::<Result<Vec<_>, _>>()?;
            vec![(*id, ids)]
        }
        (R::Class(_), [R::ActiveRecord { class, id }]) if class == "Course" => {
            sqlx::query_as::<_, (i64, Vec<i64>)>(
                "SELECT q.id,array_agg(s.id ORDER BY s.id)
                 FROM quiz_submissions s JOIN quizzes q ON q.id=s.quiz_id
                 WHERE q.context_id=$1 AND s.user_id IN (
                   SELECT user_id FROM enrollments WHERE course_id=$1
                    AND workflow_state IN ('active','inactive')
                    AND type IN ('StudentEnrollment','StudentViewEnrollment'))
                   AND ((s.workflow_state='untaken' AND s.end_at<$2)
                     OR (s.workflow_state='completed' AND s.submission_data IS NOT NULL))
                 GROUP BY q.id ORDER BY min(s.id)",
            )
            .bind(id)
            .bind(env.now())
            .fetch_all(pool)
            .await?
        }
        _ => return Err(invalid()),
    };
    for (id, ids) in batches {
        let quiz = quizzes::find_quiz_by_id(pool, id)
            .await?
            .ok_or_else(|| JobError::not_found("Quizzes::Quiz"))?;
        let course = canvas_db::serializer_rows::courses(pool, &[quiz.context_id])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| JobError::not_found("Course"))?;
        let root = canvas_db::accounts::find(pool, course.root_account_id)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let disabled = if quiz.disable_timer_autosubmission {
            let flags = canvas_flags::Env {
                pool,
                registry: env.flags,
                site_admin_id: canvas_db::accounts::special(pool, "site_admin")
                    .await?
                    .map(|a| a.id),
                domain_root_account_id: Some(root.id),
                local: env.local,
            };
            let target =
                canvas_flags::Target::existing(&flags, ContextRef::Account(root.id)).await?;
            flags
                .feature_enabled(&target, "timer_without_autosubmission")
                .await?
        } else {
            false
        };
        let ctx = canvas_web_core::Ctx::for_service(
            super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        );
        let submissions = quizzes::quiz_submissions_by_ids(pool, id, &ids).await?;
        canvas_web_quizzes::routes::quizzes::common::grade_pending(
            &ctx,
            &course,
            &quiz,
            submissions,
            disabled,
            call.method == "grade_by_course",
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}

async fn update_associated_rubrics(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    use canvas_db::{accounts, outcomes_rubrics_rows as outcomes};
    use canvas_web_core::routes::outcomes_rubrics::{callbacks, common::Perm};
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Missing rubric update source"));
    };
    let mut outcome = None;
    let mut scope = None;
    let root_id = if class == "LearningOutcome" {
        let row = outcomes::find_active_outcome(env.pool, *id)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
        let root = row
            .root_account_ids
            .as_deref()
            .and_then(|ids| ids.first().copied());
        outcome = Some(row);
        root
    } else {
        let (kind,context,root):(String,i64,i64) = sqlx::query_as(
            "SELECT context_type, context_id, root_account_id FROM outcome_proficiencies WHERE id=$1",
        ).bind(id).fetch_optional(env.pool).await?.ok_or_else(||JobError::not_found(class))?;
        scope = Some((kind, context));
        Some(root)
    };
    let root = match root_id {
        Some(id) => accounts::find(env.pool, id).await?,
        None => accounts::special(env.pool, "default").await?,
    }
    .ok_or_else(|| JobError::not_found("Account"))?;
    let service = canvas_web_core::api::Call {
        ctx: canvas_web_core::Ctx::for_service(
            super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        ),
        params: Default::default(),
        enc: Default::default(),
        origin: "http://localhost".into(),
    };
    let perm = Perm::load(&service, Default::default(), &Default::default())
        .await
        .map_err(|e| JobError::new(e.0))?;
    if let Some(row) = outcome {
        callbacks::update_outcome_rubrics(&service, &perm, &row, env.now())
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    if let Some((kind, id)) = scope {
        callbacks::update_mastery_scales(&service, &perm, (&kind, id), env.now())
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}
