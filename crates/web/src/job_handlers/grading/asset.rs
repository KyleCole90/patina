//! Enter the asset processor after its delay_if_production boundary. Calling
//! notify_submission here would enqueue the very same job in production.
use super::{Call, Env, JobError, R};
use canvas_db::lti_ags;
use canvas_web_core::routes::lti::asset_processor::resubmit::{self, Notifier, Only};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [R::ActiveRecord { class, id }, rest @ ..] = call.args.as_slice() else {
        return Err(JobError::new("Expected submission"));
    };
    if class != "Submission" || rest.len() > 2 {
        return Err(JobError::new("Invalid submission notice"));
    }
    let processor = match rest.first() {
        Some(R::ActiveRecord { class, id }) if class == "Lti::AssetProcessor" => Some(*id),
        Some(R::Nil) | None => None,
        _ => return Err(JobError::new("Invalid processor")),
    };
    let tool = match rest.get(1) {
        Some(R::Int(id)) => Some(*id),
        Some(R::Nil) | None => None,
        _ => return Err(JobError::new("Invalid tool")),
    };
    let assignment: i64 = sqlx::query_scalar("SELECT assignment_id FROM submissions WHERE id=$1")
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("Submission"))?;
    let Some(asg) = lti_ags::find_ap_assignment(env.pool, assignment).await? else {
        return Ok(());
    };
    let sub = lti_ags::find_ap_submission(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("Submission"))?;
    let n = Notifier::new(super::super::app(), Some(asg.root_account_id), env.now())
        .await
        .map_err(|e| JobError::new(e.0))?;
    if !n
        .flag(asg.root_account_id, "lti_asset_processor")
        .await
        .map_err(|e| JobError::new(e.0))?
    {
        return Ok(());
    }
    resubmit::notify(&n, &asg, Only { processor, tool }, sub)
        .await
        .map_err(|e| JobError::new(e.0))
}
