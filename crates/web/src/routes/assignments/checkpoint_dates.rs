//! `LearningObjectDatesController#update_checkpointed_assignment`: a
//! checkpointed topic's dates go through `prepare_checkpoints_dates` and the
//! `DiscussionCheckpointUpdaterService` once per checkpoint.

use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::checkpoint_writes as cdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId};
use chrono::NaiveDateTime;

use super::checkpoints::{self as cp, CheckpointInput, CheckpointOverride, REPLY_TO_ENTRY, REPLY_TO_TOPIC};
use super::{CwPerm, parse_iso8601_utc, unauthorized};
use crate::api::{Call, Fallback, Param};

type Dates = (Option<NaiveDateTime>, Option<NaiveDateTime>, Option<NaiveDateTime>);

pub(super) async fn update_checkpointed_topic(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    topic_id: i64,
    parent_id: i64,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let gscope = GroupScope { courses: vec![CourseId(course.id)], ..GroupScope::default() };
    let mut perm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await?;
    let enabled = perm.ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints")).await?;
    if !enabled {
        return Err(Fallback::raised(
            "Checkpoints::FlagDisabledError",
            "discussion_checkpoints feature flag must be enabled".to_string(),
        ));
    }
    let cmeta = store::course_write_meta(pool, course.id).await?;
    let (zone, _) = super::assignment_zone(call).await?;
    if super::date_details::lod_blueprint_date_lock_blocks(
        call,
        pool,
        canvas_db::master_courses::RestrictedModel::Assignment,
        "Assignment",
        parent_id,
    )
    .await?
    {
        return Ok(unauthorized(call));
    }
    if store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await? {
        return Err(Fallback("learning_object_dates update assignment grading periods"));
    }
    if store::any_notifications_exist(pool).await? {
        return Err(Fallback("learning_object_dates update assignment notifications"));
    }
    let Some(parent) = store::find_active_assignment_meta(pool, course.id, parent_id).await? else {
        return Err(Fallback("learning_object_dates checkpoint parent"));
    };
    let (required, effective_gc) = cdb::topic_checkpoint_context(pool, topic_id, parent_id).await?;
    let required = required.unwrap_or(0);
    if required <= 0 {
        return Err(Fallback("learning_object_dates checkpoint required replies"));
    }

    let (inputs, dates_present) = prepare_checkpoints_dates(call, pool, &zone, now, required).await?;
    let diff_tags = crate::routes::groups_collab::account_allows_diff_tags(call, course.account_id).await?;
    cp::check_lod_checkpoint_overrides(pool, course.id, parent_id, effective_gc, diff_tags, &inputs).await?;
    // the reply_to_entry save's `sync_with_parent` (the first is `saved_by: :transaction`)
    let entry_was = cdb::checkpoint_pair(pool, parent_id, REPLY_TO_ENTRY).await?.ok_or(Fallback("checkpoint update creates a checkpoint"))?;
    let parent_submittable = if let Some(first) = inputs.first().filter(|i| parent.only_visible_to_overrides != i.only_visible) {
        let Some(linked) = super::submittable::Linked::find(pool, parent_id, "discussion_topic").await? else {
            return Err(Fallback("learning_object_dates checkpoint parent topic"));
        };
        let saved = super::submittable::Saved {
            course_id: course.id,
            assignment_id: parent_id,
            title: parent.title.as_deref().unwrap_or(""),
            description: parent.description.as_deref(),
            due_at: parent.due_at,
            unlock_at: parent.unlock_at,
            lock_at: parent.lock_at,
            points_possible: parent.points_possible,
            assignment_group_id: parent.assignment_group_id,
            published: parent.workflow_state == "published",
            only_visible_to_overrides: first.only_visible,
            dates_changed: false,
            desc_has_associations: false,
        };
        Some(super::submittable::plan(pool, &linked, &saved, now).await?)
    } else {
        None
    };
    let (_, sub_was, due_was, _, _) = cdb::parent_checkpoint_fields(pool, parent_id).await?;
    if !sub_was || due_was.is_some() {
        return Err(Fallback("learning_object_dates checkpoint parent state"));
    }

    let root_account_id = course.root_account_id;
    let mut changed_override_cps = Vec::new();
    let mut parent_vis_changed = false;
    for (input, dp) in inputs.iter().zip(dates_present.iter().copied()) {
        let res = cp::update_discussion_checkpoint_with_parent(
            call,
            course.id,
            root_account_id,
            parent_id,
            topic_id,
            required,
            input,
            dp,
            parent_submittable.as_ref(),
            now,
        )
        .await?;
        if res.overrides_changed {
            changed_override_cps.push(res.checkpoint_id);
        }
        parent_vis_changed |= res.parent_visibility_changed;
    }
    let (mut unlock_at, mut lock_at) = (parent.unlock_at, parent.lock_at);
    if let Some((entry, dp)) = inputs.iter().zip(dates_present.iter().copied()).find(|(i, _)| i.tag == REPLY_TO_ENTRY) {
        let secs = |t: Option<NaiveDateTime>| t.map(|t| t.and_utc().timestamp());
        let target_unlock = if dp[1] { entry.unlock_at } else { entry_was.p_unlock_at };
        let target_lock = if dp[2] { entry.lock_at } else { entry_was.p_lock_at };
        let unlock_changed = secs(entry_was.unlock_at) != secs(target_unlock);
        let lock_changed = secs(entry_was.lock_at) != secs(target_lock);
        if unlock_changed {
            unlock_at = target_unlock;
        }
        if lock_changed {
            lock_at = target_lock;
        }
        if unlock_changed || lock_changed {
            // the parent was read through the checkpoint's `parent_assignment`
            let lead: &[&str] = if parent_vis_changed {
                &["only_visible_to_overrides", "has_sub_assignments", "due_at"]
            } else {
                &["parent_assignment_id"]
            };
            sync_parent_dates(pool, parent_id, unlock_at, lock_at, lead, now).await?;
        }
    }
    cp::finish_checkpoint_overrides_slm(call, course.id, root_account_id, parent_id, &changed_override_cps, now).await.map_err(Fallback::after_write)?;
    cdb::aggregate_checkpoint_parent(pool, parent_id).await?;
    store::prefer_assignment_availability_dates_on_discussion(pool, topic_id, unlock_at.is_some(), lock_at.is_some(), now).await?;
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if unlock_at != parent.unlock_at {
        mc_changed.push("unlock_at");
    }
    if lock_at != parent.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let mid =
            canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", topic_id)
                .await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "DiscussionTopic",
            topic_id,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::DiscussionTopic,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }
    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    Ok(res)
}

