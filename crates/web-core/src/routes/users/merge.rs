//! The part of `routes::users::merge` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/merge.rs.

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_rows as db;
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};

use crate::api::{Call, Fallback};
use crate::routes::auth::crypto::canvas_slug;

pub fn yaml_str(s: &str) -> String {
    yaml::encode(&Yaml::Str(s.to_string()))
}

pub fn yaml_opt(s: Option<&str>) -> String {
    match s {
        Some(v) => yaml::encode(&Yaml::Str(v.to_string())),
        None => yaml::encode(&Yaml::Nil),
    }
}

pub fn prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    match raw.filter(|r| !r.trim().is_empty()) {
        None => Ok(vec![]),
        Some(r) => match crate::api::raised::yaml(r)? {
            Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => Ok(h),
            _ => Ok(vec![]),
        },
    }
}

pub async fn enqueue(call: &Call, job: PerformableMethod, max_attempts: i32) -> Result<(), Fallback> {
    enqueue_at(call.ctx.app.db.default_pool(), call.ctx.clock.now_naive(), job, max_attempts).await
}

pub async fn enqueue_at(pool: &canvas_db::PgPool, now: chrono::NaiveDateTime, job: PerformableMethod, max_attempts: i32) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    enqueue_on_shard(pool, now, job, max_attempts, default_shard_id).await
}

pub async fn enqueue_on_shard(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    job: PerformableMethod,
    max_attempts: i32,
    shard: i64,
) -> Result<(), Fallback> {
    let opts = RubyOptions {
        max_attempts,
        shard_id: canvas_jobs::ruby::shard_id_from_default(shard),
        ..RubyOptions::default()
    };
    let mut conn = canvas_db::shards::job_transaction(pool).await.map_err(Fallback::after_write)?;
    canvas_jobs::ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    conn.commit().await.map_err(Fallback::after_write)?;
    Ok(())
}

/// UserAccountAssociation's after_commit callback for a changed root.
pub async fn refresh_root_ids(call: &Call, user: i64, changed: bool) -> Result<(), Fallback> {
    super::sync_new_roots(call, user, usize::from(changed)).await
}

pub fn root_ids_job(user: i64) -> PerformableMethod {
    PerformableMethod::on_record("User", user, "update_root_account_ids").sender(Sender::SelfObject)
}

pub fn recompute_job(user: i64) -> PerformableMethod {
    PerformableMethod::on_class("Enrollment", "recompute_due_dates_and_scores")
        .arg(RubyValue::Int(user))
        .sender(Sender::Other)
}

/// UserMerge stores participant ids under "conversation_ids". SplitUsers
/// looks them up by participant id, even if a conversation id differs.
pub fn participant_moves(items: &[(&str, Vec<i64>)]) -> Vec<db::ParticipantMove> {
    let ids = items.iter().find(|(key, _)| *key == "conversation_ids").map_or(&[][..], |(_, ids)| ids.as_slice());
    db::participant_moves(ids, crate::routes::inbox::private_hash_for)
}

