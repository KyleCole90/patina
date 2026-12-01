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
use super::{CwPerm, parse_iso8601_utc};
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
        return Err(Fallback("learning_object_dates checkpoints flag disabled"));
    }
    let cmeta = store::course_write_meta(pool, course.id).await?;
    if cmeta.time_zone.as_deref().is_some_and(|tz| tz != "UTC") {
        return Err(Fallback("learning_object_dates update assignment time zone"));
    }
    if store::course_is_blueprint_child(pool, course.id).await?
        || store::is_master_course_child_content(pool, "DiscussionTopic", topic_id).await?
    {
        return Err(Fallback("learning_object_dates update assignment blueprint"));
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

    let inputs = prepare_checkpoints_dates(call, pool, required).await?;
    let diff_tags = crate::routes::groups_collab::account_allows_diff_tags(call, course.account_id).await?;
    cp::check_lod_checkpoint_overrides(pool, course.id, parent_id, effective_gc, diff_tags, &inputs).await?;
    // the reply_to_entry save's `sync_with_parent` (the first is `saved_by: :transaction`)
    let entry_was = cdb::checkpoint_pair(pool, parent_id, REPLY_TO_ENTRY).await?.ok_or(Fallback("checkpoint update creates a checkpoint"))?;
    // a parent save would save the topic too (`update_submittable`)
    if inputs.first().is_some_and(|i| parent.only_visible_to_overrides != i.only_visible) {
        return Err(Fallback("learning_object_dates checkpoint parent visibility change"));
    }
    let (_, sub_was, due_was, _, _) = cdb::parent_checkpoint_fields(pool, parent_id).await?;
    if !sub_was || due_was.is_some() {
        return Err(Fallback("learning_object_dates checkpoint parent state"));
    }

    let root_account_id = course.root_account_id;
    for input in &inputs {
        cp::update_discussion_checkpoint(call, course.id, root_account_id, parent_id, topic_id, required, input, now).await?;
    }
    let (mut unlock_at, mut lock_at) = (parent.unlock_at, parent.lock_at);
    if let Some(entry) = inputs.iter().find(|i| i.tag == REPLY_TO_ENTRY) {
        let secs = |t: Option<NaiveDateTime>| t.map(|t| t.and_utc().timestamp());
        let unlock_changed = secs(entry_was.unlock_at) != secs(entry.unlock_at);
        let lock_changed = secs(entry_was.lock_at) != secs(entry.lock_at);
        if unlock_changed {
            unlock_at = entry.unlock_at;
        }
        if lock_changed {
            lock_at = entry.lock_at;
        }
        if unlock_changed || lock_changed {
            // the parent was read through the checkpoint's `parent_assignment`
            sync_parent_dates(pool, parent_id, unlock_at, lock_at, now).await?;
        }
    }
    cdb::aggregate_checkpoint_parent(pool, parent_id).await?;
    store::prefer_assignment_availability_dates_on_discussion(pool, topic_id, unlock_at.is_some(), lock_at.is_some(), now).await?;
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
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    cdb::set_parent_availability(pool, parent_id, unlock_at, lock_at, now).await?;
    let attrs = av::load_attrs(pool, parent_id).await.map_err(|_| Fallback("checkpoint parent version yaml"))?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, parent_id, &attrs.version_yaml(&["parent_assignment_id"]), now).await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, parent_id, now).await?;
    Ok(())
}

/// `params[key]` as a time, `None` for a blank; `Err` for one Rails would
/// read differently.
fn date(p: Option<&Param>) -> Result<Option<NaiveDateTime>, Fallback> {
    match p {
        None | Some(Param::Null) => Ok(None),
        Some(v) => match v.text() {
            None | Some("") => Ok(None),
            Some(s) => parse_iso8601_utc(s).map(Some).ok_or(Fallback("date_details invalid date")),
        },
    }
}

fn int(p: Option<&Param>) -> Result<Option<i64>, Fallback> {
    match p {
        None | Some(Param::Null) => Ok(None),
        Some(v) => v.text().and_then(|s| s.parse().ok()).map(Some).ok_or(Fallback("learning_object_dates checkpoint id")),
    }
}

