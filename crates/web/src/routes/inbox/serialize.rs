//! `Api::V1::Conversation` JSON serializers, `AvatarHelper`, `CanvasTextHelper.truncate_text`,
//! `ConversationMessage::EventFormatter`, and `Conversation#replies_locked_for?`.

use std::collections::{HashMap, HashSet};

use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::inbox_store::{
    self, AccountBrief, ConversationBatchRow, ConversationMessageRow, ConversationMessageWithTags,
    ConversationParticipantRow, ConversationRow, DeletedMessageRow, MediaObjectRow,
    ParticipantUserRow, UserBrief,
};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json, mime_class,
};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::address_book::{AddressBook, CommonContexts, common_map_json};
use super::format_pronouns;
use crate::api::{Call, Fallback, json::time};
use crate::policy_flags::PolicyFlags;

pub const AVATAR_INCLUDE_LIMIT: usize = 100;

/// `User#short_name`: `short_name` if present, else `name`, else `""`.
pub fn user_short_name(u: &UserBrief) -> &str {
    u.short_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(u.name.as_deref())
        .unwrap_or("")
}

/// `CanvasTextHelper.truncate_text(text, max_length: 100)`.
pub fn truncate_text(text: &str, max_length: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_length {
        return text.to_string();
    }
    const ELLIPSIS: &str = "...";
    if max_length <= ELLIPSIS.len() {
        return ELLIPSIS.to_string();
    }
    let keep = max_length - ELLIPSIS.len();
    let mut out: String = text.chars().take(keep).collect();
    out.push_str(ELLIPSIS);
    out
}

/// `AvatarHelper#avatar_url_for_group`.
pub fn avatar_url_for_group(origin: &str) -> String {
    format!("{origin}/images/messages/avatar-group-50.png")
}

/// `AvatarHelper.avatar_url_for_user(user, request, root_account:)`.
pub async fn avatar_url_for_user(
    u: &UserBrief,
    call: &Call,
    root: &AccountBrief,
) -> Result<Option<String>, Fallback> {
    let origin = &call.origin;
    let fallback = (!call.params.boolean("no_avatar_fallback"))
        .then(|| format!("{origin}/images/messages/avatar-50.png"));
    let avatars_service_on =
        canvas_serializers::submissions_ext::avatars_service_enabled(root.allowed_services.as_deref());
    let settings = Settings::parse(root.settings.as_deref());
    let setting = settings.str("avatars").unwrap_or("enabled");
    if !avatars_service_on || setting == "disabled" {
        return Ok(fallback);
    }

    let pool = call.ctx.app.db.default_pool();
    let source = u.avatar_image_source.as_deref();
    let approved = u.avatar_state.as_deref() == Some("approved");
    if setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only" {
        if let Some(image) = u.avatar_image_url.as_deref() {
            let url = if matches!(source, Some("attachment" | "external"))
                && crate::routes::users::profile_api::file_association_access_any_ctx(&call.ctx, u.id).await?
            {
                canvas_serializers::avatar::avatar_location(u.id, image).unwrap_or_else(|| image.into())
            } else {
                image.to_string()
            };
            // Account.find_by_domain resolves the default host only.
            if let Some(rest) = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")) {
                if let Some((host, path)) = rest.split_once('/') {
                    if host == call.ctx.test_host.as_deref().unwrap_or("localhost")
                        && path.strip_prefix("images/thumbnails/").is_some_and(|p| !p.is_empty())
                        && canvas_db::accounts::special(pool, "default").await?.is_some_and(|a| a.id == root.id)
                    {
                        return Ok(Some(format!("{origin}/{path}")));
                    }
                }
                return Ok(Some(url));
            }
            return Ok(Some(if url.trim().is_empty() { url } else { format!("{origin}{url}") }));
        }
    }
    if setting == "enabled" && source == Some("gravatar") {
        if let Some((_, email)) = canvas_db::serializer_rows::emails(pool, &[u.id]).await?.pop() {
            return Ok(Some(canvas_serializers::avatar::gravatar_url(
                Some(&email), 50, fallback.as_deref(), origin,
            )));
        }
    }
    Ok(fallback)
}

/// `AvatarHelper#avatar_url_for(conversation, explicit_participants)`.
async fn avatar_url_for_conversation(
    cp_user_id: i64,
    participants: &[ParticipantUserRow],
    call: &Call,
    root: &AccountBrief,
) -> Result<Option<String>, Fallback> {
    let other = match participants {
        [u] => u,
        [a, b] => if a.id == cp_user_id { b } else { a },
        _ => return Ok(Some(avatar_url_for_group(&call.origin))),
    };
    avatar_url_for_user(&user_brief_from_participant(other), call, root).await
}

