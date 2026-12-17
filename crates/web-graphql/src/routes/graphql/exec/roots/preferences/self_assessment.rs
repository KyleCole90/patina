//! RubricAssignment's self-assessment setting updates the assignment, with
//! the grading rubric association's policy controlling the edit.
use super::*;
use crate::routes::outcomes_rubrics::common::{ContextObj, Perm, scope_for_context};
use canvas_db::{
    assignments_store as store, assignments_submittable, outcomes_rubrics_rows as ordb,
    speedgrader_rows as sg,
};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;

pub(super) async fn apply(req: &GqlRequest, field: &Sel, input: &Value) -> Result<(), Outcome> {
    let fail = |msg: &str| settings::failure(req, field, msg);
    let missing = || fail("Assignment not found");
    let id = crate::api::find::find_id(&helpers::id_text(&input["assignmentId"]))
        .map_err(Err)?
        .ok_or_else(missing)?;
    let pool = req.call.ctx.app.db.default_pool();
    let error = |e| Err(db_err(e));
    let brief = canvas_db::graphql_w12_writes::assignment_brief(pool, id)
        .await
        .map_err(error)?
        .filter(|row| {
            row.context_type == "Course"
                && matches!(
                    row.assignment_type.as_str(),
                    "Assignment" | "PeerReviewSubAssignment"
                )
        })
        .ok_or_else(missing)?;
    let course = ordb::find_course(pool, brief.context_id)
        .await
        .map_err(error)?
        .ok_or_else(missing)?;
    let root = course.root_account_id;
    let assoc = sg::active_rubric_association_for_assignment(pool, id)
        .await
        .map_err(error)?;
    let me = Some(UserId(req.user_id));
    let mut perm = Perm::load(
        &req.call,
        scope_for_context(&ContextObj::Course(course), me),
        &OutcomesRubricsScope {
            rubric_associations: assoc.iter().map(|a| a.id).collect(),
            ..Default::default()
        },
    )
    .await
    .map_err(Err)?;
    if brief.assignment_type == "PeerReviewSubAssignment"
        && !perm
            .course_feature_enabled(brief.context_id, "peer_review_allocation_and_grading")
            .await
            .map_err(Err)?
    {
        return Err(missing());
    }
    if !perm
        .course_feature_enabled(brief.context_id, "assignments_2_student")
        .await
        .map_err(Err)?
        || !perm
            .course_feature_enabled(brief.context_id, "enhanced_rubrics")
            .await
            .map_err(Err)?
        || !perm
            .account_feature_enabled(root, "rubric_self_assessment")
            .await
            .map_err(Err)?
    {
        return Err(fail(
            "enhanced_rubrics, rubric_self_assesment and assignments_2_student must be enabled",
        ));
    }
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None)
        .await
        .map_err(Err)?;
    let localized = |msg| fail(&crate::i18n::t_inferred(&locale, msg, &[]));
    let Some(assoc) = assoc.filter(|ra| ra.workflow_state == "active") else {
        return Err(localized("Rubric Association not found"));
    };
    if !perm
        .ask(|p| {
            p.facts
                .outcomes_rubrics
                .rubric_associations
                .get(&assoc.id)
                .is_some_and(|a| p.grants(a, me, "update"))
        })
        .await
        .map_err(Err)?
    {
        return Err(localized("Insufficient permissions"));
    }
    let assignment = sg::assignment_by_id(pool, id)
        .await
        .map_err(error)?
        .ok_or_else(missing)?;
    if assignment.group_category_id.is_some() {
        return Err(localized(
            "Cannot set rubric self assessment for group assignments",
        ));
    }
    let types = assignment.submission_types.as_deref();
    if (types == Some("online_quiz")
        && assignments_submittable::quiz_for_assignment(pool, id)
            .await
            .map_err(error)?
            .is_some())
        || (types == Some("external_tool")
            && !ordb::quiz_lti_assignments(pool, brief.context_id, Some(id))
                .await
                .map_err(error)?
                .is_empty())
    {
        return Err(localized(
            "Cannot set rubric self assessment for quiz assignments",
        ));
    }
    if types == Some("discussion_topic")
        && assignments_submittable::topic_for_assignment(pool, id)
            .await
            .map_err(error)?
            .is_some()
    {
        return Err(localized(
            "Cannot set rubric self assessment for discussion assignments",
        ));
    }
    let now = req.call.ctx.clock.now_naive();
    if store::rubric_association_has_self_assessment(pool, assoc.id)
        .await
        .map_err(error)?
        || store::assignment_earliest_submission_due_date(pool, id)
            .await
            .map_err(error)?
            .is_some_and(|d| d <= now)
    {
        return Err(localized(
            "Assignment has self assessments or due date has passed",
        ));
    }
    let enabled = input["rubricSelfAssessmentEnabled"]
        .as_bool()
        .unwrap_or_default();
    canvas_db::assignment_versions::save_rubric_self_assessment(
        pool,
        id,
        brief.context_id,
        enabled,
        now,
    )
    .await
    .map_err(|e| Err(Fallback::after_write(e)))?;
    Ok(())
}
