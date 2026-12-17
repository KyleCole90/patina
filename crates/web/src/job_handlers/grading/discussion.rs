//! A discussion entry runs its contribution action after commit. Deletions
//! may refresh attachments but never create a submission or complete an item.
use super::{ActionEnv, Call, Clock, Env, JobError, R, modules};
use canvas_db::{discussions_store, graphql_discussions as topics, graphql_wave7 as entries};
use canvas_policy::{
    enrollment_facts::GroupScope,
    ids::{CourseId, UserId},
};
use canvas_web_core::{
    api::Fallback,
    routes::{
        discussions::{
            entry_create::plan_checkpoints,
            module_action::{ModuleAction, context_module_action_env},
        },
        lti::asset_processor::resubmit::Notifier,
    },
};
use canvas_web_discussions::routes::discussions::{
    submit_discussion_entry, sync_entry_attachments,
};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, class } = &call.receiver else {
        return Err(JobError::new("Invalid discussion receiver"));
    };
    let pool = env.pool;
    let (tid, users, deleted) = if class == "DiscussionEntry" {
        let e = discussions_store::entries_by_ids(pool, &[*id])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| JobError::not_found(class))?;
        let (Some(topic), Some(user)) = (e.discussion_topic_id, e.user_id) else {
            return Ok(());
        };
        (
            topic,
            vec![user],
            e.workflow_state.as_deref() == Some("deleted"),
        )
    } else {
        let users:Vec<i64>=sqlx::query_scalar("SELECT DISTINCT user_id FROM (SELECT user_id FROM public.discussion_entries WHERE discussion_topic_id=$1 UNION ALL SELECT user_id FROM public.discussion_topics WHERE id=$1) posters WHERE user_id IS NOT NULL ORDER BY user_id")
 .bind(id).fetch_all(pool).await?;
        (*id, users, false)
    };
    let Some(mut topic) = topics::find_topic(pool, tid).await? else {
        return if class == "DiscussionEntry" {
            Ok(())
        } else {
            Err(JobError::not_found(class))
        };
    };
    if let Some(root) = topic.root_topic_id
        && let Some(parent) = topics::find_topic(pool, root).await?
    {
        topic = parent;
    }
    let cid = match topic.context_type.as_str() {
        "Course" => topic.context_id,
        "Group" => {
            let course: Option<i64> = sqlx::query_scalar(
                "SELECT context_id FROM public.groups WHERE context_type='Course' AND id=$1",
            )
            .bind(topic.context_id)
            .fetch_optional(pool)
            .await?;
            let Some(id) = course else { return Ok(()) };
            id
        }
        _ => return Ok(()),
    };
    let clock = Clock::Frozen(env.now().and_utc());
    let ctx = ActionEnv {
        app: super::super::app(),
        clock: &clock,
        domain_root_account_id: topic.root_account_id,
    };
    let mut contents = vec![("DiscussionTopic", topic.id)];
    contents.extend(topic.assignment_id.map(|id| ("Assignment", id)));
    for uid in users {
        if let Some(aid) = topic.assignment_id {
            ensure_submission(ctx, &topic, cid, uid, aid, deleted)
                .await
                .map_err(|e| JobError::new(e.0))?;
        }
        if !deleted {
            context_module_action_env(ctx, cid, uid, &contents, ModuleAction::Contributed)
                .await
                .map_err(|e| JobError::new(e.0))?;
        }
    }
    Ok(())
}

async fn ensure_submission(
    ctx: ActionEnv<'_>,
    topic: &topics::DiscussionTopicFullRow,
    cid: i64,
    uid: i64,
    aid: i64,
    deleted: bool,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let scope = GroupScope {
        users: vec![UserId(uid)],
        courses: vec![CourseId(cid)],
        ..Default::default()
    };
    let mut perm = ctx.perm(scope, &[]).await?;
    if !perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(cid)],
                Some(UserId(uid)),
                "participate_as_student",
            )
        })
        .await?
    {
        return Ok(());
    }
    let Some(a) = entries::find_graded_topic_assignment(pool, aid).await? else {
        return Ok(());
    };
    let differentiated = a.only_visible_to_overrides
        || entries::has_active_overrides_for_assignment(pool, aid).await?;
    if a.workflow_state == "deleted"
        || differentiated
            && !modules::visible_assignment_ids_for_students(pool, cid, &[uid])
                .await?
                .contains(&aid)
    {
        return Ok(());
    }
    let tid = if topic.is_root_topic() {
        entries::child_topic_for_user(pool, topic.id, uid)
            .await?
            .unwrap_or(topic.id)
    } else {
        topic.id
    };
    let Some(course) = modules::find_course(pool, cid).await? else {
        return Ok(());
    };
    let checkpoints = Notifier::new(ctx.app, Some(topic.root_account_id), now)
        .await?
        .flag(course.account_id, "discussion_checkpoints")
        .await?;
    let mut existing = Vec::new();
    let mut pending = Vec::new();
    if a.has_sub_assignments && checkpoints {
        let mut plans = Vec::new();
        plan_checkpoints(
            pool,
            uid,
            topic,
            tid,
            cid,
            aid,
            None,
            &mut plans,
            &mut existing,
        )
        .await?;
        pending.extend(plans.into_iter().map(|(id, at, due)| (id, Some(at), due)));
    } else {
        match entries::find_active_submission_for_user(pool, aid, uid).await? {
            Some((id, kind, state, ids))
                if deleted
                    || kind.as_deref() == Some("discussion_topic") && state != "unsubmitted" =>
            {
                existing.push((id, ids))
            }
            _ if !deleted => {
                let due = if differentiated {
                    entries::submission_cached_due_date(pool, aid, uid)
                        .await?
                        .flatten()
                } else {
                    None
                };
                pending.push((aid, None, due));
            }
            _ => {}
        }
    }
    if !deleted {
        for (id, at, due) in pending {
            let sid =
                submit_discussion_entry(ctx, None, tid, cid, id, uid, at, due, checkpoints, now)
                    .await?;
            existing.push((sid, None));
        }
    }
    for (sid, _) in existing {
        sync_entry_attachments(pool, tid, uid, sid, topic.root_account_id, now).await?;
    }
    Ok(())
}
