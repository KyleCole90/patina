//! `CoursesController#locks`: `locked_for?(@current_user)` per asset type.

use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::discussion::{DiscussionNeed, DiscussionRows, DiscussionView};
use canvas_serializers::locked_for::LockInfo;
use serde_json::Value;

use crate::api::{Call, Fallback};
use crate::routes::assignments::CwPerm;
use crate::routes::submissions::{sub_encryption_key, sub_jwt_key};

/// `locked_for?`'s answer: `false` or the lock hash.
pub(super) fn lock_value(info: Option<LockInfo>) -> Value {
    match info {
        None => Value::Bool(false),
        Some(info) => Value::Object(info.to_json()),
    }
}

/// `Assignment#locked_for?(user)` for `ids`, in their order. Each
/// `touch_on_unlock_if_necessary` job it would enqueue goes on `touches`,
/// for the caller to enqueue after its last fallback.
pub(super) async fn assignment_locks(
    call: &Call,
    course_id: i64,
    me: Option<i64>,
    ids: &[i64],
    touches: &mut Vec<(i64, chrono::NaiveDateTime)>,
) -> Result<Vec<(i64, Option<LockInfo>)>, Fallback> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: ids.to_vec(),
        users: me.into_iter().collect(),
        viewer: me,
        ..AssignmentNeed::default()
    };
    let mut arows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (gs, cw) = arows.policy_scopes(me, domain_root);
    let mut perm = CwPerm::load(call, &gs, &cw).await?;
    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;
    let evaluated = perm
        .project(call, &mut arows, me, |p, arows| {
            let v = super::view(call, p, &arows.base);
            let av = AssignmentView { view: &v, rows: arows, encryption_key: &ek, jwt_key: jk };
            ids.iter()
                .map(|id| {
                    let a = arows.assignments.get(id).ok_or(canvas_serializers::ProjectionError::Missing("courses#locks assignment row"))?;
                    // `assignment_for_user = overridden_for(user)`'s unlock_at
                    let (unlock_at, _, _) = av.overridden_dates_for(a, me);
                    Ok((av.assignment_lock_info_unchecked(a)?, unlock_at))
                })
                .collect::<Result<Vec<_>, canvas_serializers::ProjectionError>>()
        })
        .await?;
    // `assignment_for_user.touch_on_unlock_if_necessary`: a job for an
    // unlock inside the hour, whether or not the assignment is locked
    for (&id, (_, u)) in ids.iter().zip(&evaluated) {
        if let Some(u) = u.and_then(|t| t.naive()).filter(|&u| now < u && u < now + chrono::Duration::hours(1))
            && !touches.contains(&(id, u))
        {
            touches.push((id, u));
        }
    }
    let infos: Vec<Option<LockInfo>> = evaluated.into_iter().map(|(info, _)| info).collect();
    Ok(ids.iter().copied().zip(infos).collect())
}