/// `ConversationMessage#format_event_message` for generated YAML event messages.
pub async fn format_message_body(
    pool: &PgPool,
    generated: bool,
    raw_body: Option<&str>,
    author_id: Option<i64>,
) -> Result<Option<String>, Fallback> {
    use canvas_core::yaml::Value as Y;
    if !generated {
        return Ok(raw_body.map(str::to_string));
    }
    let data = crate::api::raised::yaml(raw_body.unwrap_or(""))?;
    // ConversationMessage#format_event_message indexes with symbols and
    // returns nil when no event formatter matches.
    let get = |key: &str| match &data {
        Y::Hash(entries) => entries.iter().find_map(|(k, v)| {
            matches!(k, Y::Symbol(s) if s == key).then_some(v)
        }),
        Y::HashWithIndifferentAccess(_) => data.get(key),
        _ => None,
    };
    match &data {
        Y::Hash(_) | Y::HashWithIndifferentAccess(_) => {}
        Y::Nil => return Err(Fallback::nil_method("[]")),
        Y::Bool(value) => return Err(Fallback::raised(
            "NoMethodError", format!("undefined method '[]' for {value}"),
        )),
        _ => return Err(Fallback::raised(
            "TypeError", "no implicit conversion of Symbol into Integer".into(),
        )),
    }
    if !matches!(get("event_type"), Some(Y::Symbol(event)) if event == "users_added") {
        return Ok(None);
    }
    let user_ids: Vec<i64> = match get("user_ids") {
        Some(Y::Array(ids)) => ids.as_slice(),
        Some(id) => std::slice::from_ref(id),
        None => &[],
    }.iter().filter_map(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())).collect();
    let mut fetch_ids = user_ids.clone();
    if let Some(aid) = author_id {
        if !fetch_ids.contains(&aid) {
            fetch_ids.push(aid);
        }
    }
    let users: HashMap<i64, UserBrief> = inbox_store::users_by_ids(pool, &fetch_ids)
        .await?
        .into_iter()
        .map(|u| (u.id, u))
        .collect();
    let author_name = author_id
        .and_then(|aid| users.get(&aid))
        .map(user_short_name)
        .ok_or_else(|| Fallback::nil_method("short_name"))?;
    let mut sorted_ids = user_ids;
    sorted_ids.sort_unstable();
    sorted_ids.dedup();
    let names: Vec<String> = sorted_ids
        .iter()
        .filter_map(|id| users.get(id).map(|u| user_short_name(u).to_string()))
        .collect();
    Ok(Some(if names.len() == 1 {
        format!("{} was added to the conversation by {author_name}", names[0])
    } else {
        format!("{} were added to the conversation by {author_name}", to_sentence(&names))
    }))
}

fn to_sentence(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        n => format!("{}, and {}", items[..n - 1].join(", "), items[n - 1]),
    }
}

/// `Api#media_comment_json(media_object, location:)`.
fn media_comment_json(
    mo: &MediaObjectRow,
    viewer_id: i64,
    origin: &str,
    location: Option<&str>,
) -> Value {
    let convert_media_type = mime_class(mo.media_type.as_deref());
    let display_name = mo
        .title
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(mo.user_entered_title.as_deref());
    let mut qs = form_urlencoded::Serializer::new(String::new());
    qs.append_pair("entryId", &mo.media_id);
    if let Some(loc) = location {
        qs.append_pair("location", loc);
    }
    qs.append_pair("redirect", "1");
    qs.append_pair("type", "mp4");
    let url = format!("{origin}/users/{viewer_id}/media_download?{}", qs.finish());
    let mut m = Map::new();
    m.insert("content-type".into(), json!(format!("{convert_media_type}/mp4")));
    m.insert("display_name".into(), json!(display_name));
    m.insert("media_id".into(), json!(mo.media_id));
    m.insert("media_type".into(), json!(convert_media_type));
    m.insert("url".into(), json!(url));
    Value::Object(m)
}

