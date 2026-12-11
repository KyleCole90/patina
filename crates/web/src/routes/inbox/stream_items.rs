//! `ConversationMessage#after_participants_created_broadcast` ->
//! `queue_create_stream_items` -> `StreamItem.generate_all(conversation, recipients)`,
//! which Rails runs inline outside production.

use canvas_core::yaml::{self, RubyValue as R};
use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::inbox_store as store;
use canvas_flags::{Env, Target};
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};

/// `StreamItem::LATEST_ENTRY_LIMIT`.
const LATEST_ENTRY_LIMIT: i64 = 3;

/// What Rust can't reproduce, checked before any write so a fallback never
/// follows a partial write: a request time zone other than UTC (it is
/// serialized into the item).
pub(super) async fn check_supported(
    _pool: &PgPool,
    _context_tags: &[String],
    utc_request: bool,
) -> Result<(), Fallback> {
    if !utc_request {
        return Err(Fallback("conversation stream item non-UTC time zone"));
    }
    Ok(())
}

/// `generate_all` for a message just added to `conversation_id` by `author_id`.
pub(super) async fn generate(
    call: &Call,
    pool: &PgPool,
    conversation_id: i64,
    message_id: i64,
    author_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    // `recipients`: subscribed participants other than the author who got the message
    let cps = store::participants_for_conversation(pool, conversation_id).await?;
    let got = store::active_message_participant_user_ids(pool, message_id).await?;
    let mut recipients: Vec<i64> = cps
        .iter()
        .filter(|cp| cp.subscribed != Some(false) && cp.user_id != author_id && got.contains(&cp.user_id))
        .map(|cp| cp.user_id)
        .collect();
    if recipients.is_empty() {
        return Ok(());
    }
    let conv = store::conversation_by_id(pool, conversation_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    // `ConversationMessage#exclude_pending_temporary_enrollment_recipients`
    let course_ids: Vec<i64> = super::serialize::parse_context_tags(conv.tags.as_deref())
        .iter()
        .filter_map(|t| t.strip_prefix("course_").and_then(|i| i.parse().ok()))
        .collect();
    if !course_ids.is_empty() {
        let root_ids: Vec<i64> = conv
            .root_account_ids
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .collect();
        if !root_ids.is_empty() {
            let site_admin = crate::site_admin::id(&call.ctx).await?;
            let fenv = Env {
                pool,
                registry: &call.ctx.app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: call.ctx.app.test_mode,
            };
            let mut temp_enr_on = false;
            for &rid in &root_ids {
                let target = Target::existing(&fenv, ContextRef::Account(rid)).await?;
                if fenv.feature_enabled(&target, "temporary_enrollments").await? {
                    temp_enr_on = true;
                    break;
                }
            }
            if temp_enr_on {
                let excluded =
                    store::pending_only_temporary_enrollment_user_ids(pool, &course_ids, &recipients)
                        .await?;
                if !excluded.is_empty() {
                    recipients.retain(|uid| !excluded.contains(uid));
                    if recipients.is_empty() {
                        return Ok(());
                    }
                }
            }
        }
    }
    let context = match (conv.context_type.as_deref(), conv.context_id) {
        (Some(t @ ("Course" | "Group" | "Account" | "User")), Some(id)) => Some((t, id)),
        (None, _) | (_, None) => None,
        _ => return Err(Fallback("conversation stream item context type")),
    };
    let data = data_yaml(pool, &conv, context, now).await?;
    store::upsert_conversation_stream_item(pool, conv.id, context, &data, &recipients, now).await?;
    Ok(())
}

/// [`check_supported`] for [`regenerate`] of `conversation_id` in a request by `user_id`.
pub(crate) async fn check_regenerate_supported(
    pool: &PgPool,
    conversation_id: i64,
    user_id: i64,
    root_account_id: i64,
) -> Result<(), Fallback> {
    let conv = store::conversation_by_id(pool, conversation_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let tags = super::serialize::parse_context_tags(conv.tags.as_deref());
    let utc = store::request_zone_is_utc(pool, user_id, root_account_id).await?;
    check_supported(pool, &tags, utc).await
}

/// `StreamItem.generate_or_update(conversation)` (`remove_or_delete_messages`):
/// rewrites the item's data, or adds an item, without touching its instances.
pub(crate) async fn regenerate(pool: &PgPool, conversation_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
    let conv = store::conversation_by_id(pool, conversation_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let context = match (conv.context_type.as_deref(), conv.context_id) {
        (Some(t @ ("Course" | "Group" | "Account" | "User")), Some(id)) => Some((t, id)),
        (None, _) | (_, None) => None,
        _ => return Err(Fallback("conversation stream item context type")),
    };
    let data = data_yaml(pool, &conv, context, now).await?;
    // `save` writes nothing when the data is unchanged
    if store::conversation_stream_item_data(pool, conv.id).await?.as_deref() == Some(data.as_str()) {
        return Ok(());
    }
    store::upsert_conversation_stream_item(pool, conv.id, context, &data, &[], now).await?;
    Ok(())
}

fn time_with_zone(t: NaiveDateTime, first: bool) -> R {
    let yt = canvas_jobs::ruby::naive_utc_to_yaml_time(t);
    let zone = R::Object {
        class: "ActiveSupport::TimeZone".into(),
        ivars: vec![(R::Str("name".into()), R::Str("Etc/UTC".into()))],
    };
    R::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![
            (R::Str("utc".into()), R::Time(yt.clone())),
            (R::Str("zone".into()), if first { R::Anchor(1, Box::new(zone)) } else { R::Alias(1) }),
            (R::Str("time".into()), R::Time(yt)),
        ],
    }
}

fn s(k: &str) -> R {
    R::Str(k.into())
}

fn opt_str(v: Option<String>) -> R {
    v.map_or(R::Nil, R::Str)
}

/// `StreamItem#generate_data(conversation)` (`prepare_conversation` plus the shared keys).
async fn data_yaml(
    pool: &PgPool,
    conv: &store::ConversationRow,
    context: Option<(&str, i64)>,
    now: NaiveDateTime,
) -> Result<String, Fallback> {
    let users = store::preload_participants(pool, &[conv.id]).await?;
    let mut h: Vec<(R, R)> = vec![
        (s("id"), R::Int(conv.id)),
        (s("has_attachments"), R::Bool(conv.has_attachments)),
        (s("updated_at"), time_with_zone(conv.updated_at.unwrap_or(now), true)),
        (s("title"), opt_str(conv.subject.clone())),
        (s("private"), R::Bool(conv.private_hash.is_some())),
        (s("participant_count"), R::Int(users.len() as i64)),
    ];
    if users.len() <= 8 {
        let list = users
            .iter()
            .map(|u| {
                R::Hash(vec![
                    (s("id"), R::Int(u.id)),
                    (s("name"), opt_str(u.name.clone())),
                    (s("short_name"), opt_str(u.short_name.clone().or_else(|| u.name.clone()))),
                ])
            })
            .collect();
        h.push((s("participants"), R::Array(list)));
    }
    let mut msgs = store::latest_human_messages(pool, conv.id, LATEST_ENTRY_LIMIT).await?;
    msgs.reverse();
    let mut latest = Vec::with_capacity(msgs.len());
    for m in msgs {
        let ids = store::active_message_participant_ids_sorted(pool, m.id).await?;
        let body = m.body.unwrap_or_default();
        latest.push(R::Hash(vec![
            (s("id"), R::Int(m.id)),
            (s("created_at"), m.created_at.map_or(R::Nil, |t| time_with_zone(t, false))),
            (s("author_id"), m.author_id.map_or(R::Nil, R::Int)),
            (s("message"), R::Str(truncate_4k(&body).to_string())),
            (s("participating_user_ids"), R::Array(ids.into_iter().map(R::Int).collect())),
        ]));
    }
    h.push((s("latest_messages"), R::Array(latest)));
    if let Some((t, id)) = context {
        let short = store::context_short_name(pool, t, id).await?.unwrap_or_default();
        h.push((s("context_short_name"), R::Str(short)));
    }
    h.push((s("type"), s("Conversation")));
    // `object.try(:user)`: a conversation has no user
    h.push((s("user_short_name"), R::Nil));
    Ok(yaml::encode_ruby(&R::Hash(h)))
}

/// `body[0, 4.kilobytes]`: the first 4096 characters.
fn truncate_4k(s: &str) -> &str {
    match s.char_indices().nth(4096) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}
