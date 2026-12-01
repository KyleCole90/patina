//! `UserMerge#into` (`users#merge_into`) and `SplitUsers#split_users`
//! (`users#split`) for users whose data is only logins and communication
//! channels in one shard. Anything else UserMerge would move, a channel both
//! users have, avatars, and LTI ids that can't move stay in Rails.

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_rows as db;
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender};
use serde_json::{Value, json};

use crate::api::{Call, Fallback};
use crate::routes::auth::crypto::canvas_slug;

fn yaml_str(s: &str) -> String {
    yaml::encode(&Yaml::Str(s.to_string()))
}

fn prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    match raw.filter(|r| !r.trim().is_empty()) {
        None => Ok(vec![]),
        Some(r) => match yaml::decode(r).map_err(|_| Fallback("user merge preferences yaml"))? {
            Yaml::Hash(h) => Ok(h),
            Yaml::Nil => Ok(vec![]),
            _ => Err(Fallback("user merge non-hash preferences")),
        },
    }
}

async fn enqueue(call: &Call, job: PerformableMethod, max_attempts: i32) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let opts = RubyOptions {
        max_attempts,
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, call.ctx.clock.now_naive())
        .await
        .map_err(|_| Fallback("user merge job"))?;
    Ok(())
}

fn root_ids_job(user: i64) -> PerformableMethod {
    PerformableMethod::on_record("User", user, "update_root_account_ids").sender(Sender::SelfObject)
}

fn recompute_job(user: i64) -> PerformableMethod {
    PerformableMethod::on_class("Enrollment", "recompute_due_dates_and_scores")
        .arg(RubyValue::Int(user))
        .sender(Sender::Other)
}