/// `Assignment#update_from_sub_assignment` (`saved_by: :sub_assignment`,
/// so the topic doesn't save).
async fn sync_parent_dates(
    pool: &canvas_db::PgPool,
    parent_id: i64,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    lead: &[&str],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    cdb::set_parent_availability(pool, parent_id, unlock_at, lock_at, now).await?;
    let attrs = av::load_attrs(pool, parent_id).await.map_err(crate::api::Fallback::after_write)?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, parent_id, &attrs.version_yaml(lead), now).await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, parent_id, now).await?;
    Ok(())
}

/// `params[key]` as a time in `Time.zone`, `None` for a blank or unparseable value.
fn date(p: Option<&Param>, zone: &crate::routes::calendar::tz::CalTz, now: NaiveDateTime) -> Option<NaiveDateTime> {
    match p {
        None | Some(Param::Null) => None,
        Some(v) => match v.text() {
            None | Some("") => None,
            Some(s) => parse_iso8601_utc(s).or_else(|| crate::time_parse::ar_cast(zone, s, now)),
        },
    }
}

fn int(p: Option<&Param>) -> Option<i64> {
    match p {
        None | Some(Param::Null) => None,
        Some(v) => v.text().and_then(|s| i64::try_from(crate::api::paginate::ruby_to_i128(s)).ok()),
    }
}

