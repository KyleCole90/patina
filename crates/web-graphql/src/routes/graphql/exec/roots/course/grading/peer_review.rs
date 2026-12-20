//! AssignmentType::PeerReviews and AssignmentAllocationRules.
use super::*;

pub(super) async fn settings(req: &GqlRequest, a: &assignments::Assignment, field: &Sel) -> Result<Value, Fallback> {
    let enabled = ops_reads::flag_on_course(req, a.context_id, "peer_review_allocation_and_grading").await?;
    let points = if enabled && a.peer_reviews && field.children.iter().any(|c| c.name == "pointsPossible") {
        rows::find_peer_review_sub_assignment_dates(req.call.ctx.app.db.default_pool(), a.id)
            .await
            .map_err(db_err)?
            .and_then(|r| r.points_possible)
    } else {
        None
    };
    Ok(json!({
        "__typename":"PeerReviews", "enabled":a.peer_reviews, "anonymousReviews":a.anonymous_peer_reviews,
        "automaticReviews":a.automatic_peer_reviews, "count":a.peer_review_count, "dueAt":opt_iso8601(a.peer_reviews_due_at),
        "intraReviews":a.intra_group_peer_reviews, "pointsPossible":points,
        "submissionRequired":enabled.then_some(a.peer_review_submission_required),
        "acrossSections":enabled.then_some(a.peer_review_across_sections)
    }))
}

pub(super) fn rule_supported(f: &Sel) -> bool {
    match f.name.as_str() {
        "assessor" | "assessee" => reference(f),
        "mustReview" | "reviewPermitted" | "appliesToAssessor" | "workflowState" | "assignmentId" | "courseId"
        | "createdAt" | "updatedAt" => plain(f),
        _ => false,
    }
}

pub(super) fn allocation_supported(f: &Sel) -> bool {
    match f.name.as_str() {
        "__typename" => plain(f),
        "count" => !f.sub && f.args.iter().all(|(k, _)| k == "filter"),
        "rulesConnection" => connection_supported("AllocationRule", f),
        _ => false,
    }
}

fn attributes(r: rows::AllocationRuleRow, grade: bool) -> Value {
    let user = |id: Option<i64>, name| id.filter(|_| grade).map(|id| named("User", id, name));
    json!({
        "assignmentId":r.assignment_id.to_string(), "courseId":r.course_id.to_string(),
        "createdAt":iso8601(r.created_at), "updatedAt":iso8601(r.updated_at),
        "mustReview":r.must_review, "reviewPermitted":r.review_permitted,
        "appliesToAssessor":r.applies_to_assessor, "workflowState":r.workflow_state,
        "assessor":user(r.assessor_id, r.assessor_name), "assessee":user(r.assessee_id, r.assessee_name)
    })
}

/// A Relay lookup checks course read access. Only graders see the users.
pub(super) async fn rule(req: &GqlRequest, id: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(r) = rows::allocation_rule(pool, id).await.map_err(db_err)? else {
        return Ok(Value::Null);
    };
    let grade = match reads::student_assignment(pool, r.assignment_id).await.map_err(db_err)? {
        Some(a) => ops_reads::assignment_permission(req, &a, "grade").await?.0,
        None => false,
    };
    Ok(attributes(r, grade))
}

/// The parent assignment has checked the feature, peer reviews and grade permission.
pub(super) async fn allocation(req: &GqlRequest, op: &Op, id: i64, field: &Sel) -> Result<Value, Fallback> {
    let mut out = Map::new();
    for f in &field.children {
        if f.name == "__typename" {
            out.insert(f.key.clone(), json!("AssignmentAllocationRules"));
            continue;
        }
        let args = filter(req, op, f, &["searchTerm"])?;
        let term = args
            .as_ref()
            .and_then(|m| m.get("searchTerm"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        let rules = rows::active_allocation_rules(req.call.ctx.app.db.default_pool(), id, term)
            .await
            .map_err(db_err)?;
        let value = if f.name == "count" {
            json!(rules.len())
        } else {
            let items = rules.into_iter().map(|r| (r.id, attributes(r, true))).collect();
            connection(req, op, "AllocationRule", items, f).await?
        };
        out.insert(f.key.clone(), value);
    }
    Ok(Value::Object(out))
}