/// `Api::V1::Conversation#conversation_message_json`.
pub async fn conversation_message_json(
    call: &Call,
    pool: &PgPool,
    viewer_id: i64,
    msg: &ConversationMessageRow,
) -> Result<Value, Fallback> {
    let mut participating: Vec<i64> = inbox_store::message_participating_user_ids(pool, &[msg.id])
        .await?
        .into_iter()
        .map(|(_, uid)| uid)
        .collect();
    participating.shrink_to_fit();

    let att_ids = inbox_store::attachment_ids_for_message(pool, msg.id).await?;
    let has_media_id = msg.media_comment_id.as_deref().is_some_and(|s| !s.is_empty());

    let (attachments_json, media_comment_val) = if !att_ids.is_empty() || has_media_id {
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let domain_root = call.ctx.domain_root_account.id;
        let fenv = Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(domain_root),
            local: call.ctx.app.test_mode,
        };
        let mut file_assoc_conv_enabled = false;
        if let Some(rids_str) = msg.root_account_ids.as_deref() {
            for part in rids_str.split(',') {
                if let Ok(aid) = part.trim().parse::<i64>() {
                    if let Some(t) = Target::load(&fenv, ContextRef::Account(aid)).await? {
                        if fenv
                            .feature_enabled(&t, "file_association_access_conversation")
                            .await?
                        {
                            file_assoc_conv_enabled = true;
                            break;
                        }
                    }
                }
            }
        }
        let loc_str = format!("conversation_message_{}", msg.id);

        let mc_val = if let Some(mid) = msg.media_comment_id.as_deref().filter(|s| !s.is_empty()) {
            if let Some(mo) = inbox_store::find_media_object_by_media_id(pool, mid).await? {
                let domain_file_assoc = if file_assoc_conv_enabled {
                    if let Some(dt) = Target::load(&fenv, ContextRef::Account(domain_root)).await? {
                        fenv.feature_enabled(&dt, "file_association_access").await?
                    } else {
                        false
                    }
                } else {
                    false
                };
                let loc = if domain_file_assoc {
                    Some(loc_str.as_str())
                } else {
                    None
                };
                media_comment_json(&mo, viewer_id, &call.origin, loc)
            } else {
                Value::Null
            }
        } else {
            Value::Null
        };

        let atts = if !att_ids.is_empty() {
            let now = call.ctx.clock.now_naive();
            let need = AttachmentNeed {
                attachments: att_ids.clone(),
                folders: vec![],
                include_users: false,
                include_canvadoc_id: false,
                can_view_hidden: None,
                now: Some(now),
            };
            let arows = AttachmentRows::load(pool, &need, domain_root).await?;
            let mut scope = arows.policy_scope(Some(viewer_id), domain_root);
            if !scope.accounts.contains(&AccountId(site_admin)) {
                scope.accounts.push(AccountId(site_admin));
            }
            let facts = load_files(pool, &scope).await?;
            let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
            let url_opts = AttachmentUrlOpts {
                location: if file_assoc_conv_enabled {
                    Some(loc_str.as_str())
                } else {
                    None
                },
                verifier: None,
            };
            let aopts = AttachmentOpts::default();
            let rendered = pflags
                .settle(&fenv, |features| {
                    let p = Policy::new(&facts, features, now);
                    let mut out = Vec::with_capacity(att_ids.len());
                    for &aid in &att_ids {
                        if !arows.attachments.contains_key(&aid) {
                            continue;
                        }
                        let obj = attachment_json(
                            &p,
                            &arows,
                            Some(viewer_id),
                            domain_root,
                            &call.origin,
                            aid,
                            &url_opts,
                            &aopts,
                        )?;
                        out.push(Value::Object(obj));
                    }
                    Ok::<_, canvas_serializers::Unported>(out)
                })
                .await?;
            rendered.map_err(|u| Fallback(u.0))?
        } else {
            vec![]
        };
        (atts, mc_val)
    } else {
        (vec![], Value::Null)
    };

    let mut forwarded_json = Vec::new();
    if let Some(fids_str) = msg.forwarded_message_ids.as_deref().filter(|s| !s.is_empty()) {
        let fids: Vec<i64> = fids_str
            .split(',')
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .collect();
        if !fids.is_empty() {
            let fmsgs = inbox_store::find_messages_by_ids(pool, &fids).await?;
            for fm in &fmsgs {
                forwarded_json
                    .push(Box::pin(conversation_message_json(call, pool, viewer_id, fm)).await?);
            }
        }
    }

    let body = format_message_body(
        pool,
        msg.generated.unwrap_or(false),
        msg.body.as_deref(),
        msg.author_id,
    )
    .await?;

    let mut obj = Map::new();
    obj.insert("id".into(), json!(msg.id));
    obj.insert(
        "created_at".into(),
        msg.created_at
            .map(|t| json!(time(t.and_utc())))
            .unwrap_or(Value::Null),
    );
    obj.insert("body".into(), json!(body));
    obj.insert("generated".into(), json!(msg.generated));
    obj.insert("author_id".into(), json!(msg.author_id));
    obj.insert("forwarded_messages".into(), Value::Array(forwarded_json));
    obj.insert("attachments".into(), Value::Array(attachments_json));
    obj.insert("media_comment".into(), media_comment_val);
    obj.insert("participating_user_ids".into(), json!(participating));
    Ok(Value::Object(obj))
}

pub fn msg_from_with_tags(m: &ConversationMessageWithTags) -> ConversationMessageRow {
    ConversationMessageRow {
        id: m.id,
        conversation_id: m.conversation_id,
        author_id: m.author_id,
        created_at: m.created_at,
        generated: m.generated,
        body: m.body.clone(),
        forwarded_message_ids: m.forwarded_message_ids.clone(),
        media_comment_id: m.media_comment_id.clone(),
        media_comment_type: m.media_comment_type.clone(),
        context_id: None,
        context_type: None,
        asset_id: None,
        asset_type: None,
        attachment_ids: m.attachment_ids.clone(),
        has_attachments: m.has_attachments,
        has_media_objects: m.has_media_objects,
        root_account_ids: m.root_account_ids.clone(),
        automated: false,
        inbox_settings_ooo_hash: None,
    }
}

/// `Api::V1::Conversation#deleted_conversation_json`.
pub async fn deleted_conversation_json(
    call: &Call,
    pool: &PgPool,
    viewer_id: i64,
    row: &DeletedMessageRow,
) -> Result<Value, Fallback> {
    let msg = ConversationMessageRow {
        id: row.message_id,
        conversation_id: row.conversation_id,
        author_id: row.author_id,
        created_at: row.created_at,
        generated: row.generated,
        body: row.body.clone(),
        forwarded_message_ids: row.forwarded_message_ids.clone(),
        media_comment_id: row.media_comment_id.clone(),
        media_comment_type: row.media_comment_type.clone(),
        context_id: None,
        context_type: None,
        asset_id: None,
        asset_type: None,
        attachment_ids: row.attachment_ids.clone(),
        has_attachments: row.has_attachments,
        has_media_objects: row.has_media_objects,
        root_account_ids: row.root_account_ids.clone(),
        automated: false,
        inbox_settings_ooo_hash: None,
    };
    let mut val = conversation_message_json(call, pool, viewer_id, &msg).await?;
    let obj = val.as_object_mut().expect("message object");
    obj.insert(
        "deleted_at".into(),
        row.deleted_at
            .map(|t| json!(time(t.and_utc())))
            .unwrap_or(Value::Null),
    );
    obj.insert("user_id".into(), json!(row.user_id));
    obj.insert("conversation_id".into(), json!(row.conversation_id));
    Ok(val)
}