/// The merge itself, shared with CommunicationChannelsController#confirm.
/// Open-source User#associated_shards returns only Shard.default for
/// strong associations and [] otherwise. The shard middleware handles
/// foreign IDs before either merge or split, regardless of the number
/// of rows in switchman_shards.
pub async fn merge_users(
    call: &Call,
    parts: &axum::http::request::Parts,
    me: i64,
    from_id: i64,
    target_id: i64,
    confirmation: Option<&canvas_db::registration_rows::MergeConfirmation>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let from = db::merge_user(pool, from_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let target = db::merge_user(pool, target_id).await?.ok_or(Fallback::NOT_FOUND)?;
    for u in [&from, &target] {
        if prefs_hash(u.preferences.as_deref())?.iter().any(|(k, v)| {
            matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "fake_student")
                && !matches!(v, Yaml::Nil | Yaml::Bool(false))
        }) {
            // UserMerge captures the failed merge, then re-raises for
            // rescue_action_in_api to record its own error report.
            let message = "cannot merge a test student";
            crate::api::error_report::capture(
                &call.ctx, parts, "RuntimeError", message,
                vec![
                    (Yaml::Str("type".into()), Yaml::Symbol("user_merge".into())),
                    (Yaml::Str("merge_data_id".into()), Yaml::Nil),
                    (Yaml::Str("from_user_id".into()), Yaml::Int(from_id)),
                    (Yaml::Str("target_user_id".into()), Yaml::Int(target_id)),
                ],
                None,
            ).await?;
            return Err(Fallback::after_write(crate::after_write::RubyError {
                class: "RuntimeError", message: message.into(),
            }));
        }
    }
    let id_items = db::merge_id_items(pool, from_id).await?;
    let participants = participant_moves(&id_items);
    let has_avatar = |u: &db::MergeUserRow| {
        matches!(u.avatar_state.as_deref(), Some("submitted" | "approved" | "locked" | "reported" | "re_reported"))
    };
    let move_avatar = !has_avatar(&target) && has_avatar(&from);
    let move_lti = !target.lti_context_id.as_deref().is_some_and(|c| !c.is_empty())
        && !target.has_enrollment && !target.has_account_user
        && !id_items.iter().any(|(key, _)| *key == "user_past_lti_id_ids");
    let enrollments = plan_enrollments(call, &from, target_id).await?;
    let mut override_students = Vec::new();
    let mut empty = Vec::new();
    for conflict in &enrollments.conflicts {
        let row = if conflict.keeper.id == conflict.source_id { &conflict.keeper } else { &conflict.other };
        if row.workflow_state == "deleted" { continue; }
        use canvas_db::enrollments_store as es;
        if !es::other_active_enrollment_exists(pool, row.course_id, row.user_id, row.id).await? {
            for (id, ov, state) in es::course_override_students_for_user(pool, row.course_id, row.user_id).await? {
                if state == "deleted" { continue; }
                if let Some(assignment) = es::adhoc_override_left_empty(pool, ov, row.user_id).await? {
                    empty.push((ov, assignment));
                }
                override_students.push(id);
            }
        }
    }

    // items, in order
    let source = if confirmation.is_some() { r#""cc_confirmation""# } else { "nil" };
    let rel_me = canvas_db::shards::relative_id_for_parent(pool, me, target_id).await?;
    let mut items: Vec<(i64, &str, String)> = vec![(target_id, "logs", yaml_str(&format!("{{merger_id: {rel_me}, source: {source}}}")))];
    if move_avatar {
        for (attr, value) in [
            ("avatar_image_source", &from.avatar_image_source),
            ("avatar_image_url", &from.avatar_image_url),
        ] {
            if let Some(v) = value {
                items.push((from_id, attr, yaml_str(v)));
            }
        }
        if let Some(date) = from.avatar_image_updated_at {
            items.push((from_id, "avatar_image_updated_at", yaml::encode_ruby(&canvas_jobs::ruby::naive_utc_to_time_with_zone(date))));
        }
        items.push((from_id, "avatar_state", yaml_opt(from.avatar_state.as_deref())));
    }
    items.push((from_id, "user_name", yaml_opt(from.name.as_deref())));
    items.push((target_id, "user_name", yaml_opt(target.name.as_deref())));
    let prefs_item = |raw: &Option<String>| match raw.as_deref().filter(|r| !r.trim().is_empty()) {
        Some(r) => r.to_string(),
        None => yaml::encode(&Yaml::Hash(vec![])),
    };
    items.push((from_id, "user_preferences", prefs_item(&from.preferences)));
    items.push((target_id, "user_preferences", prefs_item(&target.preferences)));
    for (key, ids) in id_items {
        let data = Yaml::Array(ids.into_iter().map(Yaml::Int).collect());
        items.push((from_id, key, yaml::encode(&data)));
    }
    if move_lti {
        items.push((target_id, "lti_id", yaml_opt(target.lti_id.as_deref())));
        items.push((target_id, "uuid", yaml_opt(target.uuid.as_deref())));
    }

    // `target_user.preferences.merge(from_user.preferences)`
    let from_prefs = prefs_hash(from.preferences.as_deref())?;
    let mut merged = prefs_hash(target.preferences.as_deref())?;
    let before = merged.clone();
    for (k, v) in from_prefs {
        match merged.iter_mut().find(|(mk, _)| *mk == k) {
            Some(slot) => slot.1 = v,
            None => merged.push((k, v)),
        }
    }
    let target_preferences = (merged != before || target.preferences.is_none()).then(|| yaml::encode(&Yaml::Hash(merged)));

    // User#infer_defaults runs on the destination save. Preserve the
    // original name in the merge data above for a subsequent split.
    let inferred_name = if matches!(target.name.as_deref(), None | Some("User")) {
        super::user_save::before_save(pool, target_id).await?.and_then(|row| row.name.zip(row.sortable_name))
    } else {
        None
    };
    let cached = load_shared_threads(pool, &participants, target_id).await?;
    let (gained, changed) = db::perform_merge(
        pool,
        &db::MergeWrite {
            merger: me,
            request_id: &call.ctx.request_id(),
            participants,
            confirmation,
            from: &from,
            target: &target,
            items,
            inferred_name,
            target_preferences,
            move_avatar,
            move_lti: move_lti.then(|| (canvas_slug(None, 40), canvas_db::submissions_grading::generate_uuid_v4())),
            enrollments: Some(enrollments),
            override_students,
            now,
        },
    )
    .await?;
    refresh_conversations(call, me, changed, cached).await.map_err(Fallback::after_write)?;
    if !empty.is_empty() {
        use crate::routes::assignments::overrides::{destroy_override_rows, RELOADED_DESTROY_LEAD};
        let zone = crate::time_parse::request_zone(&call.ctx).await.map_err(Fallback::after_write)?;
        for (ov, assignment) in empty {
            destroy_override_rows(pool, ov, assignment, &RELOADED_DESTROY_LEAD, &zone, now).await.map_err(Fallback::after_write)?;
        }
    }
    remove_remaining_memberships(pool, from_id, now).await.map_err(Fallback::after_write)?;
    enqueue(call, recompute_job(target_id), 1).await?;
    enqueue(
        call,
        PerformableMethod::on_class("Attachment", "migrate_attachments")
            .args(vec![RubyValue::ActiveRecord { class: "User".into(), id: from_id }, RubyValue::ActiveRecord { class: "User".into(), id: target_id }])
            .sender(Sender::Other),
        1,
    )
    .await?;
    super::sync_new_roots(call, target_id, gained).await?;
    enqueue(call, root_ids_job(target_id), 5).await?;
    Ok(())
}

/// The delete callback uses the already loaded conversation and user
/// list, but reads the participant count and message links after deletion.
pub struct SharedThread {
    conversation: canvas_db::inbox_store::ConversationRow,
    users: Vec<canvas_db::inbox_store::ParticipantUserRow>,
}

pub async fn load_shared_threads(pool: &canvas_db::PgPool, moves: &[db::ParticipantMove], target: i64) -> Result<Vec<SharedThread>, Fallback> {
    use canvas_db::inbox_store as store;
    let ids = db::duplicate_threads(pool, moves, target).await?;
    let mut users = std::collections::HashMap::<_, Vec<_>>::new();
    for user in store::preload_participants(pool, &ids).await? {
        users.entry(user.conversation_id).or_default().push(user);
    }
    Ok(store::find_conversations(pool, &ids).await?.into_iter().map(|conversation| SharedThread {
        users: users.remove(&conversation.id).unwrap_or_default(), conversation,
    }).collect())
}

pub async fn refresh_conversations(call: &Call, me: i64, ids: Vec<i64>, cached: Vec<SharedThread>) -> Result<(), Fallback> {
    use crate::routes::inbox::stream_items;
    if ids.is_empty() { return Ok(()); }
    let pool = call.ctx.app.db.default_pool();
    let zone = stream_items::request_zone(pool, me, call.ctx.domain_root_account.id).await?;
    let now = call.ctx.clock.now_naive();
    for id in ids {
        if let Some(thread) = cached.iter().find(|t| t.conversation.id == id) {
            let count = canvas_db::inbox_store::conversation_participant_user_ids(pool, id).await?.len();
            stream_items::regenerate_loaded(pool, &thread.conversation, &thread.users, count, &zone, now).await?;
        } else {
            stream_items::regenerate(pool, id, &zone, now).await?;
        }
    }
    Ok(())
}

/// `move_enrollments`, planned before any write. A conflict the source's row
/// wins hands the target's row the keeper's state, and
/// `EnrollmentState.force_recalculation` recomputes it (inline, as Rails'
/// `delay_if_production` runs it outside production).
pub async fn plan_enrollments(
    call: &Call,
    from: &db::MergeUserRow,
    target: i64,
) -> Result<canvas_db::users_merge_enrollments::Plan, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut plan = canvas_db::users_merge_enrollments::plan(pool, from, target).await?;
    for c in plan.conflicts.iter_mut().filter(|c| c.keeper.id == c.source_id) {
        c.recalc = Some(enrollment_state(call, c.other.course_id, c.other.id, &c.keeper.workflow_state).await?);
    }
    Ok(plan)
}

