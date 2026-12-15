//! `UserMerge#into` (`users#merge_into`) and `SplitUsers#split_users`
//! (`users#split`) for single-shard moves. Each split is its own transaction.

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_rows as db;
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};
use serde_json::{Value, json};

use crate::api::{Call, Fallback};
use crate::routes::auth::crypto::canvas_slug;

fn yaml_str(s: &str) -> String {
    yaml::encode(&Yaml::Str(s.to_string()))
}

fn yaml_opt(s: Option<&str>) -> String {
    match s {
        Some(v) => yaml::encode(&Yaml::Str(v.to_string())),
        None => yaml::encode(&Yaml::Nil),
    }
}

fn prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    match raw.filter(|r| !r.trim().is_empty()) {
        None => Ok(vec![]),
        Some(r) => match crate::api::raised::yaml(r)? {
            Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => Ok(h),
            _ => Ok(vec![]),
        },
    }
}

pub(super) async fn enqueue(call: &Call, job: PerformableMethod, max_attempts: i32) -> Result<(), Fallback> {
    enqueue_at(call.ctx.app.db.default_pool(), call.ctx.clock.now_naive(), job, max_attempts).await
}

pub(super) async fn enqueue_at(pool: &canvas_db::PgPool, now: chrono::NaiveDateTime, job: PerformableMethod, max_attempts: i32) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let opts = RubyOptions {
        max_attempts,
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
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
pub(crate) async fn refresh_root_ids(call: &Call, user: i64, changed: bool) -> Result<(), Fallback> {
    super::sync_new_roots(call, user, usize::from(changed)).await
}

pub(crate) fn root_ids_job(user: i64) -> PerformableMethod {
    PerformableMethod::on_record("User", user, "update_root_account_ids").sender(Sender::SelfObject)
}

fn recompute_job(user: i64) -> PerformableMethod {
    PerformableMethod::on_class("Enrollment", "recompute_due_dates_and_scores")
        .arg(RubyValue::Int(user))
        .sender(Sender::Other)
}

/// UserMerge stores participant ids under "conversation_ids". SplitUsers
/// looks them up by participant id, even if a conversation id differs.
async fn participant_moves(
    pool: &canvas_db::PgPool, items: &[(&str, Vec<i64>)], target: i64,
) -> Result<Option<Vec<db::ParticipantMove>>, Fallback> {
    let ids = items.iter().find(|(key, _)| *key == "conversation_ids").map_or(&[][..], |(_, ids)| ids.as_slice());
    Ok(db::participant_moves(pool, ids, target, crate::routes::inbox::private_hash_for).await?)
}

/// `UserMerge.from(from).into(target, merger: me)` then the `user_json`
/// `users#merge_into` renders.
pub(super) async fn merge(call: &Call, parts: &axum::http::request::Parts, me: i64, from_id: i64, target_id: i64, dest_account: i64) -> Result<Value, Fallback> {
    if from_id == target_id {
        return render(call, me, target_id, dest_account).await?.ok_or(Fallback::NOT_FOUND);
    }
    merge_users(call, parts, me, from_id, target_id, None).await?;
    // the target was read before the writes; only a concurrent delete misses it
    render(call, me, target_id, dest_account).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)
}