/// `Api::V1::Conversation#conversation_batch_json`.
pub async fn conversation_batch_json(
    call: &Call,
    pool: &PgPool,
    viewer_id: i64,
    batch: &ConversationBatchRow,
    now: NaiveDateTime,
) -> Result<Value, Fallback> {
    let recipient_ids: Vec<i64> = batch
        .recipient_ids
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    let msg_ids: Vec<i64> = batch
        .conversation_message_ids
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    let rec_len = recipient_ids.len() as f64;
    let job_start_factor = 20.0 / (rec_len + 20.0);
    let completion: Value = match batch.workflow_state.as_str() {
        "sent" => json!(1),
        "created" => {
            let secs = (now - batch.created_at).num_seconds();
            let minutes = (secs as f64) / 60.0;
            json!(job_start_factor * (1.0 - (1.0 / 2.0f64.powf(minutes))))
        }
        _ => {
            let done = if rec_len > 0.0 {
                (msg_ids.len() as f64) / rec_len
            } else {
                0.0
            };
            json!(job_start_factor + (1.0 - job_start_factor) * done)
        }
    };
    let root_msg = inbox_store::find_messages_by_ids(pool, &[batch.root_conversation_message_id])
        .await?
        .pop()
        .ok_or(Fallback::NOT_FOUND)?;
    let msg_json = conversation_message_json(call, pool, viewer_id, &root_msg).await?;
    let tags: Vec<&str> = batch
        .tags
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .collect();

    let mut obj = Map::new();
    obj.insert("id".into(), json!(batch.id));
    obj.insert("workflow_state".into(), json!(batch.workflow_state));
    obj.insert("completion".into(), completion);
    obj.insert("recipient_count".into(), json!(recipient_ids.len()));
    obj.insert("message".into(), msg_json);
    obj.insert("tags".into(), json!(tags));
    Ok(Value::Object(obj))
}

/// Options for `conversation_json`.
pub struct ConvJsonOpts<'a> {
    pub include_participant_avatars: bool,
    pub include_participant_uuid: bool,
    pub include_participant_contexts: bool,
    pub include_indirect_participants: bool,
    pub include_private_enrollments: bool,
    pub include_context_name_inside: bool,
    pub include_context_name_after: bool,
    pub include_reply_permission_check: bool,
    pub include_beta: bool,
    pub include_submissions: bool,
    pub visible: bool,
    pub messages: Option<&'a [ConversationMessageRow]>,
}

/// Extract `course_N` / `group_N` tags from a comma-separated tags column.
pub fn parse_context_tags(tags_col: Option<&str>) -> Vec<String> {
    tags_col
        .unwrap_or("")
        .split(',')
        .filter(|s| {
            s.strip_prefix("course_")
                .or_else(|| s.strip_prefix("group_"))
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_string)
        .collect()
}

/// Infer tags when `conversation_participants.tags` is NULL (`ConversationParticipant#infer_tags`).
pub async fn infer_local_context_tags(
    pool: &PgPool,
    cp: &ConversationParticipantRow,
    conv: &ConversationRow,
    participant_ids: &[i64],
) -> Result<Vec<String>, Fallback> {
    if cp.tags.is_some() {
        return Ok(parse_context_tags(cp.tags.as_deref()));
    }
    // `conversation.infer_new_tags_for(self, []).first` -> `current_context_strings & context_codes`
    let codes_by_user = user_conversation_context_codes(pool, participant_ids, true).await?;
    let active_by_user = user_conversation_context_codes(pool, participant_ids, false).await?;
    let current_strings = current_context_strings(conv.private_hash.is_some(), participant_ids, &codes_by_user, None);
    let my_active = active_by_user.get(&cp.user_id).cloned().unwrap_or_default();
    let my_codes = if !my_active.is_empty() {
        my_active
    } else {
        codes_by_user.get(&cp.user_id).cloned().unwrap_or_default()
    };
    let my_set: HashSet<&str> = my_codes.iter().map(String::as_str).collect();
    Ok(current_strings
        .into_iter()
        .filter(|c| my_set.contains(c.as_str()))
        .collect())
}

/// `User#conversation_context_codes(include_concluded_codes:)` for a batch of users.
pub async fn user_conversation_context_codes(
    pool: &PgPool,
    user_ids: &[i64],
    include_concluded: bool,
) -> Result<HashMap<i64, Vec<String>>, Fallback> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let enrollments = inbox_store::user_enrollments_with_course_state(pool, user_ids).await?;
    let groups = inbox_store::user_group_memberships(pool, user_ids).await?;
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    for e in enrollments {
        let is_active = e.workflow_state == "active"
            && (e.course_workflow_state == "available"
                || (matches!(e.course_workflow_state.as_str(), "created" | "claimed")
                    && matches!(
                        e.kind.as_str(),
                        "TeacherEnrollment"
                            | "TaEnrollment"
                            | "DesignerEnrollment"
                            | "StudentViewEnrollment"
                    )));
        let is_completed = include_concluded && e.workflow_state == "completed";
        if is_active || is_completed {
            let code = format!("course_{}", e.course_id);
            let list = map.entry(e.user_id).or_default();
            if !list.contains(&code) {
                list.push(code);
            }
        }
    }
    for g in groups {
        if !g.non_collaborative && g.group_workflow_state != "deleted" {
            let code = format!("group_{}", g.group_id);
            let list = map.entry(g.user_id).or_default();
            if !list.contains(&code) {
                list.push(code);
            }
        }
    }
    Ok(map)
}