pub async fn enrollment_state(
    call: &Call, course_id: i64, id: i64, workflow: &str,
) -> Result<canvas_db::users_merge_enrollments::Recalc, Fallback> {
    use canvas_db::enrollments_store as es;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let e = es::enrollment_for_restore(pool, course_id, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let course = es::course_by_id(pool, e.course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let sec = es::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let term = es::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = es::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let (state, started_at, valid_until) = crate::routes::enrollments::api::compute_enrollment_state(
        workflow,
        &e.kind,
        e.start_at,
        e.end_at,
        &course,
        &sec,
        term.as_ref(),
        &overrides,
        now,
    );
    Ok(canvas_db::users_merge_enrollments::Recalc {
        enrollment_id: e.id,
        root_account_id: e.root_account_id,
        restricted: super::restricted_access(&course, &state, &e.kind),
        state,
        started_at,
        valid_until,
    })
}

/// A uniqueness violation rolls back the whole group membership update.
/// User#destroy then removes every membership still owned by the source.
pub async fn remove_remaining_memberships(pool: &canvas_db::PgPool, user: i64, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
    use canvas_db::{groups_collab_store as groups, users_destroy_rows as ddb};
    for (id, group_id) in ddb::active_memberships(pool, user).await? {
        let group = groups::find_group(pool, group_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let membership = groups::find_group_membership(pool, group_id, id).await?.ok_or(Fallback::NOT_FOUND)?;
        crate::routes::groups_collab::remove_membership(pool, &group, &membership, now).await?;
    }
    Ok(())
}
