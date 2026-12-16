//! The part of `routes::submissions::reads` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions/reads.rs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use canvas_db::submissions_rows as sdb;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submission::SubmissionArgs;
use canvas_serializers::submissions_ext::{SubmissionExtrasNeed, SubmissionExtrasRows, assignment_post_manually, full_submission_json};
use serde_json::{Value, json};

use super::{SubPerm, has_str, sub_encryption_key, sub_jwt_key};
use crate::api::{Call, Fallback};
use crate::routes::courses::view;

pub async fn provisional_grades_for(
    call: &Call,
    perm: &mut SubPerm<'_>,
    course_id: i64,
    rows: &AssignmentRows,
    sub_ids: &[i64],
    includes: &[String],
    viewer: Option<i64>,
) -> Result<HashMap<i64, Value>, Fallback> {
    let Some(viewer) = viewer else { return Ok(HashMap::new()) };
    let pairs: Vec<(i64, i64)> = sub_ids
        .iter()
        .filter_map(|sid| rows.submissions.get(sid))
        .map(|s| (s.assignment_id, s.user_id))
        .collect();
    let asg_ids: Vec<i64> = pairs.iter().map(|(a, _)| *a).collect::<BTreeSet<_>>().into_iter().collect();
    let pool = call.ctx.app.db.default_pool();
    let data = crate::routes::speedgrader::common::load_api_provisional_grades(pool, course_id, &asg_ids, &pairs)
        .await?;
    let origin = call.origin.clone();
    let mut map = perm
        .ask(|p| crate::routes::speedgrader::common::api_provisional_grades_json(p, &origin, &data, viewer))
        .await?;
    let inc_comments = has_str(includes, "submission_comments");
    let inc_ra = has_str(includes, "rubric_assessment");
    let inc_croc = has_str(includes, "crocodoc_urls");
    if inc_comments || inc_ra || inc_croc {
        let ek = sub_encryption_key(call)?.to_string();
        let query_tok = call.params.get("access_token").map(str::to_string);
        for d in &data {
            for sub in &d.submissions {
                let Some(Value::Array(arr)) = map.get_mut(&sub.id) else { continue };
                let cmts = if inc_comments {
                    canvas_db::speedgrader_rows::all_comments_for_submissions(pool, &[sub.id]).await?
                } else {
                    vec![]
                };
                let atts = if inc_croc {
                    let mut ids = Vec::new();
                    if let Some(a) = sub.attachment_id { ids.push(a); }
                    if let Some(raw) = sub.attachment_ids.as_deref() {
                        for p in raw.split(',') {
                            if let Ok(id) = p.trim().parse::<i64>() {
                                if !ids.contains(&id) { ids.push(id); }
                            }
                        }
                    }
                    canvas_db::speedgrader_rows::attachments_for_download_by_ids(pool, &ids).await?
                } else {
                    vec![]
                };
                for item in arr.iter_mut() {
                    let Some(obj) = item.as_object_mut() else { continue };
                    let pg_id = obj.get("provisional_grade_id").and_then(Value::as_i64).unwrap_or(0);
                    if inc_comments {
                        let list: Vec<Value> = cmts
                            .iter()
                            .filter(|c| c.provisional_grade_id == Some(pg_id) || c.provisional_grade_id.is_none())
                            .map(|c| {
                                json!({
                                    "id": c.id,
                                    "comment": c.comment,
                                    "author_id": c.author_id,
                                    "author_name": c.author_name,
                                    "created_at": canvas_serializers::time(c.created_at),
                                    "provisional_grade_id": c.provisional_grade_id,
                                    "draft": c.draft,
                                })
                            })
                            .collect();
                        obj.insert("submission_comments".into(), Value::Array(list));
                    }
                    if inc_ra && obj.contains_key("scorer_id") {
                        let ras = canvas_db::speedgrader_rows::rubric_assessments_for_provisional_grade(pool, pg_id).await?;
                        let list: Vec<Value> = ras
                            .into_iter()
                            .map(|ra| {
                                json!({
                                    "id": ra.id,
                                    "rubric_id": ra.rubric_id,
                                    "rubric_association_id": ra.rubric_association_id,
                                    "score": ra.score,
                                    "artifact_type": ra.artifact_type,
                                    "artifact_id": ra.artifact_id,
                                    "assessor_id": ra.assessor_id,
                                    "user_id": ra.user_id,
                                    "assessment_type": ra.assessment_type,
                                })
                            })
                            .collect();
                        obj.insert("rubric_assessments".into(), Value::Array(list));
                    }
                    if inc_croc {
                        let urls: Vec<Value> = atts
                            .iter()
                            .map(|a| {
                                let mut entries = serde_json::Map::new();
                                entries.insert("enable_annotations".into(), json!(true));
                                let u = canvas_serializers::attachment::canvadoc_session_url(
                                    entries,
                                    Some(viewer),
                                    a.id,
                                    &ek,
                                    query_tok.as_deref(),
                                );
                                json!({ "attachment_id": a.id, "canvadoc_url": u })
                            })
                            .collect();
                        obj.insert("crocodoc_urls".into(), Value::Array(urls));
                    }
                }
            }
        }
    }
    Ok(map)
}