/// `Conversation#current_context_strings(threshold)`.
pub fn current_context_strings(
    is_private: bool,
    participant_ids: &[i64],
    codes_by_user: &HashMap<i64, Vec<String>>,
    threshold: Option<usize>,
) -> Vec<String> {
    if is_private && participant_ids.len() == 1 {
        return vec![];
    }
    let thresh = threshold.unwrap_or(participant_ids.len() / 2);
    let mut counts: indexmap::IndexMap<String, usize> = indexmap::IndexMap::new();
    for uid in participant_ids {
        if let Some(codes) = codes_by_user.get(uid) {
            for code in codes {
                *counts.entry(code.clone()).or_default() += 1;
            }
        }
    }
    let mut pairs: Vec<(String, usize)> = counts
        .into_iter()
        .filter(|(_, c)| *c > thresh)
        .collect();
    pairs.sort_by_key(|(_, c)| *c);
    pairs.reverse();
    pairs.into_iter().map(|(code, _)| code).collect()
}

/// `Conversation#context_name` (prefers explicit `context`, else first context tag).
pub async fn resolve_context_name(
    pool: &PgPool,
    conv: &ConversationRow,
) -> Result<Option<String>, Fallback> {
    let (ctype, cid) = if let (Some(ct), Some(id)) = (conv.context_type.as_deref(), conv.context_id) {
        (ct.to_string(), id)
    } else if let Some(first_tag) = parse_context_tags(conv.tags.as_deref()).into_iter().next() {
        if let Some(id_s) = first_tag.strip_prefix("course_") {
            ("Course".to_string(), id_s.parse::<i64>().unwrap_or(0))
        } else if let Some(id_s) = first_tag.strip_prefix("group_") {
            ("Group".to_string(), id_s.parse::<i64>().unwrap_or(0))
        } else {
            return Ok(None);
        }
    } else {
        return Ok(None);
    };
    let name = match ctype.as_str() {
        "Course" => inbox_store::course_names(pool, &[cid])
            .await?
            .into_iter()
            .next()
            .map(|(_, n)| n),
        "Group" => inbox_store::group_names(pool, &[cid])
            .await?
            .into_iter()
            .next()
            .map(|(_, n)| n),
        "Account" => inbox_store::account_names(pool, &[cid])
            .await?
            .into_iter()
            .next()
            .map(|(_, n)| n),
        _ => None,
    };
    Ok(name)
}

/// `Conversation#context_code` (`"course_1"`, `"group_2"`, `"account_3"`).
pub fn conversation_context_code(conv: &ConversationRow) -> Option<String> {
    match (conv.context_type.as_deref(), conv.context_id) {
        (Some(ct), Some(cid)) => Some(format!("{}_{cid}", ct.to_ascii_lowercase())),
        _ => None,
    }
}

