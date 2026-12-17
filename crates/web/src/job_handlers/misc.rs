//! Unowned miscellaneous background job handlers.
mod brand;
mod data_fixup;
mod files;
mod fixup_iframes;
mod fixup_media;
mod http;
mod kaltura;
mod links;
mod pine_and_hooks;
mod populate_root_account;
mod populate_root_account_meta;
mod smart_search;
mod support_fixers;
mod tags;
mod tii_migration;
mod youtube;

use super::Call;
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::{Clock, Ctx, api};

pub(super) const TAGS: &[&str] = &[
    // Batch 1: HTTP, AI, LiveEvents, LTI logout, files, differentiation tags, core data fixups
    "CanvasHttp.post",
    "CanvasHttp.delete",
    "AiExperiences::Jobs::AiExperienceProvisionJob.provision_account_for_ai_experiences",
    "CourseProgress.dispatch_live_event",
    "Lti::LogoutService::Runner#perform",
    "Attachment.destroy_files",
    "Attachment#create_thumbnail_size",
    "DifferentiationTag::Jobs::Workers::TagOverrideConverterWorker.perform",
    "DataFixup::ClearFeatureFlags.run",
    "DataFixup::UpdateDeveloperKeyScopes.run_on_range",
    "DataFixup::RecalculateSectionOverrideDates.run_for_shard",
    // Batch 2: Brand regen, link validator, YouTube migration, Smart Search, Kaltura
    "BrandConfigRegenerator.process_sync",
    "CourseLinkValidator.process",
    "YoutubeMigrationService.scan",
    "YoutubeMigrationService.perform_conversion",
    "YoutubeMigrationService.perform_selected_conversions",
    "YoutubeMigrationService.perform_all_conversions",
    "SmartSearch.index_course",
    "SmartSearch.delete_old_embeddings",
    "Assignment#generate_embeddings",
    "DiscussionTopic#generate_embeddings",
    "Announcement#generate_embeddings",
    "WikiPage#generate_embeddings",
    "MediaObject.add_media_files",
    // Batch 3: Iframe/media data fixups and support helper fixers
    "DataFixup::AddMediaDataAttributeToIframes.update_active_records",
    "DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes.update_active_records",
    "DataFixup::SetSizingForMediaAttachmentIframes.update_active_records",
    "DataFixup::SetSizingForMediaAttachmentIframes.update_dataset",
    "DataFixup::AddAttachmentAssociationsToAllAssets.process_calendar_event_children_batch",
    "DataFixup::AddAttachmentAssociationsToAllAssets.process_discussion_topic_children_batch",
    "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.main_fix_method",
    "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.extract_attachment_ids_and_fix",
    "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_active_records",
    "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_dataset",
    "DataFixup::GetMediaFromNotoriousIntoInstfs.fix_these",
    "DataFixup::ImportInstfsAttachments.run",
    "SupportHelpers::AssetProcessorNoticeResubmission#monitor_and_fix",
    "SupportHelpers::AssetProcessorDiscussionNoticeResubmission#monitor_and_fix",
    "SupportHelpers::PlagiarismPlatform::ServiceAppender#monitor_and_fix",
    "SupportHelpers::AssignmentResubmission#monitor_and_fix",
    "SupportHelpers::SubmissionLifecycleManage::CourseFixer#monitor_and_fix",
    "SupportHelpers::Tii::MD5Fixer#monitor_and_fix",
    "SupportHelpers::Tii::Error2305Fixer#monitor_and_fix",
    "SupportHelpers::Tii::ShardFixer#monitor_and_fix",
    "SupportHelpers::Tii::AssignmentFixer#monitor_and_fix",
    "SupportHelpers::Tii::StuckInPendingFixer#monitor_and_fix",
    "SupportHelpers::Tii::ExpiredAccountFixer#monitor_and_fix",
    "SupportHelpers::Tii::LtiAttachmentFixer#monitor_and_fix",
    // Batch 4: Pine (OSS disabled), Account#all_courses, PopulateRootAccountIdOnModels,
    // Lti::AssetProcessorTiiMigrationWorker, Turnitin::OutcomeResponseProcessor#process
    "Attachment#ingest_to_pine",
    "Attachment#delete_from_pine_job",
    "WikiPage#ingest_to_pine",
    "WikiPage#delete_from_pine_job",
    "Account#all_courses",
    "DataFixup::PopulateRootAccountIdOnModels.run",
    "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids",
    "DataFixup::PopulateRootAccountIdOnModels.fill_with_zeros",
    "DataFixup::PopulateRootAccountIdOnModels.fill_nonexistent_associations_with_zeros",
    "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override",
    "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override_table",
    "Lti::AssetProcessorTiiMigrationWorker#perform",
    "Turnitin::OutcomeResponseProcessor#process",
];

