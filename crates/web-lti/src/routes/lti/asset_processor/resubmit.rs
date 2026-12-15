//! Lti::AssetProcessorNotifier and the discussion contribution notifier.
pub use canvas_web_core::routes::lti::asset_processor::resubmit::*;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::lti_ags as rows;
use canvas_db::lti_ags::{ApAssignmentCtx, ApSubmissionRow};

use super::super::{Env, notice_handlers};
use notice_handlers::delivery::Contribution;
use crate::api::Fallback;

pub(super) async fn discussion(
    env: &Env<'_>, asg: &ApAssignmentCtx, topic: i64, sub: &ApSubmissionRow,
) -> Result<Response, Fallback> {
    let n = Notifier::for_ctx(&env.call.ctx).await?;
    let entries = rows::discussion_notice_versions(n.pool, topic, sub.user_id).await?;
    if entries.is_empty() { return Ok(StatusCode::NO_CONTENT.into_response()); }
    if n.production() {
        use canvas_jobs::ruby::{PerformableMethod, RubyValue as R};
        for batch in entries.chunks(100) {
            let versions = batch.iter().map(|(id, _, _)| record("DiscussionEntryVersion", *id)).collect();
            n.enqueue(PerformableMethod::on_class("Lti::AssetProcessorDiscussionNotifier", "notify_asset_processors_of_discussion")
                .kwarg("assignment", record("Assignment", asg.id))
                .kwarg("submission", record("Submission", sub.id))
                .kwarg("discussion_entry_versions", R::Array(versions))
                .kwarg("contribution_status", R::Str("Submitted".into()))
                .kwarg("current_user", record("User", sub.user_id))
                .kwarg("asset_processor", R::Nil)
                .kwarg("tool_id", R::Nil)).await?;
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if !n.flag(asg.root_account_id, "lti_asset_processor_discussions").await? {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let Some(handled) = active_processors(&n, asg.id, Only::default(), "LtiAssetProcessorContributionNotice").await? else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let notices: Vec<_> = entries.iter().map(|v| Contribution { version: v.0, status: "Submitted", actor: Some(sub.user_id) }).collect();
    let assets = entry_assets(&n, sub.id, entries).await?;
    save(&n, asg, sub.id, assets).await?;
    deliver(&n, asg, handled, Some(sub), &notices, &[]).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
