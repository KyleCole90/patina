//! `AbstractAssignment#assign_peer_reviews` from `AssignmentsController#assign_peer_reviews`:
//! each submission needing reviews, in random order, takes the best-ranked
//! candidates (ties broken at random). Rails' pairing is random too, so parity
//! compares the invariants (wave 16 rule 3).

use std::collections::HashMap;

use canvas_core::yaml::Value as Y;
use canvas_db::assignments_submittable::{self as sdb, PeerSubmission};
use chrono::NaiveDateTime;
use canvas_db::{assignment_versions as av, assignments_store as store, notify_store as ns, rubric_assessments_extra as edb, submissions_rows as rows};
use crate::notifications;

use crate::api::{Call, Fallback};

fn rand_u64() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b)
}

/// `CanvasSlug.generate_securish_uuid`: 40 alphanumerics.
fn securish_uuid() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..40).map(|_| CHARS[(rand_u64() % CHARS.len() as u64) as usize] as char).collect()
}

fn ystr(s: Option<&str>) -> Y {
    s.map_or(Y::Nil, |s| Y::Str(s.to_string()))
}

struct ReviewContext<'a> {
    app: &'a crate::AppState,
    root: i64,
    request: Option<&'a crate::Ctx>,
}

impl<'a> From<&'a Call> for ReviewContext<'a> {
    fn from(call: &'a Call) -> Self {
        Self { app: &call.ctx.app, root: call.ctx.domain_root_account.id, request: Some(&call.ctx) }
    }
}

/// Assignment#do_auto_peer_review rechecks the saved options when the
/// scheduled job runs. A manual assignment may already have completed it.
pub async fn auto_assign(
    app: &crate::AppState, course: i64, root: i64, assignment: i64, now: NaiveDateTime,
) -> Result<(), Fallback> {
    let Some(a) = store::find_active_assignment_meta(app.db.default_pool(), course, assignment).await? else {
        return Ok(());
    };
    if a.peer_reviews && a.automatic_peer_reviews && !a.peer_reviews_assigned {
        let ctx = ReviewContext { app, root, request: None };
        pair(&ctx, &a, 0, a.intra_group_peer_reviews, now).await?;
    }
    Ok(())
}

/// Pairs and writes the requests, then the assignment's save.
/// Returns the requests made (`res`), in order.
pub(super) async fn assign(call: &Call, course_id: i64, asg_id: i64, now: NaiveDateTime) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let a = canvas_db::assignments_store::find_active_assignment_meta(pool, course_id, asg_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    // `params[:peer_review_count].to_i` (leading digits) and `.present?`
    let count_param: i32 = call
        .params
        .value("peer_review_count")
        .and_then(|p| p.text())
        .map(|s| s.trim().chars().take_while(char::is_ascii_digit).collect::<String>())
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    let intra = call.params.value("intra_group_peer_reviews").and_then(|p| p.text()).is_some_and(|s| !s.trim().is_empty());
    pair(&ReviewContext::from(call), &a, count_param, intra, now).await
}