/// For `include[]=peer_review_submissions`: the peer review sub assignment submissions
/// `PeerReviewSubmissionSerializer` would nest (`where(workflow_state: %w[submitted graded]).first`)
/// that `rows` doesn't have yet.
pub async fn nested_peer_review_submission_ids(
    pool: &canvas_db::PgPool,
    rows: &AssignmentRows,
    includes: &[String],
) -> Result<Vec<i64>, Fallback> {
    if !has_str(includes, "peer_review_submissions") || rows.peer_review_subs.is_empty() {
        return Ok(vec![]);
    }
    let prsa_ids: Vec<i64> = rows.peer_review_subs.values().copied().collect();
    let user_ids: Vec<i64> = rows.submissions.values().map(|s| s.user_id).collect::<BTreeSet<_>>().into_iter().collect();
    let mut first: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for m in sdb::sub_assignment_submission_metas(pool, &prsa_ids, &user_ids).await? {
        if matches!(m.workflow_state.as_str(), "submitted" | "graded") {
            let e = first.entry((m.assignment_id, m.user_id)).or_insert(m.id);
            *e = (*e).min(m.id);
        }
    }
    Ok(first.into_values().filter(|id| !rows.submissions.contains_key(id)).collect())
}

// ---------------------------------------------------------------------------
// Shared batch submission renderer (with `read_state` mark-read support)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub async fn render_submissions_batch(
    call: &Call,
    course_id: i64,
    sub_ids: &[i64],
    asg_ids: &[i64],
    extra_users: &[i64],
    includes: &[String],
    response_fields: Option<&[String]>,
    exclude_response_fields: &[String],
    anonymize_user_id: bool,
) -> Result<HashMap<i64, Value>, Fallback> {
    render_submissions_batch_as(
        call, course_id, sub_ids, asg_ids, extra_users, includes, response_fields, exclude_response_fields,
        anonymize_user_id, &[],
    )
    .await
}

/// [`render_submissions_batch`], rendering each `(submission, assignment)` in
/// `as_assignment` against that assignment, as `submission_json(submission,
/// assignment)` does with `attempt.assignment = assignment` (the activity
/// stream renders a checkpoint's submission with its parent assignment).
/// Each such assignment must be in `asg_ids`.
#[allow(clippy::too_many_arguments)]
pub async fn render_submissions_batch_as(
    call: &Call,
    course_id: i64,
    sub_ids: &[i64],
    asg_ids: &[i64],
    extra_users: &[i64],
    includes: &[String],
    response_fields: Option<&[String]>,
    exclude_response_fields: &[String],
    anonymize_user_id: bool,
    as_assignment: &[(i64, i64)],
) -> Result<HashMap<i64, Value>, Fallback> {
    render_submissions_for_viewer(
        call, call.ctx.login.as_ref().map(|l| l.user.id), course_id, sub_ids, asg_ids,
        extra_users, includes, response_fields, exclude_response_fields, anonymize_user_id, as_assignment,
    ).await
}

