//! A moderator can select a grade before the student is in the moderation set.
use super::*;
use crate::routes::speedgrader::common::{SgPerm, permits_moderation};
use canvas_db::speedgrader_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};

pub(super) async fn select(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let aid = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["assignmentId"]),
        "Assignment",
        &field.key,
    )?;
    let gid = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["provisionalGradeId"]),
        "ModeratedGrading::ProvisionalGrade",
        &field.key,
    )?;
    let pool = req.call.ctx.app.db.default_pool();
    let missing = || settings::failure(req, field, "not found");
    let query_error = |e| Err(db_err(e));
    let brief = canvas_db::graphql_w12_writes::assignment_brief(pool, aid)
        .await
        .map_err(query_error)?
        .filter(|a| {
            a.workflow_state != "deleted"
                && a.context_type == "Course"
                && matches!(
                    a.assignment_type.as_str(),
                    "Assignment" | "PeerReviewSubAssignment"
                )
        })
        .ok_or_else(missing)?;
    let assignment = db::assignment_by_id(pool, aid)
        .await
        .map_err(query_error)?
        .ok_or_else(missing)?;
    let course = db::course_by_id(pool, brief.context_id)
        .await
        .map_err(query_error)?
        .ok_or_else(missing)?;
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&req.call, &scope).await.map_err(Err)?;
    if !perm
        .ask(|p| permits_moderation(p, &assignment, req.user_id))
        .await
        .map_err(Err)?
    {
        return Err(missing());
    }
    let pg = db::find_provisional_grade_in_assignment(pool, aid, gid)
        .await
        .map_err(query_error)?
        .ok_or_else(missing)?;
    let submission = db::find_submission_by_id(pool, pg.submission_id)
        .await
        .map_err(query_error)?
        .ok_or_else(missing)?;
    let scorer = db::find_moderation_grader(pool, aid, pg.scorer_id)
        .await
        .map_err(query_error)?;
    let now = req.call.ctx.clock.now_naive();
    db::select_provisional_grade(
        pool,
        aid,
        submission.user_id,
        submission.id,
        gid,
        req.user_id,
        now,
    )
    .await
    .map_err(|e| Err(Fallback::after_write(e)))?;
    if let Some(root) = submission.root_account_id {
        super::super::audit::log(
            req,
            "SelectProvisionalGrade",
            &json!({"assignmentId":aid.to_string(),"provisionalGradeId":gid.to_string()}),
            &[(root, format!("moderated_grading/provisional_grade_{gid}"))],
        )
        .await
        .map_err(Err)?;
    }
    payload["provisionalGrade"] = json!({"__typename":"ProvisionalGrade","_id":gid.to_string(),
        "score":pg.score,"grade":pg.grade,"selected":true,"final":pg.r#final,
        "scorerAnonymousId":scorer.map(|g|g.anonymous_id)});
    Ok(())
}