async fn pair(
    ctx: &ReviewContext<'_>, a: &store::AssignmentWriteMeta, count_param: i32, intra: bool, now: NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let asg_id = a.id;
    let course_id = a.context_id;
    let count = if count_param > 0 { Some(count_param) } else { a.peer_review_count };
    let Some(count) = count.filter(|c| *c > 0) else {
        return Ok(Vec::new());
    };
    let mut subs = sdb::peer_review_submissions(pool, asg_id, course_id).await?;
    if !store::assignment_visible_to_everyone(pool, asg_id).await? {
        let ids = subs.iter().map(|s| s.user_id).collect::<Vec<_>>();
        let visible = canvas_db::modules_rows::visible_students_for_assignment(pool, course_id, &ids, asg_id).await?;
        subs.retain(|s| visible.contains(&s.user_id));
    }
    if a.automatic_peer_reviews && a.peer_reviews_due_at.is_none() {
        subs.retain(|s| s.cached_due_date.is_some_and(|date| date <= now));
    }
    let next = if !a.automatic_peer_reviews {
        None
    } else if let Some(date) = a.peer_reviews_due_at {
        (date > now.into()).then_some(date)
    } else {
        store::active_overridden_due_dates(pool, asg_id).await?.into_iter().map(crate::time_parse::WideTime::from)
            .chain(a.due_at.filter(|_| !a.only_visible_to_overrides))
            .filter(|d| *d > now.into()).min()
    };
    let discussion = if a.submission_types.as_deref() == Some("discussion_topic") && (a.group_category_id.is_none() || intra) {
        sdb::peer_discussion_members(pool, asg_id).await?
    } else {
        Vec::new()
    };
    let ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
    let pairs = sdb::peer_review_pairs(pool, &ids).await?;
    // `assessor_id_map`: reviewee submission -> its reviewers' submissions
    let mut reviewers: HashMap<i64, Vec<i64>> = ids.iter().map(|i| (*i, Vec::new())).collect();
    // `assigned_assessments`: reviewer submission -> what it reviews
    let mut reviewing: HashMap<i64, Vec<i64>> = HashMap::new();
    for (asset, assessor) in &pairs {
        if let Some(v) = reviewers.get_mut(asset) {
            v.push(*assessor);
        }
        reviewing.entry(*assessor).or_default().push(*asset);
    }
    // `submissions.sort_by { rand }`
    let mut order: Vec<(u64, &PeerSubmission)> = subs.iter().map(|s| (rand_u64(), s)).collect();
    order.sort_by_key(|(r, _)| *r);
    let pre_attrs = canvas_db::assignment_versions::load_attrs(pool, asg_id).await?;
    let mut planned = Vec::new();
    let mut made = Vec::new();
    for (_, sub) in order {
        let existing = reviewing.get(&sub.id).cloned().unwrap_or_default();
        let needed = count as usize;
        if existing.len() >= needed {
            continue;
        }
        let needed = needed - existing.len();
        // `current_candidate_set`: not already reviewed by it, not itself
        let mut candidates: Vec<&PeerSubmission> = subs.iter().filter(|c| c.id != sub.id && !existing.contains(&c.id)).collect();
        if a.group_category_id.is_some() && !intra && sub.group_id.is_some() {
            candidates.retain(|c| c.group_id != sub.group_id);
        } else if discussion.iter().any(|(id, _)| *id == sub.user_id) {
            candidates.retain(|c| discussion.contains(&(sub.user_id, Some(c.user_id))));
        }
        // `sorted_review_candidates`
        let mut keyed: Vec<((u8, u8, usize, usize, u64), &PeerSubmission)> = candidates
            .drain(..)
            .map(|c| {
                let theirs = reviewers.get(&c.id).map_or(0, Vec::len);
                let needs = u8::from(theirs >= count as usize);
                let reviews_me = u8::from(reviewers.get(&sub.id).is_some_and(|v| v.contains(&c.id)));
                let assigned = reviewing.get(&c.id).map_or(0, Vec::len);
                ((needs, reviews_me, theirs, assigned, rand_u64()), c)
            })
            .collect();
        keyed.sort_by_key(|(k, _)| *k);
        for (_, to_assess) in keyed.into_iter().take(needed) {
            let plan = Review::plan(ctx, a, sub.user_id).await?;
            planned.push((plan, sub, to_assess));
            reviewers.entry(to_assess.id).or_default().push(sub.id);
            reviewing.entry(sub.id).or_default().push(to_assess.id);
        }
    }
    for (review, sub, to_assess) in planned {
        let id = review.persist(ctx, sub.id, to_assess.id, to_assess.user_id, now).await.map_err(Fallback::after_write)?;
        made.push(id);
    }
    let assigned = next.is_none() || a.peer_reviews_assigned;
    if a.peer_review_count != Some(count) || a.intra_group_peer_reviews != intra || a.peer_reviews_assigned != assigned {
        sdb::mark_peer_reviews_assigned(pool, asg_id, count, intra, assigned, now).await?;
        let mut lead = if ctx.request.is_some() { vec!["context_id"] } else { Vec::new() };
        if count_param > 0 {
            lead.push("peer_review_count");
        }
        if ctx.request.is_some() { lead.push("intra_group_peer_reviews"); }
        if next.is_none() {
            lead.push("peer_reviews_assigned");
        }
        lead.extend(["workflow_state", "final_grader_id", "grader_count", "grader_names_visible_to_final_grader",
            "grader_comments_visible_to_graders", "graders_anonymous_to_graders", "group_category_id", "turnitin_enabled",
            "vericite_enabled", "anonymous_grading", "moderated_grading", "lti_context_id", "title", "peer_review_count",
            "peer_reviews", "context_type", "points_possible"]);
        let post = av::load_attrs(pool, asg_id).await.map_err(Fallback::after_write)?;
        if !post.same_except_updated_at(&pre_attrs) {
            av::insert_version_now(pool, asg_id, &post.version_yaml(&lead), now).await?;
        }
    }
    if let Some(date) = next.filter(|_| a.peer_reviews && !assigned) {
        super::api_crud::schedule_peer_review_job(ctx.app, asg_id, date, now).await.map_err(Fallback::after_write)?;
    }
    Ok(made)
}

