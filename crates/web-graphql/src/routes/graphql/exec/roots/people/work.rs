//! Private connections on the current user's dashboard.
use super::*;
use crate::routes::graphql::ops_wave6::current_course_ids_for_dashboard;

pub(super) async fn comments(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    f: &Sel,
) -> Result<Value, Fallback> {
    let rows = db::bank_comments(req.call.ctx.app.db.default_pool(), id).await?;
    let items=rows.into_iter().map(|r|json!({"__typename":"CommentBankItem","id":helpers::encode_relay_id("CommentBankItem",r.id),
        "_id":r.id.to_string(),"comment":r.comment,"courseId":r.course_id.to_string(),"userId":id.to_string(),
        "assignmentId":r.assignment_id.map(|i|i.to_string()),"createdAt":iso8601(r.created_at),"updatedAt":iso8601(r.updated_at)})).collect::<Vec<_>>();
    Ok(page(req, op, "CommentBankItem", &items, f))
}

pub(super) async fn discussions(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    f: &Sel,
) -> Result<Value, Fallback> {
    let courses = current_course_ids_for_dashboard(req, id, req.call.ctx.clock.now_naive()).await?;
    let rows = db::participant_statuses(req.call.ctx.app.db.default_pool(), id, &courses).await?;
    let items=rows.into_iter().map(|r|json!({"__typename":"DiscussionParticipant","id":helpers::encode_relay_id("DiscussionParticipant",r.id),
        "workflowState":r.workflow_state,"read":r.workflow_state=="read","posted":r.posted,
        "summaryEnabled":r.summary_enabled,"hasUnreadPinnedEntry":r.has_unread_pinned_entry,"showPinnedEntries":r.show_pinned_entries})).collect::<Vec<_>>();
    Ok(page(req, op, "DiscussionParticipant", &items, f))
}

pub(super) async fn submissions(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    f: &Sel,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let items = if req.viewer_id() != Some(id) {
        vec![]
    } else if f.name == "courseWorkSubmissionsConnection" {
        let courses =
            current_course_ids_for_dashboard(req, id, req.call.ctx.clock.now_naive()).await?;
        canvas_db::graphql_dashboard::course_work_submissions(pool, id, &courses)
            .await?
            .into_iter()
            .filter(|r| {
                r.submitted_at.is_none()
                    && r.excused != Some(true)
                    && !(r.workflow_state == "graded" && r.score.is_some())
            })
            .map(|r| submission(r.id, r.assignment_id, id, &r.workflow_state))
            .collect()
    } else {
        let mut rows = canvas_db::graphql_reads::viewable_submissions(pool, id, None, None).await?;
        rows.sort_by_key(|r| std::cmp::Reverse(r.last_comment_created_at.or(r.last_comment_at)));
        rows.into_iter()
            .map(|r| submission(r.id, r.assignment_id, r.user_id, &r.workflow_state))
            .collect()
    };
    Ok(page(req, op, "Submission", &items, f))
}

fn submission(id: i64, assignment: i64, user: i64, state: &str) -> Value {
    json!({"__typename":"Submission","id":helpers::encode_relay_id("Submission",id),"_id":id.to_string(),
        "assignmentId":assignment.to_string(),"userId":user.to_string(),"state":state})
}