/// `Conversation#replies_locked_for?(user, participants_user_ids)`.
pub async fn replies_locked_for(
    call: &Call,
    pool: &PgPool,
    conv: &ConversationRow,
    me: i64,
    audience_ids: &[i64],
    all_participant_ids: &[i64],
) -> Result<bool, Fallback> {
    let Some(ct) = conv.context_type.as_deref() else {
        return Ok(false);
    };
    if ct != "Course" && ct != "Group" {
        return Ok(false);
    }
    let Some(ctx_id) = conv.context_id else {
        return Ok(true);
    };

    let (course_opt, group_opt) = if ct == "Course" {
        let Some(c) = inbox_store::find_course(pool, ctx_id).await? else {
            return Ok(true);
        };
        (Some(c), None)
    } else {
        let Some(g) = inbox_store::find_group(pool, ctx_id).await? else {
            return Ok(true);
        };
        let c = if g.context_type == "Course" {
            inbox_store::find_course(pool, g.context_id).await?
        } else {
            None
        };
        (c, Some(g))
    };

    let now = call.ctx.clock.now_naive();

    if let Some(ref course) = course_opt {
        if course.workflow_state == "completed" {
            return Ok(true);
        }
        // Check user's current enrollments and sections in `course`
        let my_enrs = inbox_store::user_enrollments_with_course_state(pool, &[me]).await?;
        let user_roles: Vec<String> = my_enrs
            .iter()
            .filter(|e| {
                e.course_id == course.id
                    && !matches!(
                        e.workflow_state.as_str(),
                        "rejected" | "completed" | "deleted"
                    )
            })
            .map(|e| e.kind.clone())
            .collect();
        let terms = inbox_store::find_enrollment_terms(pool, &[course.enrollment_term_id]).await?;
        let term = terms.first();
        let overrides = inbox_store::term_date_overrides(pool, &[course.enrollment_term_id]).await?;

        let soft_concluded = |role: &str| -> bool {
            if course.restrict_enrollments_to_course_dates == Some(true) {
                if let Some(end) = course.conclude_at {
                    return end < now;
                }
            }
            let ov_end = overrides
                .iter()
                .find(|o| o.enrollment_type == role)
                .and_then(|o| o.end_at);
            let end = ov_end.or_else(|| term.and_then(|t| t.end_at));
            end.is_some_and(|t| t < now)
        };
        let has_non_concluded_enrollment =
            !user_roles.is_empty() && user_roles.iter().any(|r| !soft_concluded(r));

        let sections = inbox_store::sections_for_courses(pool, &[course.id]).await?;
        let my_sec_ids: HashSet<i64> = my_enrs
            .iter()
            .filter(|e| {
                e.course_id == course.id
                    && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
            })
            .map(|e| e.course_section_id)
            .collect();
        let limited = !my_sec_ids.is_empty()
            && my_enrs
                .iter()
                .filter(|e| {
                    e.course_id == course.id
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
                .all(|e| e.limit_privileges_to_course_section);
        let has_non_concluded_section = sections.iter().any(|s| {
            let visible = !limited || my_sec_ids.contains(&s.id);
            let concluded = s.restrict_enrollments_to_section_dates == Some(true)
                && s.end_at.is_some_and(|e| e < now);
            visible && !concluded
        });

        if !has_non_concluded_enrollment && !has_non_concluded_section {
            return Ok(true);
        }

        // Can still reply if a teacher/TA/designer is among `audience_ids`
        let admins = inbox_store::course_active_admin_user_ids(pool, course.id).await?;
        let admin_set: HashSet<i64> = admins.into_iter().collect();
        if audience_ids.iter().any(|uid| admin_set.contains(uid)) {
            return Ok(false);
        }

        // Can still reply if observing all other participants
        let observed = inbox_store::observed_student_ids_in_course(pool, me, course.id).await?;
        if !observed.is_empty() {
            let obs_set: HashSet<i64> = observed.into_iter().collect();
            let all_observed = all_participant_ids
                .iter()
                .filter(|&&uid| uid != me)
                .all(|uid| obs_set.contains(uid));
            if all_observed {
                return Ok(false);
            }
        }
    }

    // `!context.grants_any_right?(user, :send_messages, :send_messages_all)`
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        courses: course_opt.iter().map(|c| CourseId(c.id)).collect(),
        groups: group_opt.iter().map(|g| g.id).collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
    let can_send = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            if let Some(ref g) = group_opt {
                facts.group_facts.groups.get(&g.id).is_some_and(|gr| {
                    p.grants(gr, Some(UserId(me)), "send_messages")
                        || p.grants(gr, Some(UserId(me)), "send_messages_all")
                })
            } else if let Some(ref c) = course_opt {
                facts.courses.get(&CourseId(c.id)).is_some_and(|cr| {
                    p.grants(cr, Some(UserId(me)), "send_messages")
                        || p.grants(cr, Some(UserId(me)), "send_messages_all")
                })
            } else {
                false
            }
        })
        .await?;

    Ok(!can_send)
}