/// AbstractAssignment#find_or_create_submission also versions and
/// schedules the newly created row for a student without a submission.
pub(super) async fn submission(
    call: &Call, course: &canvas_db::serializer_rows::Course, assignment: i64, user: i64, now: NaiveDateTime,
) -> Result<i64, Fallback> {
    use canvas_db::submissions_grading as grade;
    let pool = call.ctx.app.db.default_pool();
    if let Some(row) = grade::load_submission_any_state(pool, assignment, user).await? {
        return Ok(row.id);
    }
    let row = grade::find_or_create_submission_full(pool, course.id, assignment, user, course.root_account_id, now).await?;
    grade::version_empty_submission(pool, &row, now).await?;
    crate::routes::submissions::enqueue_submission_save_jobs(pool, course.id, &[row.id], now).await?;
    Ok(row.id)
}

/// Submission#assign_assessor uses the same reminder and stream for manual
/// and automatic assignment. Resolve the recipient policy before any saves.
pub(super) struct Review {
    reviewer: i64,
    rubric: Option<i64>,
    child: Option<i64>,
    notice: Option<(ns::Notification, ns::Plan)>,
}

impl Review {
    pub(super) async fn prepare(call: &Call, a: &store::AssignmentWriteMeta, reviewer: i64) -> Result<Self, Fallback> {
        Self::plan(&ReviewContext::from(call), a, reviewer).await
    }

    async fn plan(ctx: &ReviewContext<'_>, a: &store::AssignmentWriteMeta, reviewer: i64) -> Result<Self, Fallback> {
        let pool = ctx.app.db.default_pool();
        let rubric = rows::active_rubric_association_id_for_assignment(pool, a.id).await?;
        let child = if a.peer_reviews { rows::peer_review_sub_assignment_id(pool, a.id).await? } else { None };
        let mut notice = None;
        if a.workflow_state == "published" && ns::course_available(pool, a.context_id).await?
        {
            let name = if rubric.is_some() { "Rubric Assessment Submission Reminder" } else { "Peer Review Invitation" };
            notice = notifications::plan_context(
                pool, name, &[reviewer], a.root_account_id.unwrap_or(ctx.root), &[a.context_id],
            ).await?;
        }
        Ok(Self { reviewer, rubric, child, notice })
    }

    pub(super) async fn save(self, call: &Call, reviewer_sub: i64, submission: i64, reviewee: i64, now: NaiveDateTime) -> Result<i64, Fallback> {
        self.persist(&ReviewContext::from(call), reviewer_sub, submission, reviewee, now).await
    }