/// `prepare_checkpoints_dates` and the common service's `date_fields`:
/// one input per checkpoint, topic first.
async fn prepare_checkpoints_dates(
    call: &Call,
    pool: &canvas_db::PgPool,
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
    required: i32,
) -> Result<(Vec<CheckpointInput>, Vec<[bool; 3]>), Fallback> {
    let params = &call.params;
    let items: Vec<&Param> = match params.value("assignment_overrides") {
        None | Some(Param::Null) => vec![],
        Some(Param::List(l)) => l.iter().collect(),
        Some(other) => return Err(Fallback::no_method_on("each", other)),
    };
    // per checkpoint: its override dates, and a Course override's date (`everyone_date` prefers it)
    let mut overrides: [Vec<CheckpointOverride>; 2] = [vec![], vec![]];
    let mut course_dates: [Option<(Dates, [bool; 3])>; 2] = [None, None];
    let due_keys = ["reply_to_topic_due_at", "required_replies_due_at"];
    for item in items {
        let Param::Hash(h) = item else {
            return Err(Fallback::no_method_on("key?", item));
        };
        let has = |k: &str| h.contains_key(k);

        let present = |k: &str| h.get(k).is_some_and(|v| !matches!(v, Param::Null));
        let (set_type, set_id, student_ids) = if present("student_ids") {
            let ids = match h.get("student_ids") {
                Some(Param::List(l)) => l.iter().filter_map(|x| int(Some(x))).collect::<Vec<_>>(),
                Some(other) => return Err(Fallback::no_method_on("map", other)),
                None => vec![],
            };
            ("ADHOC", None, ids)
        } else if present("course_section_id") {
            ("CourseSection", int(h.get("course_section_id")), vec![])
        } else if present("group_id") {
            ("Group", int(h.get("group_id")), vec![])
        } else if present("course_id") {
            ("Course", None, vec![])
        } else {
            return Err(Fallback::raised(
                "Checkpoints::SetTypeRequiredError",
                "set_type is required, but was not provided".to_string(),
            ));
        };
        let unassign_item = h.get("unassign_item").is_some_and(super::param_to_bool);
        let unlock_at = date(h.get("unlock_at"), zone, now);
        let lock_at = date(h.get("lock_at"), zone, now);
        // an id names the parent override; each checkpoint's child is the one updated
        let children = match int(h.get("id")) {
            Some(pid) => {
                if cdb::override_dates(pool, pid).await?.is_none() {
                    return Err(Fallback::NOT_FOUND);
                }
                cdb::child_overrides_with_tags(pool, pid).await?
            }
            None => vec![],
        };
        let has_id = h.get("id").is_some_and(|v| !matches!(v, Param::Null));
        for (n, tag) in [REPLY_TO_TOPIC, REPLY_TO_ENTRY].into_iter().enumerate() {
            let due_at = date(h.get(due_keys[n]), zone, now);
            let id = children.iter().find(|(_, t)| t.as_deref() == Some(tag)).map(|(id, _)| *id);
            if has_id && id.is_none() {
                return Err(Fallback::raised(
                    "Checkpoints::OverrideNotFoundError",
                    "Checkpoints::OverrideNotFoundError".to_string(),
                ));
            }
            let absent = [!has(due_keys[n]), !has("unlock_at"), !has("lock_at")];
            if set_type == "Course" {
                course_dates[n].get_or_insert(((due_at, unlock_at, lock_at), [!absent[0], !absent[1], !absent[2]]));
            }
            overrides[n].push(CheckpointOverride {
                id,
                set_type,
                set_id,
                student_ids: student_ids.clone(),
                due_at,
                unlock_at,
                lock_at,
                unassign_item,
                absent,
            });
        }
    }
    let only_visible_param = !matches!(params.value("only_visible_to_overrides"), None | Some(Param::Null) | Some(Param::Bool(false)));
    let mut out = Vec::with_capacity(2);
    let mut present_out = Vec::with_capacity(2);
    for (n, tag) in [REPLY_TO_TOPIC, REPLY_TO_ENTRY].into_iter().enumerate() {
        let list = std::mem::take(&mut overrides[n]);
        let everyone: Option<(Dates, [bool; 3])> = if only_visible_param {
            None
        } else {
            let present = [params.has(due_keys[n]), params.has("unlock_at"), params.has("lock_at")];
            Some(((date(params.value(due_keys[n]), zone, now), date(params.value("unlock_at"), zone, now), date(params.value("lock_at"), zone, now)), present))
        };
        let only_visible = everyone.is_none() && !list.is_empty();
        let ((due_at, unlock_at, lock_at), dates_present) =
            course_dates[n].or(everyone).unwrap_or(((None, None, None), [true; 3]));
        out.push(CheckpointInput {
            tag,
            points_possible: None,
            due_at,
            unlock_at,
            lock_at,
            // the second call passes the topic's own count
            replies_required: required,
            only_visible,
            overrides: list,
        });
        present_out.push(dates_present);
    }
    Ok((out, present_out))
}
