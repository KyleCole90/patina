//! `UserMerge#into` (`users#merge_into`) and `SplitUsers#split_users`
//! (`users#split`) for single-shard moves. Each split is its own transaction.

pub use canvas_web_core::routes::users::merge::*;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_rows as db;
use serde_json::{Value, json};

use crate::api::{Call, Fallback};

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