    async fn persist(self, ctx: &ReviewContext<'_>, reviewer_sub: i64, submission: i64, reviewee: i64, now: NaiveDateTime) -> Result<i64, Fallback> {
        let pool = ctx.app.db.default_pool();
        let (ar, created) = rows::assign_peer_review_request(
            pool, submission, reviewee, reviewer_sub, self.reviewer, self.rubric, self.child, &securish_uuid(), now,
        ).await?;
        let info = edb::remind_submission_info(pool, submission).await?.ok_or(Fallback::AFTER_WRITE)?;
        let users = canvas_db::speedgrader_rows::users_by_ids(pool, &[reviewee]).await?;
        let user = users.first();
        let zone = match ctx.request {
            Some(request) => crate::time_parse::request_zone(request).await.map_err(Fallback::after_write)?,
            None => crate::routes::calendar::tz::CalTz::utc(),
        };
        let data = av::stream_item_yaml(vec![
            ("id".into(), Y::Int(ar.id)),
            ("rubric_assessment_id".into(), ar.rubric_assessment_id.map_or(Y::Nil, Y::Int)),
            ("user_id".into(), Y::Int(ar.user_id)),
            ("asset_id".into(), Y::Int(ar.asset_id)),
            ("asset_type".into(), Y::Str(ar.asset_type.clone())),
            ("assessor_asset_id".into(), Y::Int(ar.assessor_asset_id)),
            ("assessor_asset_type".into(), Y::Str(ar.assessor_asset_type.clone())),
            ("workflow_state".into(), Y::Str(ar.workflow_state.clone())),
            ("created_at".into(), ar.created_at.map_or(Y::Nil, av::yaml_time)),
            ("updated_at".into(), ar.updated_at.map_or(Y::Nil, av::yaml_time)),
            ("uuid".into(), ystr(ar.uuid.as_deref())),
            ("rubric_association_id".into(), ar.rubric_association_id.map_or(Y::Nil, Y::Int)),
            ("assessor_id".into(), Y::Int(ar.assessor_id)),
            ("peer_review_sub_assignment_id".into(), ar.peer_review_sub_assignment_id.map_or(Y::Nil, Y::Int)),
            ("context_short_name".into(), ystr(info.course_short_name.as_deref())),
            ("type".into(), Y::Str("AssessmentRequest".into())),
            ("user_short_name".into(), ystr(user.and_then(|u| u.short_name.as_deref().or(u.name.as_deref())))),
        ], &zone.iana, |t| zone.utc_to_local(t));
        // assign_assessment appends a newly created request to the
        // reviewer's association. Both create and update send to streams.
        if created {
            sdb::insert_assessment_request_stream_item(pool, ar.id, info.course_id, self.reviewer, &data, now).await?;
        }
        edb::upsert_assessment_request_stream_item(pool, ar.id, Some(info.course_id), self.reviewer, &data, now).await?;
        if ar.workflow_state == "completed" {
            edb::delete_completed_ar_ignores(pool, ar.id, self.reviewer).await?;
        }
        if ar.workflow_state == "assigned" && let Some((notice, plan)) = self.notice {
            let base = ctx.request.map(notifications::base_url).unwrap_or_else(|| "http://localhost".into());
            let course = info.course_name.as_deref().unwrap_or("");
            let anon = info.anonymous_peer_reviews.unwrap_or(false);
            let rendered = if self.rubric.is_some() {
                notifications::rubric_assessment_submission_reminder(
                    &base, info.course_id, course, info.assignment_id, info.assignment_title.as_deref().unwrap_or(""),
                    reviewee, anon, info.anonymous_id.as_deref(),
                )
            } else {
                notifications::peer_review_invitation(
                    &base, info.course_id, course, info.assignment_id, reviewee,
                    user.and_then(|u| u.name.as_deref()).unwrap_or(""), anon, info.anonymous_id.as_deref(),
                )
            };
            let mut summaries = Vec::with_capacity(plan.summaries.len());
            if !plan.summaries.is_empty() {
                let shard = canvas_db::default_shard_id(pool).await?;
                let (url, body) = if self.rubric.is_some() {
                    let title = info.assignment_title.as_deref().unwrap_or("");
                    (rendered.url.clone(), format!("\nYou've been reminded to assess: {title}, {course}:\n"))
                } else {
                    // Unlike the email template, the summary always links to
                    // the submission by user id, even for anonymous reviews.
                    let link = format!("{}/courses/{}/assignments/{}/submissions/{reviewee}",
                        base, info.course_id, info.assignment_id);
                    let name = if anon { "Anonymous User" } else { user.and_then(|u| u.name.as_deref()).unwrap_or("") };
                    let body = format!("\nYou've been invited to peer review {name}. Follow this link to review them: {link}.\n");
                    (Some(link), body)
                };
                for summary in &plan.summaries {
                    summaries.push(ns::SummaryText {
                        subject: rendered.subject.clone(), url: url.clone(), body: body.clone(),
                        send_at: notifications::summary_send_at(summary, shard, now).map_err(Fallback::after_write)?,
                    });
                }
            }
            let msgs = vec![rendered; plan.deliveries.len()];
            let stream = ns::StreamCtx {
                context_type: "Course", context_id: info.course_id, short_name: info.course_short_name.as_deref().unwrap_or(""),
            };
            ns::write_full(pool, &notice, &plan, "AssessmentRequest", ar.id, Some(info.course_root_account_id),
                &msgs, &summaries, &[], &stream, now).await?;
        }
        Ok(ar.id)
    }
}