/// `UserMerge.from(from).into(target, merger: me)` then the `user_json`
/// `users#merge_into` renders.
pub(super) async fn merge(call: &Call, me: i64, from_id: i64, target_id: i64, dest_account: i64) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    if from_id == target_id {
        return render(call, me, target_id, dest_account).await;
    }
    let from = db::merge_user(pool, from_id).await?.ok_or(Fallback("user merge from user"))?;
    let target = db::merge_user(pool, target_id).await?.ok_or(Fallback("user merge target user"))?;
    if db::any_switchman_shard(pool).await? {
        return Err(Fallback("user merge across shards"));
    }
    for u in [&from, &target] {
        if prefs_hash(u.preferences.as_deref())?.iter().any(|(k, _)| matches!(k, Yaml::Symbol(s) if s == "fake_student")) {
            return Err(Fallback("user merge test student"));
        }
    }
    if from.workflow_state == "deleted" {
        return Err(Fallback("user merge deleted user"));
    }
    if let Some(table) = db::merge_blocker(pool, from_id).await? {
        let _ = table;
        return Err(Fallback("user merge data beyond logins and channels"));
    }
    let avatar_none = |s: &Option<String>| s.as_deref().is_none_or(|s| s == "none");
    if avatar_none(&target.avatar_state) && !avatar_none(&from.avatar_state) {
        return Err(Fallback("user merge avatar"));
    }
    if db::merge_channel_conflict(pool, from_id, target_id).await? {
        return Err(Fallback("user merge shared channel"));
    }
    // `can_move_lti_ids?` (the source's past LTI ids are a blocker above);
    // otherwise `populate_past_lti_ids`
    let move_lti =
        !(target.lti_context_id.as_deref().is_some_and(|c| !c.is_empty()) || target.has_enrollment || target.has_account_user);
    let enrollments = if from.has_enrollment { Some(plan_enrollments(call, &from, target_id, now).await?) } else { None };

    // items, in order
    let mut items: Vec<(i64, &str, String)> = vec![(target_id, "logs", yaml_str(&format!("{{merger_id: {me}, source: nil}}")))];
    items.push((from_id, "user_name", yaml_str(from.name.as_deref().ok_or(Fallback("user merge unnamed user"))?)));
    items.push((target_id, "user_name", yaml_str(target.name.as_deref().ok_or(Fallback("user merge unnamed user"))?)));
    let prefs_item = |raw: &Option<String>| match raw.as_deref().filter(|r| !r.trim().is_empty()) {
        Some(r) => r.to_string(),
        None => yaml::encode(&Yaml::Hash(vec![])),
    };
    items.push((from_id, "user_preferences", prefs_item(&from.preferences)));
    items.push((target_id, "user_preferences", prefs_item(&target.preferences)));
    if move_lti {
        items.push((target_id, "lti_id", yaml_str(target.lti_id.as_deref().ok_or(Fallback("user merge without lti_id"))?)));
        items.push((target_id, "uuid", yaml_str(target.uuid.as_deref().ok_or(Fallback("user merge without uuid"))?)));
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
    let target_preferences = (merged != before).then(|| yaml::encode(&Yaml::Hash(merged)));

    let gained = db::perform_merge(
        pool,
        &db::MergeWrite {
            from: &from,
            target: &target,
            items,
            target_preferences,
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
    for _ in 0..gained {
        enqueue(call, root_ids_job(target_id), 5).await?;
    }
    enqueue(call, root_ids_job(target_id), 5).await?;
    render(call, me, target_id, dest_account).await
}

/// `move_enrollments`, planned before any write. A conflict the source's row
/// wins hands the target's row the keeper's state, and
/// `EnrollmentState.force_recalculation` recomputes it (inline, as Rails'
/// `delay_if_production` runs it outside production); a recomputed state that
/// differs (and would touch the user) stays on Rails.
async fn plan_enrollments(
    call: &Call,
    from: &db::MergeUserRow,
    target: i64,
    now: chrono::NaiveDateTime,
) -> Result<canvas_db::users_merge_enrollments::Plan, Fallback> {
    use canvas_db::enrollments_store as es;
    let pool = call.ctx.app.db.default_pool();
    let (mut plan, recalc) = canvas_db::users_merge_enrollments::plan(pool, from, target).await?.map_err(Fallback)?;
    if let Some(row) = recalc {
        let e = es::enrollment_in_course(pool, row.course_id, row.id).await?.ok_or(Fallback("user merge enrollment row"))?;
        let course = es::course_by_id(pool, e.course_id).await?.ok_or(Fallback("user merge course row"))?;
        let sec = es::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback("user merge section row"))?;
        let term = es::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
        let overrides = es::term_overrides(pool, &[course.enrollment_term_id]).await?;
        let (state, started_at, valid_until) = crate::routes::enrollments::api::compute_enrollment_state(
            &e.workflow_state,
            &e.kind,
            e.start_at,
            e.end_at,
            &course,
            &sec,
            term.as_ref(),
            &overrides,
            now,
        );
        let current: Option<String> = canvas_db::users_merge_enrollments::current_state(pool, e.id).await?;
        if current.as_deref() != Some(state.as_str()) || state != "active" {
            return Err(Fallback("user merge enrollment state change"));
        }
        if let Some(c) = plan.conflict.as_mut() {
            c.recalc = Some(canvas_db::users_merge_enrollments::Recalc {
                enrollment_id: e.id,
                root_account_id: e.root_account_id,
                state,
                started_at,
                valid_until,
            });
        }
    }
    Ok(plan)
}

/// `user_json(into_user, @current_user, session, %w[locale], destination_account)`.
async fn render(call: &Call, me: i64, target_id: i64, dest_account: i64) -> Result<Value, Fallback> {
    super::profile_api::user_json_value_by_id(call, me, target_id, dest_account, &["locale".to_string()])
        .await?
        .ok_or(Fallback("user merge user"))
}

/// `SplitUsers.split_db_users(user)` for one merge of logins and channels,
/// then the `user_json` list `users#split` renders.
pub(super) async fn split(call: &Call, uid: i64) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let days = canvas_db::settings::get(pool, "user_merge_to_split_time").await?.and_then(|s| s.parse::<i64>().ok()).unwrap_or(180);
    let datas = db::splitable_merge_data(pool, uid, now - chrono::Duration::days(days)).await?;
    let [md] = datas.as_slice() else {
        return Err(Fallback("users#split several merges"));
    };
    if db::any_switchman_shard(pool).await? {
        return Err(Fallback("users#split across shards"));
    }
    let restored = md.from_user_id;
    let items = db::merge_items(pool, md.id).await?;
    const ITEM_TYPES: &[&str] = &["logs", "user_name", "user_preferences", "lti_id", "uuid"];
    if items.iter().any(|(_, t, _)| !ITEM_TYPES.contains(&t.as_str())) {
        return Err(Fallback("users#split merge items"));
    }
    let records = db::merge_records(pool, md.id).await?;
    if records.iter().any(|(t, _, _, _)| t != "CommunicationChannel" && t != "Pseudonym") {
        return Err(Fallback("users#split merge records"));
    }
    if records.iter().any(|(_, _, prev, _)| *prev != restored) {
        return Err(Fallback("users#split records of a third user"));
    }
    if db::merge_channel_conflict(pool, uid, restored).await? {
        return Err(Fallback("users#split shared channel"));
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
            Some(r) => match yaml::decode(&r).map_err(|_| Fallback("users#split item yaml"))? {
                Yaml::Str(s) => Ok(Some(s)),
                Yaml::Nil => Ok(None),
                _ => Err(Fallback("users#split non-string item")),
            },
        }
    };
    let source = db::merge_user(pool, uid).await?.ok_or(Fallback("users#split user"))?;
    let restored_row = db::merge_user(pool, restored).await?.ok_or(Fallback("users#split restored user"))?;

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
    let source_name = source_name.filter(|n| Some(n) != source.name.as_ref());

    // `restore_users`
    let restored_name = match decode_str(item(false, "user_name"))? {
        Some(n) => n,
        None => return Err(Fallback("users#split restored name")),
    };
    let restored_prefs = item(false, "user_preferences");
    let lti = match (decode_str(item(true, "lti_id"))?, decode_str(item(true, "uuid"))?) {
        (Some(l), Some(u)) => Some((l, u, source.lti_id.clone(), source.uuid.clone(), source.lti_context_id.clone())),
        _ => None,
    };
    let _ = restored_row;
    let gained = db::perform_split(
        pool,
        &db::SplitWrite {
            md: md.id,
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
    enqueue(call, recompute_job(uid), 1).await?;
    enqueue(call, recompute_job(restored), 1).await?;
    for _ in 0..gained {
        enqueue(call, root_ids_job(restored), 5).await?;
    }

    // `users.sort_by(&:short_name).map { |u| user_json(u, @current_user, session) }`
    let mut out = Vec::new();
    for id in [restored, uid] {
        let u = db::user_basics(pool, id).await?.ok_or(Fallback("users#split user"))?;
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
    if out[0].0 == out[1].0 {
        return Err(Fallback("users#split short_name ties"));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(out.into_iter().map(|(_, v)| v).collect()))
}
