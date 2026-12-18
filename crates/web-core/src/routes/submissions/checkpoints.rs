//! Preloads `CheckpointRows` for `submission_json`: discussion checkpoint parents
//! (`sub_assignment_submissions`, `checkpoints_needs_grading?`, reply_to_entry
//! completion time) and the user's `discussion_entries`.

use canvas_db::submissions_checkpoints as cdb;
use canvas_serializers::assignment::AssignmentRows;
use canvas_serializers::discussion::{
    ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, EntryArgs,
};
use canvas_serializers::submission::{CheckpointRows, SubSubmission};
use serde_json::Value;

use crate::api::{Call, Fallback};
use crate::routes::courses::view;
use crate::routes::discussions::DiscPerm;
use crate::routes::submissions::{sub_encryption_key, sub_jwt_key};

/// Phase 1, before `AssignmentRows::load`: everything keyed by `(assignment, submission, user)`.
/// Returns the rows plus sub-assignment and sub-submission ids to add to the load.
pub async fn preload(
    call: &Call,
    course_id: i64,
    targets: &[(i64, i64, i64)],
) -> Result<(CheckpointRows, Vec<i64>, Vec<i64>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut cp = CheckpointRows::default();
    let (mut extra_asgs, mut extra_subs) = (vec![], vec![]);
    for &(asg_id, sub_id, user_id) in targets {
        let topic = cdb::assignment_root_topic(pool, asg_id).await?;
        let subs = cdb::active_sub_assignments(pool, asg_id).await?;
        let mut has_active = false;
        let mut list: Vec<SubSubmission> = vec![];
        for (sa_id, tag) in subs {
            let (active, any) = cdb::sub_submission_for_user(pool, sa_id, user_id).await?;
            let Some(row) = active else {
                if !any {
                    // Rails raises MissingSubAssignmentSubmissionError.
                    return Err(Fallback::raised(
                        "Checkpoints::SubAssignmentSubmissionSerializer::MissingSubAssignmentSubmissionError",
                        format!("Submission is missing for SubAssignment {sa_id} and user {user_id}"),
                    ));
                }
                continue;
            };
            has_active = true;
            if tag.as_deref() == Some("reply_to_entry") {
                let t = match topic {
                    Some((tid, _, n)) if n > 0 => {
                        cdb::nth_reply_created_at(pool, tid, user_id, n).await?
                    }
                    _ => None,
                };
                cp.completion_times.insert(row.id, t);
            }
            extra_asgs.push(sa_id);
            extra_subs.push(row.id);
            list.push(SubSubmission {
                assignment_id: sa_id,
                submission_id: row.id,
                sub_assignment_tag: tag,
                published_grade: row.published_grade,
                published_score: row.published_score,
            });
        }

        // Group topics search their child topics (one per group) for the user's entries.
        if let Some((tid, group_category, _)) = topic {
            let eids = if group_category.is_some() {
                cdb::active_child_topic_entry_ids_for_user(pool, tid, user_id).await?
            } else {
                cdb::active_entry_ids_for_user(pool, tid, user_id).await?
            };
            let json = serialize_entries(call, course_id, &eids).await?;
            // Sub-assignments reach the same topic through `parent_assignment`.
            for sub in &list {
                cp.entries.insert(sub.submission_id, json.clone());
            }
            cp.entries.insert(sub_id, json);
            // a version-loaded attempt's yaml `user_id` is local to the assignment's
            // shard; Rails reads it relative to the login shard
            let (asg, user) = (canvas_core::id::GlobalId(asg_id), canvas_core::id::GlobalId(user_id));
            if asg.shard() != 0 && user.shard() == asg.shard() && group_category.is_none() {
                let eids = cdb::active_entry_ids_for_user(pool, tid, user.local()).await?;
                cp.history_entries.insert(sub_id, serialize_entries(call, course_id, &eids).await?);
            }
        }
        cp.sub_submissions.insert(sub_id, (has_active, list));
    }
    Ok((cp, extra_asgs, extra_subs))
}

/// Phase 2, after the load: `Submission#checkpoints_needs_grading?` per parent.
pub fn finish(rows: &mut AssignmentRows, mut cp: CheckpointRows) {
    for (&parent, (_, subs)) in &cp.sub_submissions {
        let needs = subs.iter().any(|sub| {
            rows.submissions.get(&sub.submission_id).is_some_and(|s| {
                s.submission_type.is_some()
                    && (s.workflow_state == "pending_review"
                        || (matches!(s.workflow_state.as_str(), "submitted" | "graded")
                            && (s.score.is_none()
                                || !s.grade_matches_current_submission.unwrap_or(false))))
            })
        });
        if needs {
            cp.needs_grading.insert(parent);
        }
    }
    rows.checkpoints = Some(Box::new(cp));
}

pub async fn serialize_entries(
    call: &Call,
    course_id: i64,
    entry_ids: &[i64],
) -> Result<Vec<Value>, Fallback> {
    if entry_ids.is_empty() {
        return Ok(vec![]);
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let drows = DiscussionRows::load(
        call.ctx.app.db.default_pool(),
        &DiscussionNeed {
            course: Some(course_id),
            entries: entry_ids.to_vec(),
            viewer: me,
            include_subentries: true,
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        call.ctx.clock.now_naive(),
    )
    .await?;
    let (gs, cw, fs) = drows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(call, &gs, &cw, &fs).await?;
    let enc_key = sub_encryption_key(call)?;
    let jwt_key = sub_jwt_key()?;
    perm.ask(|p| -> Result<Vec<Value>, Fallback> {
        let v = view(call, p, &drows.base);
        let dv = DiscussionView { view: &v, rows: &drows, encryption_key: enc_key, jwt_key };
        let args = EntryArgs::default_for(ContextKind::Course(course_id));
        entry_ids
            .iter()
            .map(|&eid| Ok(Value::Object(dv.discussion_entry_api_json(eid, &args)?)))
            .collect()
    })
    .await?
}
