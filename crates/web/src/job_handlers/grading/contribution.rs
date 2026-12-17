//! Deferred LTI contribution notices retain the versions captured by the
//! publisher. Reading the latest version instead can leak a subsequent edit.
use super::{Call, Env, JobError, R};
use canvas_db::lti_ags;
use canvas_web_core::routes::lti::{
    asset_processor::resubmit::{self, Notifier, Only},
    notice_handlers::delivery::Contribution,
};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid discussion contribution");
    let Some(R::Array(versions)) = call.keyword("discussion_entry_versions") else {
        return Err(invalid());
    };
    if versions.is_empty() {
        return Ok(());
    }
    let record = |key: &str, kind: &str| match call.keyword(key) {
        None | Some(R::Nil) => Ok(None),
        Some(R::ActiveRecord { class, id }) if class == kind => Ok(Some(*id)),
        _ => Err(invalid()),
    };
    let aid = record("assignment", "Assignment")?.ok_or_else(invalid)?;
    let asg = lti_ags::find_ap_assignment(env.pool, aid)
        .await?
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let actor = record("current_user", "User")?;
    let processor = record("asset_processor", "Lti::AssetProcessor")?;
    let tool = match call.keyword("tool_id") {
        None | Some(R::Nil) => None,
        Some(R::Int(id)) => Some(*id),
        _ => return Err(invalid()),
    };
    let sub = match record("submission", "Submission")? {
        Some(id) => Some(
            lti_ags::find_ap_submission(env.pool, id)
                .await?
                .ok_or_else(|| JobError::not_found("Submission"))?,
        ),
        None => None,
    };
    let status = match call.keyword("contribution_status") {
        Some(R::Str(s)) if s == "Submitted" => "Submitted",
        Some(R::Str(s)) if s == "Deleted" => "Deleted",
        _ => return Err(invalid()),
    };
    let error = |e: canvas_web_core::api::Fallback| JobError::new(e.0);
    let n = Notifier::new(super::super::app(), Some(asg.root_account_id), env.now())
        .await
        .map_err(error)?;
    if !resubmit::is_discussion(&n, &asg).await.map_err(error)?
        || !n
            .flag(asg.root_account_id, "lti_asset_processor_discussions")
            .await
            .map_err(error)?
        || (sub.is_some()
            && !n
                .flag(asg.root_account_id, "lti_asset_processor")
                .await
                .map_err(error)?)
    {
        return Ok(());
    }
    let Some(handlers) = resubmit::active_processors(
        &n,
        aid,
        Only { processor, tool },
        "LtiAssetProcessorContributionNotice",
    )
    .await
    .map_err(error)?
    else {
        return Ok(());
    };
    let mut entries = Vec::new();
    for v in versions {
        let R::ActiveRecord { id, class } = v else {
            return Err(invalid());
        };
        if class != "DiscussionEntryVersion" {
            return Err(invalid());
        }
        if let Some(sub) = &sub {
            let version:(i64,String,Option<i64>)=sqlx::query_as("SELECT v.id,COALESCE(v.message,''),e.attachment_id FROM public.discussion_entry_versions v JOIN public.discussion_entries e ON e.id=v.discussion_entry_id WHERE v.id=$1")
 .bind(id).fetch_optional(env.pool).await?.ok_or_else(||JobError::not_found(class))?;
            let assets = resubmit::entry_assets(&n, sub.id, [version])
                .await
                .map_err(error)?;
            resubmit::save(&n, &asg, sub.id, assets)
                .await
                .map_err(error)?;
        }
        entries.push(Contribution {
            version: *id,
            status,
            actor,
        });
    }
    resubmit::deliver(&n, &asg, handlers, sub.as_ref(), &entries, &[])
        .await
        .map_err(error)
}
