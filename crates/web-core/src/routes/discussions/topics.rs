//! The part of `routes::discussions::topics` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/topics.rs.

use canvas_db::discussions_store as ddb;
use canvas_db::discussions_store::TopicRow;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use crate::routes::inbox::serialize::truncate_text;
use super::{DiscPerm, ResolvedContext, context_base_scope};
use crate::api::{Call, Fallback};

pub async fn plan_subtopics(
    pool: &canvas_db::PgPool,
    root_id: i64,
    title: Option<&str>,
    category: Option<i64>,
) -> Result<Vec<(i64, String)>, canvas_db::Error> {
    let groups = ddb::subtopic_titles(pool, root_id, title, category).await?;
    Ok(groups.into_iter().map(|(id, title)| (id, truncate_text(&title, 250))).collect())
}

/// Users whose stream items survive a module lock on the topic.
pub async fn unlocked_stream_users(
    call: &Call, ctx: &ResolvedContext, topic_id: i64, persist_progressions: bool,
) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let users = ddb::topic_stream_instance_users(pool, topic_id).await?;
    let mut lscope = context_base_scope(ctx, call.ctx.user_id());
    lscope.users.extend(users.iter().map(|&u| UserId(u)));
    let lcw = CourseworkScope { discussion_topics: vec![topic_id], ..CourseworkScope::default() };
    let mut lperm = DiscPerm::load(call, &lscope, &lcw, &FilesScope::default()).await?;
    let locked: Vec<bool> = lperm
        .ask(|p| {
            users
                .iter()
                // without `deep_check_if_needed` a missing or stale progression is a lock,
                // so the outcome is never `NeedsEvaluation`
                .map(|&u| {
                    p.item_locked_by_module(&p.facts.wiki.module_locks, "DiscussionTopic", topic_id, Some(UserId(u)), false)
                        != canvas_policy::module_lock::ModuleLockOutcome::Unlocked
                })
                .collect::<Vec<bool>>()
        })
        .await?;
    if persist_progressions {
        // locked_by_module_item? creates missing progressions even without
        // deep evaluation. An assignment invokes it after saving the topic.
        for (&user, &locked) in users.iter().zip(&locked) {
            if locked {
                crate::routes::modules::progression::item_locked(
                    &call.ctx, &lperm.facts.wiki.module_locks, "DiscussionTopic", topic_id, user, false,
                ).await.map_err(Fallback::after_write)?;
            }
        }
    }
    let keep: Vec<i64> = users.iter().zip(&locked).filter(|(_, l)| !**l).map(|(u, _)| *u).collect();
    Ok(keep)
}

/// [`observer_alerts`] for a course announcement.
pub async fn enqueue_observer_alerts(
    pool: &canvas_db::PgPool,
    course_id: i64,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};
    if !ddb::course_has_linked_observers(pool, course_id).await? {
        return Ok(());
    }
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Announcement", topic_id, "create_observer_alerts")
            .kwargs(vec![("synchronous".into(), RubyValue::Bool(true))])
            .sender(Sender::SelfObject),
    );
    let opts = RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
        priority: canvas_jobs::queue::priority::LOW,
        max_attempts: 1,
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