/// AssignmentsApiController can project a different course user's assignments.
#[allow(clippy::too_many_arguments)]
pub async fn render_submissions_for_viewer(
    call: &Call,
    viewer: Option<i64>,
    course_id: i64,
    sub_ids: &[i64],
    asg_ids: &[i64],
    extra_users: &[i64],
    includes: &[String],
    response_fields: Option<&[String]>,
    exclude_response_fields: &[String],
    anonymize_user_id: bool,
    as_assignment: &[(i64, i64)],
) -> Result<HashMap<i64, Value>, Fallback> {
    let repoint = |rows: &mut AssignmentRows| {
        for (sid, aid) in as_assignment {
            if let Some(s) = rows.submissions.get_mut(sid) {
                s.assignment_id = *aid;
            }
        }
    };
    if sub_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: asg_ids.to_vec(),
        submissions: sub_ids.to_vec(),
        users: extra_users.to_vec(),
        viewer,
        include_needs_grading: has_str(includes, "assignment"),
        include_peer_review: has_str(includes, "peer_review_submissions"),
        ..AssignmentNeed::default()
    };
    let tmp_rows = AssignmentRows::load(pool, &need, domain_root, now).await?;

    let extras_need = SubmissionExtrasNeed {
        submissions: sub_ids.to_vec(),
        assignments: asg_ids.to_vec(),
        include_comments: has_str(includes, "submission_comments")
            || has_str(includes, "submission_html_comments")
            || has_str(includes, "has_postable_comments")
            || has_str(includes, "read_state"),
        include_attachments: !has_str(exclude_response_fields, "attachments"),
        include_canvadoc_id: has_str(includes, "canvadoc_document_id"),
        include_rubric_assessment: has_str(includes, "rubric_assessment"),
        include_full_rubric_assessment: has_str(includes, "full_rubric_assessment"),
        include_history: has_str(includes, "submission_history"),
        include_read_state: has_str(includes, "read_state"),
        viewer,
        ..SubmissionExtrasNeed::default()
    };
    let mut extras =
        SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root).await?;

    let nested = nested_peer_review_submission_ids(pool, &tmp_rows, includes).await?;
    let mut rows = if extras.extra_user_ids.is_empty() && nested.is_empty() {
        tmp_rows
    } else {
        let mut need2 = need;
        need2.users.extend(extras.extra_user_ids.iter().copied());
        need2.submissions.extend(nested);
        AssignmentRows::load(pool, &need2, domain_root, now).await?
    };
    repoint(&mut rows);
    // Discussion checkpoint parents and graded discussions: preload like `show`
    // (sub-assignments, `discussion_entries`), then reload with the
    // sub-assignments and their submissions.
    let parents: Vec<(i64, i64, i64)> = sub_ids
        .iter()
        .filter_map(|sid| rows.submissions.get(sid))
        .filter(|s| {
            rows.assignments.get(&s.assignment_id).is_some_and(|a| {
                a.has_sub_assignments
                    || a.submission_types.as_deref().is_some_and(|t| t.contains("discussion_topic"))
            })
        })
        .map(|s| (s.assignment_id, s.id, s.user_id))
        .collect();
    if !parents.is_empty() {
        let (cp, cp_asgs, cp_subs) = super::checkpoints::preload(call, course_id, &parents).await?;
        let mut need3 = AssignmentNeed {
            course: Some(course_id),
            assignments: [asg_ids.to_vec(), cp_asgs].concat(),
            submissions: [sub_ids.to_vec(), cp_subs].concat(),
            users: extra_users.to_vec(),
            viewer,
            include_needs_grading: has_str(includes, "assignment"),
            include_peer_review: has_str(includes, "peer_review_submissions"),
            ..AssignmentNeed::default()
        };
        need3.users.extend(extras.extra_user_ids.iter().copied());
        rows = AssignmentRows::load(pool, &need3, domain_root, now).await?;
        repoint(&mut rows);
        super::checkpoints::finish(&mut rows, cp);
    }

    crate::user_content::prerender_submissions(call, &mut rows, viewer).await;
    if has_str(includes, "assignment") {
        crate::user_content::prerender_assignments(call, &mut rows, viewer).await;
    }
    for (id, versions) in &extras.versions_by_submission {
        let Some(sub) = rows.submissions.get(id) else { continue };
        for (attempt, _) in canvas_serializers::submissions_ext::submission_history(sub, versions)? {
            if attempt.body != sub.body || attempt.attempt != sub.attempt {
                crate::user_content::prerender_attempt(call, &mut rows.base, viewer, course_id, &attempt).await;
            }
        }
    }

    // `course_json(..., ["html_url"])` names the course on `HostUrl.context_host`
    let scheme = call.origin.split_once("://").map_or("http", |(s, _)| s);
    rows.base.context_origin = crate::routes::modules::default_host(&call.ctx).map(|h| format!("{scheme}://{h}"));
    let (gscope, cw_scope) = rows.policy_scopes(viewer, domain_root);
    let fscope = extras.files_scope(viewer, domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, Some(&fscope)).await?;
    if has_str(includes, "peer_review_submissions") {
        let on = perm.course_feature_enabled(course_id, "peer_review_allocation_and_grading").await?;
        extras.load_peer_review_submissions(pool, &rows, on).await?;
    }

    if has_str(includes, "provisional_grades") {
        extras.provisional_grades_json =
            Some(provisional_grades_for(call, &mut perm, course_id, &rows, sub_ids, includes, viewer).await?);
    }

    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;
    let (rendered, to_mark_read): (HashMap<i64, Value>, Vec<(i64, bool)>) = perm
        .ask(|p| {
            let mut v = view(call, p, &rows.base);
            v.viewer = viewer;
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let mut out = HashMap::with_capacity(sub_ids.len());
            let mut mark_ids = Vec::new();
            for &sid in sub_ids {
                let s = &rows.submissions[&sid];
                let a = &rows.assignments[&s.assignment_id];
                let (m, mark_read) = full_submission_json(
                    &av,
                    &extras,
                    &SubmissionArgs {
                        submission: sid,
                        assignment: s.assignment_id,
                        includes,
                        response_fields,
                        exclude_response_fields,
                        anonymize_user_id,
                    },
                )?;
                if mark_read {
                    let posted = if assignment_post_manually(&av, a) {
                        s.posted_at.is_some()
                    } else {
                        true
                    };
                    mark_ids.push((sid, posted));
                }
                out.insert(sid, Value::Object(m));
            }
            Ok::<_, canvas_serializers::ProjectionError>((out, mark_ids))
        })
        .await??;

    if let Some(uid) = viewer {
        for (sid, content_posted) in to_mark_read {
            let root_acct = rows
                .assignments
                .get(&rows.submissions[&sid].assignment_id)
                .map_or(domain_root, |a| a.root_account_id);
            // write-safety: marks read; Rails' rerun finds it read
            sdb::update_stream_item_instances_read_state(pool, sid, uid, "read").await?;
            sdb::participate_submission(
                pool,
                sid,
                course_id,
                uid,
                root_acct,
                "grade",
                "read",
                content_posted,
                now,
            )
            .await?;
        }
    }

    Ok(rendered)
}
