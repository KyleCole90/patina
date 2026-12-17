//! SubmitAutoGradeFeedback checks course permissions before the feature flag.
use super::*;
use crate::routes::speedgrader::common::{SgPerm, course_grants};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};

const FAILED: &str = "An unexpected error occurred while submitting feedback.";

pub(super) async fn submit(req: &GqlRequest, field: &Sel, input: &Value) -> Outcome {
    let raw = helpers::id_text(&input["courseId"]);
    let id = match helpers::prepare_relay_or_legacy_id(&raw, "Course") {
        helpers::Prepared::Id(id) => {
            crate::api::find::find_id(&id)?.unwrap_or(crate::api::find::NO_ROW)
        }
        helpers::Prepared::WrongType => return localized(req, field, FAILED).await,
        helpers::Prepared::InvalidInput => {
            let msg = format!(
                "Invalid input: {}",
                crate::api::raised::ruby_inspect_str(&raw)
            );
            return settings::failure(req, field, &msg);
        }
    };
    let Some(course) = rows::find_course(req.call.ctx.app.db.default_pool(), id)
        .await
        .map_err(db_err)?
    else {
        return localized(req, field, FAILED).await;
    };
    let scope = GroupScope {
        courses: vec![CourseId(id)],
        users: vec![UserId(req.user_id)],
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&req.call, &scope).await?;
    if !perm
        .ask(|p| course_grants(p, id, req.user_id, "manage_grades"))
        .await?
    {
        return settings::failure(req, field, "not found");
    }
    if !perm.course_flag(id, "project_lhotse").await? {
        return localized(
            req,
            field,
            "Grading Assistance is not enabled for this course.",
        )
        .await;
    }
    // lib/cedar_client.rb exposes only enabled? (false). The base mutation
    // rescues the missing submit_feedback method as a GraphQL execution error.
    localized(req, field, FAILED).await
}