/// Build `Api::V1::Conversation#conversation_json` for a single `ConversationParticipantRow`.
#[allow(clippy::too_many_arguments)]
pub async fn conversation_json(
    call: &Call,
    pool: &PgPool,
    cp: &ConversationParticipantRow,
    conv: &ConversationRow,
    explicit_participants: &[ParticipantUserRow],
    latest: Option<&ConversationMessageWithTags>,
    latest_authored: Option<&ConversationMessageWithTags>,
    ab: &mut Option<AddressBook>,
    root: &AccountBrief,
    me_has_active_account_user: bool,
    opts: &ConvJsonOpts<'_>,
) -> Result<Value, Fallback> {
    let me = cp.user_id;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");

    // Latest / latest_authored body
    let last_message_str = match latest {
        Some(m) => {
            let b = format_message_body(pool, m.generated.unwrap_or(false), m.body.as_deref(), m.author_id).await?;
            b.map(|text| truncate_text(&text, 100))
        }
        None => None,
    };
    let last_authored_str = match latest_authored {
        Some(m) => {
            let b = format_message_body(pool, m.generated.unwrap_or(false), m.body.as_deref(), m.author_id).await?;
            b.map(|text| truncate_text(&text, 100))
        }
        None => None,
    };
    let last_authored_at = latest_authored
        .and_then(|m| m.created_at)
        .or(cp.visible_last_authored_at);

    // properties(latest || latest_authored)
    let mut properties: Vec<&'static str> = Vec::new();
    let prop_msg = latest.or(latest_authored);
    if prop_msg.and_then(|m| m.author_id) == Some(me) {
        properties.push("last_author");
    }
    if cp.has_attachments {
        properties.push("attachments");
    }
    if cp.has_media_objects {
        properties.push("media_objects");
    }

    // Build all participants (explicit + indirect from forwarded messages if requested)
    let mut all_participants: Vec<UserBrief> = explicit_participants
        .iter()
        .map(user_brief_from_participant)
        .collect();
    if opts.include_indirect_participants {
        let mut indirect_ids = collect_indirect_author_ids(pool, cp, opts.messages).await?;
        let existing_ids: HashSet<i64> = explicit_participants.iter().map(|p| p.id).collect();
        indirect_ids.retain(|id| !existing_ids.contains(id));
        if !indirect_ids.is_empty() {
            let extra = inbox_store::available_users_by_ids(pool, &indirect_ids).await?;
            all_participants.extend(extra);
        }
    }

    // Preload common contexts for participants if requested
    if opts.include_participant_contexts {
        if ab.is_none() {
            *ab = Some(AddressBook::load(call, me, &[], &[]).await?);
        }
        let pids: Vec<i64> = all_participants.iter().map(|u| u.id).collect();
        ab.as_mut().unwrap().preload_users(pool, &pids).await?;
    }

    let audience_users: Vec<&ParticipantUserRow> = explicit_participants
        .iter()
        .filter(|u| u.id != me)
        .collect();
    let audience_ids: Vec<i64> = audience_users.iter().map(|u| u.id).collect();
    let audience_val: Value = if call.enc.string_ids {
        Value::Array(audience_ids.iter().map(|id| json!(id.to_string())).collect())
    } else {
        Value::Array(audience_ids.iter().map(|id| json!(id)).collect())
    };

    // audience_contexts
    let explicit_ids: Vec<i64> = explicit_participants.iter().map(|p| p.id).collect();
    let local_tags = infer_local_context_tags(pool, cp, conv, &explicit_ids).await?;
    let audience_contexts =
        build_audience_contexts(pool, &audience_ids, &local_tags, opts.include_private_enrollments)
            .await?;

    let avatar_url = avatar_url_for_conversation(me, explicit_participants, call, root).await?;

    let include_avatars =
        opts.include_participant_avatars && all_participants.len() <= AVATAR_INCLUDE_LIMIT;

    let mut participants_json = Vec::with_capacity(all_participants.len());
    for u in &all_participants {
        let mut uo = Map::new();
        uo.insert("id".into(), json!(u.id));
        uo.insert("name".into(), json!(user_short_name(u)));
        uo.insert("full_name".into(), json!(u.name));
        uo.insert(
            "pronouns".into(),
            format_pronouns(u.pronouns.as_deref(), can_add_pronouns),
        );
        if opts.include_participant_uuid {
            uo.insert("uuid".into(), json!(u.uuid));
        }
        if opts.include_participant_contexts {
            let empty = CommonContexts::empty();
            let cc = if u.id == me {
                &empty
            } else {
                ab.as_ref()
                    .and_then(|a| a.cache.get(&u.id))
                    .unwrap_or(&empty)
            };
            uo.insert("common_courses".into(), common_map_json(&cc.courses));
            uo.insert("common_groups".into(), common_map_json(&cc.groups));
        }
        if include_avatars {
            uo.insert(
                "avatar_url".into(),
                json!(avatar_url_for_user(u, call, root).await?),
            );
        }
        participants_json.push(Value::Object(uo));
    }

    let mut obj = Map::new();
    obj.insert("id".into(), json!(cp.conversation_id));
    obj.insert("subject".into(), json!(conv.subject));
    obj.insert("workflow_state".into(), json!(cp.workflow_state));
    obj.insert("last_message".into(), json!(last_message_str));
    obj.insert(
        "last_message_at".into(),
        cp.last_message_at
            .map(|t| json!(time(t.and_utc())))
            .unwrap_or(Value::Null),
    );
    obj.insert("last_authored_message".into(), json!(last_authored_str));
    obj.insert(
        "last_authored_message_at".into(),
        last_authored_at
            .map(|t| json!(time(t.and_utc())))
            .unwrap_or(Value::Null),
    );
    obj.insert("message_count".into(), json!(cp.message_count.unwrap_or(0)));
    obj.insert("subscribed".into(), json!(cp.subscribed.unwrap_or(true)));
    obj.insert("private".into(), json!(conv.private_hash.is_some()));
    obj.insert("starred".into(), json!(cp.label.as_deref() == Some("starred")));
    obj.insert("properties".into(), json!(properties));

    if let Some(msgs) = opts.messages {
        let mut mjson = Vec::with_capacity(msgs.len());
        for m in msgs {
            mjson.push(conversation_message_json(call, pool, me, m).await?);
        }
        obj.insert("messages".into(), Value::Array(mjson));
    }
    if opts.include_submissions {
        obj.insert("submissions".into(), json!([]));
    }
    obj.insert("audience".into(), audience_val);
    obj.insert("audience_contexts".into(), audience_contexts);
    obj.insert("avatar_url".into(), json!(avatar_url));
    obj.insert("participants".into(), Value::Array(participants_json));
    obj.insert("visible".into(), json!(opts.visible));

    if opts.include_context_name_inside {
        let cname = resolve_context_name(pool, conv).await?;
        obj.insert("context_name".into(), json!(cname));
    }

    let context_code = if conv.context_type.as_deref() == Some("Course") && me_has_active_account_user {
        Some(format!("account_{}", root.id))
    } else {
        conversation_context_code(conv)
    };
    obj.insert("context_code".into(), json!(context_code));

    if opts.include_reply_permission_check {
        let locked = replies_locked_for(call, pool, conv, me, &audience_ids, &explicit_ids).await?;
        if locked {
            obj.insert("cannot_reply".into(), json!(true));
        }
    }
    if opts.include_beta {
        obj.insert("beta".into(), json!(conv.context_id.is_some()));
    }
    if opts.include_context_name_after {
        let cname = resolve_context_name(pool, conv).await?;
        obj.insert("context_name".into(), json!(cname));
    }

    Ok(Value::Object(obj))
}

