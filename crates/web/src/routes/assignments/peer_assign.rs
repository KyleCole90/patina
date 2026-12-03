//! `AbstractAssignment#assign_peer_reviews` from `AssignmentsController#assign_peer_reviews`:
//! each submission needing reviews, in random order, takes the best-ranked
//! candidates (ties broken at random). Rails' pairing is random too, so parity
//! compares the invariants (wave 16 rule 3).

use std::collections::HashMap;

use canvas_core::yaml::{self, Value as Y};
use canvas_db::assignments_submittable::{self as sdb, PeerSubmission};
use chrono::{Datelike, NaiveDateTime, Timelike};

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

fn ytime(t: NaiveDateTime) -> Y {
    Y::Time(yaml::Time {
        year: t.year(),
        month: t.month() as u8,
        day: t.day() as u8,
        hour: t.hour() as u8,
        min: t.minute() as u8,
        sec: t.second() as u8,
        nsec: t.nanosecond(),
        utc: true,
        utc_offset: 0,
    })
}

fn ystr(s: Option<&str>) -> Y {
    s.map_or(Y::Nil, |s| Y::Str(s.to_string()))
}

/// Pairs and writes the requests, then the assignment's save.
/// Returns the requests made (`res`), in order.
pub(super) async fn assign(call: &Call, course_id: i64, asg_id: i64, now: NaiveDateTime) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let fb = |why| Err(Fallback(why));
    let a = canvas_db::assignments_store::find_active_assignment_meta(pool, course_id, asg_id)
        .await?
        .ok_or(Fallback("assign_peer_reviews assignment row"))?;
    // `params[:peer_review_count].to_i` (leading digits) and `.present?`
    let count_param: i32 = call
        .params
        .value("peer_review_count")
        .and_then(|p| p.text())
        .map(|s| s.trim().chars().take_while(char::is_ascii_digit).collect::<String>())
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    let count = if count_param > 0 { Some(count_param) } else { a.peer_review_count };
    let intra = call.params.value("intra_group_peer_reviews").and_then(|p| p.text()).is_some_and(|s| !s.trim().is_empty());
    // groups, Mastery-style visibility, rubrics, graded peer reviews, automatic
    // scheduling and notifications aren't ported here
    if a.group_category_id.is_some()
        || a.only_visible_to_overrides
        || a.automatic_peer_reviews
        || a.submission_types.as_deref() == Some("discussion_topic")
        || canvas_db::assignments_store::assignment_grading_rubric_association_active(pool, asg_id).await?
        || canvas_db::assignments_store::find_peer_review_sub_full(pool, asg_id).await?.is_some()
        || canvas_db::assignments_store::any_notifications_exist(pool).await?
    {
        return fb("assignments#assign_peer_reviews creates assessment requests and reminders");
    }
    let Some(count) = count.filter(|c| *c > 0) else {
        return fb("assignments#assign_peer_reviews without a count");
    };

    let subs: Vec<PeerSubmission> = sdb::peer_review_submissions(pool, asg_id, course_id).await?;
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
    let short_names: HashMap<i64, Option<String>> =
        sdb::user_short_names(pool, &subs.iter().map(|s| s.user_id).collect::<Vec<_>>()).await?.into_iter().collect();
    let course_short = canvas_db::discussions_store::course_code(pool, course_id).await?;

    // `submissions.sort_by { rand }`
    let mut order: Vec<(u64, &PeerSubmission)> = subs.iter().map(|s| (rand_u64(), s)).collect();
    order.sort_by_key(|(r, _)| *r);
    let pre_attrs = canvas_db::assignment_versions::load_attrs(pool, asg_id).await.map_err(|_| Fallback("assign_peer_reviews version yaml"))?;
    let pre_stamps = canvas_db::assignment_versions::override_stamps(pool, asg_id).await?;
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
            // `to_assess.assign_assessor(submission)`
            let (ar, _) = canvas_db::submissions_rows::assign_peer_review_request(
                pool,
                to_assess.id,
                to_assess.user_id,
                sub.id,
                sub.user_id,
                None,
                None,
                &securish_uuid(),
                now,
            )
            .await?;
            made.push(ar.id);
            let data = Y::Hash(vec![
                (Y::Str("id".into()), Y::Int(ar.id)),
                (Y::Str("rubric_assessment_id".into()), Y::Nil),
                (Y::Str("user_id".into()), Y::Int(ar.user_id)),
                (Y::Str("asset_id".into()), Y::Int(ar.asset_id)),
                (Y::Str("asset_type".into()), Y::Str(ar.asset_type.clone())),
                (Y::Str("assessor_asset_id".into()), Y::Int(ar.assessor_asset_id)),
                (Y::Str("assessor_asset_type".into()), Y::Str(ar.assessor_asset_type.clone())),
                (Y::Str("workflow_state".into()), Y::Str(ar.workflow_state.clone())),
                (Y::Str("created_at".into()), ytime(now)),
                (Y::Str("updated_at".into()), ytime(now)),
                (Y::Str("uuid".into()), ystr(ar.uuid.as_deref())),
                (Y::Str("rubric_association_id".into()), Y::Nil),
                (Y::Str("assessor_id".into()), Y::Int(ar.assessor_id)),
                (Y::Str("peer_review_sub_assignment_id".into()), Y::Nil),
                (Y::Str("context_short_name".into()), ystr(course_short.as_deref())),
                (Y::Str("type".into()), Y::Str("AssessmentRequest".into())),
                (Y::Str("user_short_name".into()), ystr(short_names.get(&ar.user_id).cloned().flatten().as_deref())),
            ]);
            sdb::insert_assessment_request_stream_item(pool, ar.id, course_id, sub.user_id, &yaml::encode(&data), now).await?;
            reviewers.entry(to_assess.id).or_default().push(sub.id);
            reviewing.entry(sub.id).or_default().push(to_assess.id);
        }
    }
    sdb::mark_peer_reviews_assigned(pool, asg_id, count, intra, now).await?;
    super::api_crud::write_update_versions(pool, super::api_crud::UpdateCaller::Rest, asg_id, &pre_attrs, &pre_stamps, true, &[], now).await.map_err(crate::api::Fallback::after_write)?;
    Ok(made)
}