/// The merge itself, shared with CommunicationChannelsController#confirm.
/// Open-source User#associated_shards returns only Shard.default for
/// strong associations and [] otherwise. The shard middleware handles
/// foreign IDs before either merge or split, regardless of the number
/// of rows in switchman_shards.
pub(crate) async fn merge_users(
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
    let blocker = db::merge_blocker(pool, from_id, target_id).await?;
    let participants = participant_moves(pool, &id_items, target_id).await?;
    let (None, Some(participants)) = (&blocker, participants) else {
        tracing::info!(?blocker, "user merge needs additional model callbacks");
        return Err(Fallback("user merge dependent model callbacks"));
    };
    let has_avatar = |u: &db::MergeUserRow| {
        matches!(u.avatar_state.as_deref(), Some("submitted" | "approved" | "locked" | "reported" | "re_reported"))
    };
    let move_avatar = !has_avatar(&target) && has_avatar(&from);
    let move_lti = !target.lti_context_id.as_deref().is_some_and(|c| !c.is_empty())
        && !target.has_enrollment && !target.has_account_user
        && !id_items.iter().any(|(key, _)| *key == "user_past_lti_id_ids");
    let enrollments = if from.has_enrollment { Some(plan_enrollments(call, &from, target_id).await?) } else { None };

    // items, in order
    let source = if confirmation.is_some() { r#""cc_confirmation""# } else { "nil" };
    let mut items: Vec<(i64, &str, String)> = vec![(target_id, "logs", yaml_str(&format!("{{merger_id: {me}, source: {source}}}")))];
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
    let gained = db::perform_merge(
        pool,
        &db::MergeWrite {
            participants,
            confirmation,
            from: &from,
            target: &target,
            items,
            inferred_name,
            target_preferences,
            move_avatar,
            move_lti: move_lti.then(|| (canvas_slug(None, 40), canvas_db::submissions_grading::generate_uuid_v4())),
            enrollments,
            now,
        },
    )
    .await?;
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

/// `move_enrollments`, planned before any write. A conflict the source's row
/// wins hands the target's row the keeper's state, and
/// `EnrollmentState.force_recalculation` recomputes it (inline, as Rails'
/// `delay_if_production` runs it outside production).
async fn plan_enrollments(
    call: &Call,
    from: &db::MergeUserRow,
    target: i64,
) -> Result<canvas_db::users_merge_enrollments::Plan, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut plan = canvas_db::users_merge_enrollments::plan(pool, from, target).await?.map_err(Fallback)?;
    for c in plan.conflicts.iter_mut().filter(|c| c.keeper.user_id == from.id) {
        c.recalc = Some(enrollment_state(call, c.other.course_id, c.other.id, &c.keeper.workflow_state).await?);
    }
    Ok(plan)
}

async fn enrollment_state(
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

/// `user_json(into_user, @current_user, session, %w[locale], destination_account)`.
async fn render(call: &Call, me: i64, target_id: i64, dest_account: i64) -> Result<Option<Value>, Fallback> {
    super::profile_api::user_json_value_by_id(call, me, target_id, dest_account, &["locale".to_string()]).await
}

/// `SplitUsers.split_db_users(user)` for one merge of logins and channels,
/// then the `user_json` list `users#split` renders.
pub(super) async fn split(call: &Call, uid: i64) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let days = canvas_db::settings::get(pool, "user_merge_to_split_time").await?.and_then(|s| s.parse::<i64>().ok()).unwrap_or(180);
    let datas = db::splitable_merge_data(pool, uid, now - chrono::Duration::days(days)).await?;
    // UserMergeData.active.splitable.order(created_at: :desc).uniq(&:from_user_id).
    // Check every record type before the first commit. A later failure must
    // leave earlier splits intact without replaying them through Rails.
    let mut seen = std::collections::HashSet::new();
    let mut plans = Vec::new();
    for md in datas {
        if !seen.insert(md.from_user_id) {
            continue;
        }
        let items = db::merge_items(pool, md.id).await?;
        let records = db::merge_records(pool, md.id).await?;
        let changes = canvas_db::users_merge_enrollments::changed_states(pool, md.id).await?;
        let mut id_items = Vec::new();
        for (_, ty, data) in &items {
            if let Some(&(key, _, _)) = db::ID_ITEMS.iter().find(|(item, _, _)| *item == ty.as_str()) {
                // UserMerge records conversation_messages_ids (plural).
                // SplitUsers looks for conversation_message_ids (singular).
                if key == "conversation_messages_ids" {
                    continue;
                }
                if let Some(raw) = data {
                    let values = crate::api::raised::yaml(raw)?;
                    let ids = values.as_array().unwrap_or_default().iter().filter_map(Yaml::as_i64).collect();
                    id_items.push((key, ids));
                }
            }
        }
        let participants = participant_moves(pool, &id_items, md.from_user_id).await?;
        if participants.is_none() || records.iter().any(|(t, _, _, _)| !matches!(t.as_str(), "CommunicationChannel" | "Pseudonym" | "AccountUser" | "Enrollment" | "UserObservationLink" | "UserObserver"))
            || (!changes.is_empty() && (canvas_db::users_merge_enrollments::blocker(pool, uid, md.from_user_id).await?.is_some()
                || canvas_db::users_merge_enrollments::blocker(pool, md.from_user_id, uid).await?.is_some()))
            || canvas_db::users_merge_enrollments::split_needs_callbacks(pool, md.id, uid, md.from_user_id).await?
        {
            return Err(Fallback("users#split dependent model callbacks"));
        }
        let mut states = Vec::with_capacity(changes.len());
        for (course, id, workflow) in changes {
            let state = enrollment_state(call, course, id, &workflow).await?;
            states.push((workflow, state));
        }
        plans.push((md, items, id_items, states, participants.unwrap_or_default()));
    }
    let mut ids = Vec::new();
    for (md, items, id_items, states, participants) in plans {
        let restored = md.from_user_id;
        let result = split_one(call, uid, md, items, id_items, states, participants).await;
        if ids.is_empty() {
            result?;
        } else {
            result.map_err(Fallback::after_write)?;
        }
        ids.retain(|id| *id != uid);
        ids.splice(0..0, [restored, uid]);
    }
    // `users.sort_by(&:short_name).map { |u| user_json(u, @current_user, session) }`
    let mut out = Vec::new();
    for id in ids {
        let u = db::user_basics(pool, id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let short = u.short_name.clone().or(u.name.clone()).unwrap_or_default();
        out.push((
            short.clone(),
            json!({
                "id": id,
                "name": u.name,
                "created_at": super::model_json::ts(u.created_at),
                "sortable_name": u.sortable_name,
                "short_name": short,
            }),
        ));
    }
    // string keys: Ruby's sort is stable here (`core::ruby_sort`), as is this
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(out.into_iter().map(|(_, v)| v).collect()))
}

async fn split_one(
    call: &Call,
    uid: i64,
    md: db::MergeDataRow,
    items: Vec<(i64, String, Option<String>)>,
    id_items: Vec<(&'static str, Vec<i64>)>,
    enrollment_states: Vec<(String, canvas_db::users_merge_enrollments::Recalc)>,
    participants: Vec<db::ParticipantMove>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let restored = md.from_user_id;
    let mut duplicate_channels = Vec::new();
    for (id, other, state, record) in db::split_channel_conflicts(pool, md.id, uid, restored).await? {
        if !matches!(state.as_str(), "retired" | "unconfirmed") {
            return Err(Fallback::raised(
                "SplitUsers::UnsafeSplitError",
                format!("Unsafe to decide automatically which CC to delete (for now): ( {id} , {other} ) from merge record {record}"),
            ));
        }
        duplicate_channels.push(other);
    }
    let item = |user_is_source: bool, ty: &str| {
        items
            .iter()
            .find(|(u, t, _)| t == ty && ((*u == uid) == user_is_source))
            .and_then(|(_, _, v)| v.clone())
    };
    let decode_str = |raw: Option<String>| -> Result<Option<String>, Fallback> {
        match raw {
            None => Ok(None),
            Some(r) => match crate::api::raised::yaml(&r)? {
                Yaml::Str(s) => Ok(Some(s)),
                Yaml::Nil => Ok(None),
                other => crate::api::raised::yaml_key(&other).map(Some),
            },
        }
    };
    let source = db::merge_user(pool, uid).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    db::merge_user(pool, restored).await?.ok_or(Fallback::NOT_FOUND)?;

    // `restore_source_user`: its name and its own `accepted_terms`
    let source_name = decode_str(item(true, "user_name"))?;
    let accepted = match item(true, "user_preferences") {
        None => Yaml::Nil,
        Some(raw) => prefs_hash(Some(&raw))?
            .into_iter()
            .find(|(k, _)| matches!(k, Yaml::Symbol(s) if s == "accepted_terms"))
            .map(|(_, v)| v)
            .unwrap_or(Yaml::Nil),
    };
    let current = prefs_hash(source.preferences.as_deref())?;
    let mut prefs = current.clone();
    let key = Yaml::Symbol("accepted_terms".into());
    match prefs.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = accepted,
        None => prefs.push((key.clone(), accepted)),
    }
    if prefs == vec![(key, Yaml::Nil)] {
        prefs = vec![];
    }
    let source_preferences = (prefs != current).then(|| Some(yaml::encode(&Yaml::Hash(prefs))));
    let source_name = if source_name.as_deref() == Some("User") {
        super::user_save::before_save_with_name(pool, uid, source_name.as_deref()).await?.and_then(|u| u.name)
    } else {
        source_name
    }.filter(|n| Some(n) != source.name.as_ref());

    // `restore_users`
    let restored_name = match decode_str(item(false, "user_name"))? {
        Some(n) => n,
        None => db::split_first_login(pool, md.id).await?.unwrap_or_else(|| "restored user".into()),
    };
    let restored_prefs = item(false, "user_preferences");
    let lti = match (decode_str(item(true, "lti_id"))?, decode_str(item(true, "uuid"))?) {
        (Some(l), Some(u)) => Some((l, u, source.lti_id.clone(), source.uuid.clone(), source.lti_context_id.clone())),
        _ => None,
    };
    let gained = db::perform_split(
        pool,
        &db::SplitWrite {
            participants,
            enrollment_states,
            md: md.id,
            duplicate_channels,
            id_items,
            source: uid,
            restored,
            source_name: source_name.as_deref(),
            source_preferences,
            restored_name: &restored_name,
            restored_preferences: restored_prefs.as_deref(),
            lti,
            now,
        },
    )
    .await?;
    // Moving pseudonyms restores their account associations before
    // SplitUsers calls recompute_due_dates.
    super::sync_new_roots(call, restored, gained).await?;
    enqueue(call, recompute_job(uid), 1).await.map_err(Fallback::after_write)?;
    enqueue(call, recompute_job(restored), 1).await.map_err(Fallback::after_write)
}