/// `prepare_checkpoints_dates` and the common service's `date_fields`:
/// one input per checkpoint, topic first.
async fn prepare_checkpoints_dates(
    call: &Call,
    pool: &canvas_db::PgPool,
    required: i32,
) -> Result<Vec<CheckpointInput>, Fallback> {
    let params = &call.params;
    let items: Vec<&Param> = match params.value("assignment_overrides") {
        None | Some(Param::Null) => vec![],
        Some(Param::List(l)) => l.iter().collect(),
        Some(_) => return Err(Fallback("learning_object_dates checkpoint overrides shape")),
    };
    // per checkpoint: its override dates, and a Course override's date (`everyone_date` prefers it)
    let mut overrides: [Vec<CheckpointOverride>; 2] = [vec![], vec![]];
    let mut course_dates: [Option<Dates>; 2] = [None, None];
    let due_keys = ["reply_to_topic_due_at", "required_replies_due_at"];
    for item in items {
        let Param::Hash(h) = item else {
            return Err(Fallback("learning_object_dates checkpoint overrides shape"));
        };
        let has = |k: &str| h.contains_key(k);

        let present = |k: &str| h.get(k).is_some_and(|v| !matches!(v, Param::Null));
        let (set_type, set_id, student_ids) = if present("student_ids") {
            let ids = match h.get("student_ids") {
                Some(Param::List(l)) => l.iter().map(|x| int(Some(x))?.ok_or(Fallback("learning_object_dates checkpoint id"))).collect::<Result<Vec<_>, _>>()?,
                _ => return Err(Fallback("learning_object_dates checkpoint overrides shape")),
            };
            ("ADHOC", None, ids)
        } else if present("course_section_id") {
            ("CourseSection", int(h.get("course_section_id"))?, vec![])
        } else if present("group_id") {
            ("Group", int(h.get("group_id"))?, vec![])
        } else if present("course_id") {
            ("Course", None, vec![])
        } else {
            return Err(Fallback("learning_object_dates checkpoint override set type"));
        };
        let unassign_item = match h.get("unassign_item") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => false,
            Some(Param::Bool(true)) => true,
            Some(_) => return Err(Fallback("learning_object_dates checkpoint unassign_item")),
        };
        let unlock_at = date(h.get("unlock_at"))?;
        let lock_at = date(h.get("lock_at"))?;
        // an id names the parent override; each checkpoint's child is the one updated
        let children = match int(h.get("id"))? {
            Some(pid) => {
                if cdb::override_dates(pool, pid).await?.is_none() {
                    return Err(Fallback("learning_object_dates checkpoint override not found"));
                }
                cdb::child_overrides_with_tags(pool, pid).await?
            }
            None => vec![],
        };
        let has_id = h.get("id").is_some_and(|v| !matches!(v, Param::Null));
        for (n, tag) in [REPLY_TO_TOPIC, REPLY_TO_ENTRY].into_iter().enumerate() {
            let due_at = date(h.get(due_keys[n]))?;
            let id = children.iter().find(|(_, t)| t.as_deref() == Some(tag)).map(|(id, _)| *id);
            if has_id && id.is_none() {
                return Err(Fallback("learning_object_dates checkpoint override child"));
            }
            let absent = [!has(due_keys[n]), !has("unlock_at"), !has("lock_at")];
            if set_type == "Course" {
                // `everyone_date` slices only the given dates; the rest inherit
                if absent.contains(&true) {
                    return Err(Fallback("learning_object_dates checkpoint partial course dates"));
                }
                course_dates[n].get_or_insert((due_at, unlock_at, lock_at));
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
    for (n, tag) in [REPLY_TO_TOPIC, REPLY_TO_ENTRY].into_iter().enumerate() {
        let list = std::mem::take(&mut overrides[n]);
        let everyone: Option<Dates> = if only_visible_param {
            None
        } else {
            // a key the request leaves out keeps the inherited (or current) value
            if !params.has("unlock_at") || !params.has("lock_at") || !params.has(due_keys[n]) {
                return Err(Fallback("learning_object_dates checkpoint partial everyone dates"));
            }
            Some((date(params.value(due_keys[n]))?, date(params.value("unlock_at"))?, date(params.value("lock_at"))?))
        };
        let only_visible = everyone.is_none() && !list.is_empty();
        let (due_at, unlock_at, lock_at) = course_dates[n].or(everyone).unwrap_or((None, None, None));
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
    }
    Ok(out)
}