async fn build_audience_contexts(
    pool: &PgPool,
    audience_ids: &[i64],
    context_tags: &[String],
    include_private_enrollments: bool,
) -> Result<Value, Fallback> {
    let mut courses: Map<String, Value> = Map::new();
    let mut groups: Map<String, Value> = Map::new();
    if audience_ids.is_empty() {
        return Ok(json!({ "courses": courses, "groups": groups }));
    }
    let mut course_ids: Vec<i64> = Vec::new();
    let mut group_ids: Vec<i64> = Vec::new();
    for tag in context_tags {
        if let Some(rest) = tag.strip_prefix("course_") {
            if let Ok(cid) = rest.parse::<i64>() {
                courses.insert(cid.to_string(), json!([]));
                course_ids.push(cid);
            }
        } else if let Some(rest) = tag.strip_prefix("group_") {
            if let Ok(gid) = rest.parse::<i64>() {
                groups.insert(gid.to_string(), json!([]));
                group_ids.push(gid);
            }
        }
    }
    if audience_ids.len() == 1 && include_private_enrollments {
        let other_id = audience_ids[0];
        if !course_ids.is_empty() {
            let enrs =
                inbox_store::user_active_enrollment_types_in_courses(pool, other_id, &course_ids)
                    .await?;
            for (cid, kind) in enrs {
                if let Some(Value::Array(arr)) = courses.get_mut(&cid.to_string()) {
                    arr.push(json!(kind));
                }
            }
        }
        if !group_ids.is_empty() {
            let gids = inbox_store::user_accepted_group_ids(pool, other_id, &group_ids).await?;
            for gid in gids {
                groups.insert(gid.to_string(), json!(["Member"]));
            }
        }
    }
    Ok(json!({ "courses": courses, "groups": groups }))
}

async fn collect_indirect_author_ids(
    pool: &PgPool,
    cp: &ConversationParticipantRow,
    passed_messages: Option<&[ConversationMessageRow]>,
) -> Result<Vec<i64>, Fallback> {
    let mut stack: Vec<i64> = Vec::new();
    let mut seen_msgs: HashSet<i64> = HashSet::new();
    let mut author_ids: Vec<i64> = Vec::new();

    let push_fids = |fids_opt: Option<&str>, stack: &mut Vec<i64>| {
        if let Some(s) = fids_opt.filter(|s| !s.is_empty()) {
            for part in s.split(',') {
                if let Ok(id) = part.trim().parse::<i64>() {
                    stack.push(id);
                }
            }
        }
    };

    if let Some(msgs) = passed_messages {
        for m in msgs {
            push_fids(m.forwarded_message_ids.as_deref(), &mut stack);
        }
    } else {
        let msgs = inbox_store::participant_messages(pool, cp.conversation_id, cp.user_id).await?;
        for m in &msgs {
            push_fids(m.forwarded_message_ids.as_deref(), &mut stack);
        }
    }

    while !stack.is_empty() {
        let batch: Vec<i64> = stack
            .drain(..)
            .filter(|id| seen_msgs.insert(*id))
            .collect();
        if batch.is_empty() {
            break;
        }
        let fmsgs = inbox_store::find_messages_by_ids(pool, &batch).await?;
        for fm in fmsgs {
            if let Some(aid) = fm.author_id {
                author_ids.push(aid);
            }
            push_fids(fm.forwarded_message_ids.as_deref(), &mut stack);
        }
    }
    Ok(author_ids)
}

fn user_brief_from_participant(p: &ParticipantUserRow) -> UserBrief {
    UserBrief {
        id: p.id,
        name: p.name.clone(),
        short_name: p.short_name.clone(),
        sortable_name: p.sortable_name.clone(),
        uuid: p.uuid.clone(),
        pronouns: p.pronouns.clone(),
        avatar_image_url: p.avatar_image_url.clone(),
        avatar_image_source: p.avatar_image_source.clone(),
        avatar_state: p.avatar_state.clone(),
        workflow_state: p.workflow_state.clone(),
        updated_at: p.updated_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_like_canvas_text_helper() {
        assert_eq!(truncate_text("hello", 100), "hello");
        assert_eq!(truncate_text("This\ntext\nhere", 9), "This\nt...");
        assert_eq!(truncate_text("a".repeat(100).as_str(), 100).len(), 100);
        let t101 = truncate_text(&"a".repeat(101), 100);
        assert_eq!(t101.len(), 100);
        assert!(t101.ends_with("..."));
    }

    #[test]
    fn formats_sentences_like_activesupport() {
        assert_eq!(to_sentence(&["a".into()]), "a");
        assert_eq!(to_sentence(&["a".into(), "b".into()]), "a and b");
        assert_eq!(to_sentence(&["a".into(), "b".into(), "c".into()]), "a, b, and c");
    }
}