pub(super) async fn on_permanent_failure(
    _env: &Env<'_>,
    _call: &Call,
    _error: &JobError,
) -> Result<(), sqlx::Error> {
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "CanvasHttp.post"
        | "CanvasHttp.delete"
        | "AiExperiences::Jobs::AiExperienceProvisionJob.provision_account_for_ai_experiences"
        | "CourseProgress.dispatch_live_event"
        | "Lti::LogoutService::Runner#perform" => http::perform(env, call).await,
        "Attachment.destroy_files" | "Attachment#create_thumbnail_size" => {
            files::perform(env, call).await
        }
        "DifferentiationTag::Jobs::Workers::TagOverrideConverterWorker.perform" => {
            tags::perform(env, call).await
        }
        "DataFixup::ClearFeatureFlags.run"
        | "DataFixup::UpdateDeveloperKeyScopes.run_on_range"
        | "DataFixup::RecalculateSectionOverrideDates.run_for_shard" => {
            data_fixup::perform(env, call).await
        }
        "BrandConfigRegenerator.process_sync" => brand::process_sync(env, call).await,
        "CourseLinkValidator.process" => links::process(env, call).await,
        "YoutubeMigrationService.scan"
        | "YoutubeMigrationService.perform_conversion"
        | "YoutubeMigrationService.perform_selected_conversions"
        | "YoutubeMigrationService.perform_all_conversions" => youtube::perform(env, call).await,
        "SmartSearch.index_course"
        | "SmartSearch.delete_old_embeddings"
        | "Assignment#generate_embeddings"
        | "DiscussionTopic#generate_embeddings"
        | "Announcement#generate_embeddings"
        | "WikiPage#generate_embeddings" => smart_search::perform(env, call).await,
        "MediaObject.add_media_files" => kaltura::add_media_files(env, call).await,
        "DataFixup::AddMediaDataAttributeToIframes.update_active_records"
        | "DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes.update_active_records"
        | "DataFixup::SetSizingForMediaAttachmentIframes.update_active_records"
        | "DataFixup::SetSizingForMediaAttachmentIframes.update_dataset" => {
            fixup_iframes::perform(env, call).await
        }
        "DataFixup::AddAttachmentAssociationsToAllAssets.process_calendar_event_children_batch"
        | "DataFixup::AddAttachmentAssociationsToAllAssets.process_discussion_topic_children_batch"
        | "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.main_fix_method"
        | "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.extract_attachment_ids_and_fix"
        | "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_active_records"
        | "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_dataset"
        | "DataFixup::GetMediaFromNotoriousIntoInstfs.fix_these"
        | "DataFixup::ImportInstfsAttachments.run" => fixup_media::perform(env, call).await,
        "SupportHelpers::AssetProcessorNoticeResubmission#monitor_and_fix"
        | "SupportHelpers::AssetProcessorDiscussionNoticeResubmission#monitor_and_fix"
        | "SupportHelpers::PlagiarismPlatform::ServiceAppender#monitor_and_fix"
        | "SupportHelpers::AssignmentResubmission#monitor_and_fix"
        | "SupportHelpers::SubmissionLifecycleManage::CourseFixer#monitor_and_fix"
        | "SupportHelpers::Tii::MD5Fixer#monitor_and_fix"
        | "SupportHelpers::Tii::Error2305Fixer#monitor_and_fix"
        | "SupportHelpers::Tii::ShardFixer#monitor_and_fix"
        | "SupportHelpers::Tii::AssignmentFixer#monitor_and_fix"
        | "SupportHelpers::Tii::StuckInPendingFixer#monitor_and_fix"
        | "SupportHelpers::Tii::ExpiredAccountFixer#monitor_and_fix"
        | "SupportHelpers::Tii::LtiAttachmentFixer#monitor_and_fix" => {
            support_fixers::perform(env, call).await
        }
        "Attachment#ingest_to_pine"
        | "Attachment#delete_from_pine_job"
        | "WikiPage#ingest_to_pine"
        | "WikiPage#delete_from_pine_job"
        | "Account#all_courses" => pine_and_hooks::perform(env, call).await,
        "DataFixup::PopulateRootAccountIdOnModels.run"
        | "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids"
        | "DataFixup::PopulateRootAccountIdOnModels.fill_with_zeros"
        | "DataFixup::PopulateRootAccountIdOnModels.fill_nonexistent_associations_with_zeros"
        | "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override"
        | "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override_table" => {
            populate_root_account::perform(env, call).await
        }
        "Lti::AssetProcessorTiiMigrationWorker#perform" => {
            tii_migration::perform(env, call).await
        }
        "Turnitin::OutcomeResponseProcessor#process" => {
            super::grading::tii_outcome::perform(env, call).await
        }
        _ => Err(JobError::new(format!("Unhandled misc job: {}", call.tag))),
    }
}

pub(super) async fn service(env: &Env<'_>, root_id: i64) -> Result<api::Call, JobError> {
    let root = canvas_db::accounts::find(env.pool, root_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    Ok(api::Call {
        ctx: Ctx::for_service(
            super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        ),
        params: Default::default(),
        enc: Default::default(),
        origin: "http://localhost".into(),
    })
}