pub async fn enqueue_delayed_post_job(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    is_announcement: bool,
    run_at: impl Into<crate::time_parse::WideTime>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        // the record's own class (`Announcement` is an STI subclass)
        canvas_jobs::ruby::PerformableMethod::on_record(
            if is_announcement { "Announcement" } else { "DiscussionTopic" },
            topic_id,
            "update_based_on_date",
        )
        .kwargs(vec![(
            "for_blueprint".into(),
            canvas_jobs::ruby::RubyValue::Nil,
        )])
        // `delay(...)` from the topic's own after_save callback
        .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue_at(&mut conn, &job, &opts, run_at.into(), now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

/// `SendToStream#clear_stream_items`: `delay_if_production` runs it inline in test mode.
pub async fn clear_topic_stream_items(
    call: &Call,
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if call.ctx.app.test_mode {
        ddb::delete_topic_stream_items(pool, topic_id).await?;
        Ok(())
    } else {
        enqueue_stream_items_delete(pool, topic_id, now).await
    }
}

/// Enqueues `StreamItem.delete_all_for(["DiscussionTopic", id], ["DiscussionTopic", id])`, so
/// Ruby workers delete the items and invalidate `StreamItemCache` in Redis.
pub async fn enqueue_stream_items_delete(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pair = canvas_jobs::ruby::RubyValue::Array(vec![
        canvas_jobs::ruby::RubyValue::Str("DiscussionTopic".into()),
        canvas_jobs::ruby::RubyValue::Int(topic_id),
    ]);
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_class("StreamItem", "delete_all_for")
            .args(vec![pair.clone(), pair]),
    );
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

/// The copy's `schedule_delayed_transitions` on its first save (a new
/// record's `delayed_post_at` counts as changed). A graded copy saves after
/// its assignment, so callers run this once the assignment's rows are written.
pub async fn schedule_copy_delayed_post(
    pool: &canvas_db::PgPool,
    topic: &TopicRow,
    new_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    match topic.delayed_post_at {
        Some(run_at) => enqueue_delayed_post_job(pool, new_id, topic.is_announcement(), run_at, now).await,
        None => Ok(()),
    }
}

/// `DiscussionTopic#duplicate` and its `save!` for a topic without an
/// assignment: the copy (`copy_title` from `get_copy_title`), the author's
/// participant (subscription held when `hold`), and a group set's children.
#[allow(clippy::too_many_arguments)]
pub async fn duplicate_topic_rows(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    topic: &TopicRow,
    me: i64,
    workflow_state: &str,
    initial_pos: Option<i32>,
    last_reply_at: Option<chrono::NaiveDateTime>,
    hold: bool,
    title: Option<String>,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let copy_title = match title {
        Some(title) => title,
        None => compute_copy_title(pool, ctx.context_type(), ctx.id(), topic.title.as_deref().unwrap_or("")).await?,
    };
    let new_id = ddb::duplicate_discussion_topic(
        pool,
        topic,
        &copy_title,
        me,
        workflow_state,
        initial_pos,
        last_reply_at,
        now,
    )
    .await?;
    if hold {
        ddb::set_author_participant_subscribed(pool, new_id, me, false).await?;
    }
    if topic.group_category_id.is_some() {
        let plan = plan_subtopics(pool, new_id, None, None).await?;
        ddb::refresh_subtopics(pool, new_id, &plan, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    Ok(new_id)
}

/// `DuplicatingObjects#get_copy_title(topic, "Copy", title)`.
pub async fn compute_copy_title(
    pool: &canvas_db::PgPool,
    context_type: &str,
    context_id: i64,
    entity_title: &str,
) -> Result<String, Fallback> {
    let normalize = |s: &str| s.replace(' ', "-").to_lowercase();
    let copy_suffix = "Copy";
    let norm_title = normalize(entity_title);
    let norm_suffix = "copy";

    let (is_multiple_copy, possible_num) = if let Some(idx) = norm_title.rfind("copy-") {
        let after = &norm_title[idx + 5..];
        if after.bytes().all(|b| b.is_ascii_digit()) {
            let num = if after.is_empty() {
                None
            } else {
                after.parse::<u64>().ok()
            };
            (true, num)
        } else {
            (false, None)
        }
    } else {
        (false, None)
    };

    let (potential_title, mut num_to_try) = if norm_title.ends_with(norm_suffix) || is_multiple_copy {
        let next = possible_num.map(|n| n + 1).unwrap_or(2);
        (entity_title.to_string(), next)
    } else {
        (format!("{entity_title} {copy_suffix}"), 2)
    };

    let title_base = if is_multiple_copy {
        potential_title
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .to_string()
    } else {
        format!("{potential_title} ")
    };
    let search_term = if title_base.is_empty() {
        String::new()
    } else {
        let mut chars = title_base.chars();
        chars.next_back();
        chars.as_str().to_string()
    };

    let existing: std::collections::HashSet<String> =
        ddb::topic_titles_starting_with(pool, context_type, context_id, &search_term)
            .await?
            .into_iter()
            .map(|t| normalize(&t))
            .collect();

    if !existing.contains(&normalize(&potential_title)) {
        return Ok(potential_title);
    }
    loop {
        let attempt = format!("{title_base}{num_to_try}");
        num_to_try += 1;
        if !existing.contains(&normalize(&attempt)) {
            return Ok(attempt);
        }
    }
}

/// DiscussionTopic#destroy after the caller has authorized the delete.
/// The API controller separately enforces the blueprint editing restriction.
pub async fn destroy_topic_rows(
    call: &Call,
    ctx: &ResolvedContext,
    topic: &TopicRow,
    me: i64,
    topic_mid: Option<&str>,
) -> Result<(TopicRow, Option<chrono::NaiveDateTime>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let class_name = if topic.is_announcement() {
        "Announcement"
    } else {
        "DiscussionTopic"
    };
    // DiscussionTopic#destroy cascades only from a root topic to an
    // active assignment. Check the full cascade before deleting the topic.
    let assignment = if let (ResolvedContext::Course(c), Some(aid), None) = (ctx, topic.assignment_id, topic.root_topic_id) {
        use canvas_db::assignments_store as store;
        match store::find_active_assignment_meta(pool, c.id, aid).await? {
            // Submittable#for_assignment? checks the class name even when
            // an assignment_id is present.
            Some(meta) if meta.submission_types.as_deref().is_some_and(|kinds| {
                kinds.contains(if topic.is_announcement() { "announcement" } else { "discussion_topic" })
            }) => {
                let plan = crate::routes::assignments::DestroyPlan::plan(call, c.id, &meta, aid, Some(topic.id)).await?;
                canvas_db::assignment_versions::load_attrs(pool, aid).await?;
                Some((c, meta, plan))
            }
            _ => None,
        }
    } else {
        None
    };
    // `child_topics.each(&:destroy)` includes previously deleted children.
    let children = ddb::all_child_topics(pool, topic.id).await?;
    let mut child_mids = Vec::with_capacity(children.len());
    let mut tag_ids = ddb::topic_content_tag_ids(pool, topic.id, class_name).await?;
    for child in &children {
        tag_ids.extend(ddb::topic_content_tag_ids(pool, child.id, "DiscussionTopic").await?);
        child_mids.push(canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", child.id).await?);
    }
    let tags = canvas_db::modules_rows::content_tags_by_ids(pool, &tag_ids).await?;
    let mut module_items = Vec::new();
    // `ContentTag#destroy` on a tag outside a module: its deleted save, and an
    // outcome alignment's course touch
    let mut plain_tags = Vec::new();
    for tag in &tags {
        let Some(module_id) = tag.context_module_id.filter(|_| tag.context_type == "Course") else {
            if tag.context_module_id.is_some() {
                return Err(Fallback::NOT_FOUND);
            }
            if !tag.deleted() {
                plain_tags.push(tag);
            }
            continue;
        };
        // `destroy_tag_db` resets the paced overrides the tag carried
        let course = canvas_db::modules_rows::find_course(pool, tag.context_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let modules = canvas_db::modules_rows::context_modules_by_ids(pool, &[module_id]).await?;
        let cm = modules.first().ok_or(Fallback::NOT_FOUND)?;
        canvas_db::modules_rows::parse_completion_requirements(cm.completion_requirements.as_deref())
            .map_err(crate::api::raised::stored_yaml)?;
        // An unchanged save on a previously destroyed item doesn't touch its timestamp.
        if !tag.deleted() {
            module_items.push((course, module_id, tag));
        }
    }
    // `default_values`: a group-set topic's `Time.zone.parse("Jan 1 2000")`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let jan_2000 = chrono::NaiveDate::from_ymd_opt(2000, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0))
        .expect("2000-01-01 is a valid date");
    let subtopics_default = zone.local_to_utc(jan_2000);
    // Announcement#set_default_title counts as a content change on the save.
    let stream_recipients = if topic.is_announcement() && topic.title.is_none()
        && topic.cloned_item_id.is_none() && !topic.effective_delayed_post_at().is_some_and(|d| d > now.into())
    {
        let row = canvas_db::graphql_discussions::find_topic(pool, topic.id).await?.ok_or(Fallback::NOT_FOUND)?;
        super::topic_stream::participants_with_visibility(pool, ctx, &row, now).await?
    } else {
        Vec::new()
    };
    for (course, module_id, tag) in module_items {
        crate::routes::modules::destroy_tag_db(call, &course, module_id, tag, Some(me), now)
            .await.map_err(Fallback::after_write)?;
    }
    for tag in plain_tags {
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        canvas_db::modules_rows::soft_delete_content_tag(&mut conn, tag.id, now).await.map_err(Fallback::after_write)?;
        drop(conn);
        if tag.tag_type.as_deref() == Some("learning_outcome") && tag.context_type == "Course" {
            canvas_db::assignments_store::touch_course(pool, tag.context_id, now).await.map_err(Fallback::after_write)?;
        }
    }
    if !stream_recipients.is_empty() {
        super::topic_stream::upsert_topic_stream_item_as(pool, ctx, topic.id, &stream_recipients, now, crate::routes::graphql::StreamTimes::Plain, None)
            .await.map_err(Fallback::after_write)?;
    }
    // the announcement's `respect_context_lock_rules` on the save
    let mut changed_cols = vec!["workflow_state"];
    if topic.is_announcement() {
        let lock = match ctx {
            ResolvedContext::Course(c) => !topic.locked && course_locks_all_announcements(pool, c.id).await.map_err(Fallback::after_write)?,
            ResolvedContext::Group(_) => false,
        };
        if lock {
            changed_cols.push("locked");
            ddb::lock_topic(pool, topic.id).await.map_err(Fallback::after_write)?;
        }
    }

    let (deleted, subtopics_refreshed_at) =
        soft_delete_topic_saves(call, topic, ctx.context_type(), ctx.id(), class_name, &stream_recipients, subtopics_default).await.map_err(Fallback::after_write)?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "DiscussionTopic",
        topic.id,
        topic_mid,
        canvas_db::master_courses::RestrictedModel::DiscussionTopic,
        &changed_cols,
        true,
        now,
    )
    .await.map_err(Fallback::after_write)?;
    if let Some((course, meta, plan)) = assignment {
        // loaded through `topic.assignment`: no attribute leads the version
        plan.apply(call, course, &meta, meta.id, Some(&[]), true, now).await.map_err(Fallback::after_write)?;
    }
    for (child, mid) in children.iter().zip(child_mids) {
        soft_delete_topic_saves(call, child, &child.context_type, child.context_id, "DiscussionTopic", &[], subtopics_default)
            .await
            .map_err(Fallback::after_write)?;
        if child.workflow_state != "deleted" {
            crate::master_courses::mark_downstream_if_child(
                pool, "DiscussionTopic", child.id, mid.as_deref(),
                canvas_db::master_courses::RestrictedModel::DiscussionTopic,
                &["workflow_state"], true, now,
            ).await.map_err(Fallback::after_write)?;
        }
    }

    Ok((deleted, subtopics_refreshed_at))
}

/// The deleted save of `DiscussionTopic#destroy` for one topic: the row and its
/// callbacks, `sync_attachment_with_publish_state` (a deleted topic isn't
/// unpublished, so only its dates lock the file), and the stream items.
async fn soft_delete_topic_saves(
    call: &Call,
    topic: &TopicRow,
    context_type: &str,
    context_id: i64,
    class_name: &str,
    regenerated: &[i64],
    subtopics_default: chrono::NaiveDateTime,
) -> Result<(TopicRow, Option<chrono::NaiveDateTime>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let subtopics_refreshed_at = ddb::default_subtopics_refreshed_at(pool, topic.id, subtopics_default).await?;
    let deleted = ddb::soft_delete_topic_after_stream_update(
        pool, topic.id, context_type, context_id, class_name, call.ctx.app.test_mode, regenerated, now,
    ).await?;
    if let Some(att_id) = topic.attachment_id {
        let locked = topic.delayed_post_at.is_some_and(|d| d > now.into()) || topic.lock_at.is_some_and(|d| d < now.into());
        ddb::sync_attachment_publish_state(pool, att_id, locked, now).await?;
    }
    if !call.ctx.app.test_mode {
        enqueue_stream_items_delete(pool, topic.id, now).await?;
    }
    Ok((deleted, subtopics_refreshed_at))
}

/// `Course#lock_all_announcements?`: the inherited setting, or an elementary
/// homeroom course.
pub async fn course_locks_all_announcements(
    pool: &canvas_db::PgPool,
    course_id: i64,
) -> Result<bool, Fallback> {
    let Some((settings, account_id, homeroom)) = ddb::course_announcement_lock_facts(pool, course_id).await? else {
        return Ok(false);
    };
    let chain = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
    use crate::page::env_helpers::{account_inherited_bool, course_inherited_bool};
    Ok(course_inherited_bool(settings.as_deref(), &chain, "lock_all_announcements", false)
        || (homeroom && account_inherited_bool(&chain, "enable_as_k5_account", false)))
}