/// `Quizzes::Quiz#locked_for?(user)`, keyed by `quiz.asset_string`.
pub(super) async fn quiz_locks(
    call: &Call,
    course_id: i64,
    me: Option<i64>,
    ids: &[i64],
    perm: &mut super::Perm<'_>,
    missing: &mut Vec<i64>,
    touches: &mut Vec<(i64, chrono::NaiveDateTime)>,
) -> Result<Vec<(String, Value)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let rows = canvas_db::locks_rows::course_active_quizzes_opt(pool, course_id, ids, me).await?;
    use canvas_policy::coursework_facts::{AvailabilityItem, load_availability};
    use canvas_policy::module_lock::{ModuleLockOutcome, load_module_locks};
    use canvas_serializers::locked_for::ContextModuleLock;

    let items: Vec<_> = rows.iter().filter(|q| q.has_module_tags).map(|q| ("Quizzes::Quiz", q.id)).collect();
    let users: Vec<_> = me.map(UserId).into_iter().collect();
    let locks = load_module_locks(pool, &items, &users).await?;
    let paced = canvas_db::quizzes_store::course_enable_paces(pool, course_id).await?;
    let now = call.ctx.clock.now_naive();
    // `!context.is_public && !context.grants_right?(user, :participate_as_student)`
    let missing_participate = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course_id)];
            !c.is_public && !p.grants(c, me.map(UserId), "participate_as_student")
        })
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for mut q in rows {
        if q.has_overrides && let Some(uid) = me
            && let Some(quiz) = canvas_db::module_item_locks::quiz(pool, q.id, uid).await?
        {
            let item = AvailabilityItem::Quiz(q.id);
            load_availability(pool, &mut perm.facts, item).await?;
            (q.unlock_at, q.lock_at) = perm.ask(|p| {
                p.item_availability(item, CourseId(course_id), UserId(uid), q.unlock_at, q.lock_at, quiz.only_visible_to_overrides)
            }).await?;
        }
        let asset_string = format!("quizzes:quiz_{}", q.id);
        let blank = LockInfo {
            asset_string: asset_string.clone(),
            unlock_at: None,
            lock_at: None,
            can_view: None,
            context_module: None,
            manually_locked: None,
            missing_permission: None,
        };
        let info = if q.manually_unlocked == Some(true) {
            None
        } else if !paced && q.unlock_at.is_some_and(|u| u > now) {
            Some(LockInfo { unlock_at: q.unlock_at.map(Into::into), ..blank })
        } else if !paced && q.lock_at.is_some_and(|l| l <= now) {
            Some(LockInfo { lock_at: q.lock_at.map(Into::into), can_view: Some(true), ..blank })
        } else if let Some(asg) = quiz_assignment_lock(call, course_id, me, q.assignment_id, touches).await? {
            Some(asg)
        } else {
            let user = me.map(UserId);
            let (outcome, created) = perm.ask(|p| (
                p.item_locked_by_module(&locks, "Quizzes::Quiz", q.id, user, false),
                p.item_lock_missing_progressions(&locks, "Quizzes::Quiz", q.id, user),
            )).await?;
            for id in created {
                if !missing.contains(&id) {
                    missing.push(id);
                }
            }
            match outcome {
                ModuleLockOutcome::Locked(m) => Some(LockInfo {
                    context_module: Some(ContextModuleLock {
                        id: m.id, name: m.name, context_id: m.context_id, context_type: m.context_type,
                        workflow_state: m.workflow_state, unlock_at: m.unlock_at.map(Into::into),
                    }),
                    ..blank
                }),
                _ if missing_participate => Some(LockInfo { missing_permission: Some("participate_as_student".into()), ..blank }),
                _ => None,
            }
        };
        out.push((asset_string, lock_value(info)));
    }
    Ok(out)
}

/// `locked_by_assignment?`: `assignment.low_level_locked_for?(user)` for a graded quiz.
async fn quiz_assignment_lock(
    call: &Call,
    course_id: i64,
    me: Option<i64>,
    assignment_id: Option<i64>,
    touches: &mut Vec<(i64, chrono::NaiveDateTime)>,
) -> Result<Option<LockInfo>, Fallback> {
    let Some(aid) = assignment_id else {
        return Ok(None);
    };
    let mut locks = assignment_locks(call, course_id, me, &[aid], touches).await?;
    Ok(locks.pop().and_then(|(_, info)| info))
}

/// `DiscussionTopic#locked_for?(user)` for the course's active topics in
/// `ids`, in the association's order.
pub(super) async fn topic_locks(
    call: &Call,
    course_id: i64,
    me: Option<i64>,
    ids: &[i64],
) -> Result<Vec<(i64, Option<LockInfo>)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let rows = canvas_db::locks_rows::course_active_topics(pool, course_id, ids).await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let topic_ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    let now = call.ctx.clock.now_naive();
    let domain_root = call.ctx.domain_root_account.id;
    let drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            course: Some(course_id),
            topics: topic_ids.clone(),
            viewer: me,
            include_assignment: true,
            ..DiscussionNeed::default()
        },
        domain_root,
        now,
    )
    .await?;
    let (gs, cw, fs) = drows.policy_scopes(me, domain_root);
    let mut dperm = crate::routes::discussions::DiscPerm::load(call, &gs, &cw, &fs).await?;
    let enc_key = crate::routes::discussions::encryption_key(call)?;
    let jwt_key = crate::routes::discussions::jwt_encryption_key()?;
    let infos = dperm
        .ask(|p| -> Result<Vec<Option<LockInfo>>, Fallback> {
            let v = crate::routes::discussions::view(call, p, &drows.base);
            let dv = DiscussionView { view: &v, rows: &drows, encryption_key: enc_key, jwt_key };
            topic_ids.iter().map(|&tid| Ok(dv.topic_lock_info(tid, false)?)).collect()
        })
        .await??;
    Ok(topic_ids.into_iter().zip(infos).collect())
}
