//! `ConversationsController` JSON actions:
//! `index`, `show`, `create`, `update`, `destroy`, `add_message`,
//! `add_recipients`, `remove_messages`, `mark_all_as_read`, `batches`,
//! `batch_update`, `delete_for_all`, `deleted_index`, `restore_message`.

pub use canvas_web_core::routes::inbox::conversations::*;
use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use canvas_db::inbox_store;
use canvas_db::inbox_store::{AccountBrief, ConversationMessageRow, ConversationMessageWithTags, ConversationRow, ConversationScope, FilterMode, ParticipantUserRow};
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Value, json};

use super::address_book::AddressBook;
use super::serialize::{ConvJsonOpts, conversation_batch_json, conversation_json, conversation_message_json, deleted_conversation_json, msg_from_with_tags};
use super::{Outcome, include_list, param_array, param_bool, parse_local_id, render_error, require_inbox_user, str_to_bool, strip_json};
use crate::api::{self, ApiError, Call, Fallback, Page, Param, Params};
use crate::policy_flags::PolicyFlags;

fn include_all_ids(params: &Params) -> bool {
    match params.value("include_all_conversation_ids") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => false,
        Some(_) => true,
    }
}

// ---------------------------------------------------------------------------
// 1. GET /api/v1/conversations (`conversations#index`)
// ---------------------------------------------------------------------------

pub async fn index(call: Call, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let spec = match infer_scope(&call).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    let mut all_cps = inbox_store::list_conversation_participants(
        pool,
        me,
        spec.scope,
        &spec.filters,
        spec.filter_mode,
        true,
        None,
    )
    .await?;
    if let Some(allowed) = &spec.masquerade_roots {
        all_cps.retain(|r| matches_masquerade_roots(r.root_account_ids.as_deref(), allowed));
    }
    let page = Page::from_params(&call.params, all_cps.len()).ok_or(Fallback::INVALID_PAGE)?;
    let slice = page.slice(&all_cps);

    let conv_ids: Vec<i64> = slice.iter().map(|cp| cp.conversation_id).collect();
    let convs_map: HashMap<i64, ConversationRow> = inbox_store::find_conversations(pool, &conv_ids)
        .await?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();

    // Preload participants, latest messages, latest authored messages
    let part_rows = inbox_store::preload_participants(pool, &conv_ids).await?;
    let mut parts_by_conv: HashMap<i64, Vec<ParticipantUserRow>> = HashMap::new();
    for pr in part_rows {
        parts_by_conv.entry(pr.conversation_id).or_default().push(pr);
    }

    let lma_ids: Vec<i64> = slice
        .iter()
        .filter(|cp| cp.last_message_at.is_some())
        .map(|cp| cp.conversation_id)
        .collect();
    let latest_map: HashMap<i64, ConversationMessageWithTags> =
        inbox_store::preload_latest_messages(pool, me, &lma_ids, None)
            .await?
            .into_iter()
            .filter_map(|m| m.conversation_id.map(|cid| (cid, m)))
            .collect();

    let vla_ids: Vec<i64> = slice
        .iter()
        .filter(|cp| cp.visible_last_authored_at.is_some())
        .map(|cp| cp.conversation_id)
        .collect();
    let latest_auth_map: HashMap<i64, ConversationMessageWithTags> =
        inbox_store::preload_latest_messages(pool, me, &vla_ids, Some(me))
            .await?
            .into_iter()
            .filter_map(|m| m.conversation_id.map(|cid| (cid, m)))
            .collect();

    let includes = include_list(&call.params);
    let inc_avatars = includes.iter().any(|s| s == "participant_avatars");
    let inc_uuid = includes.iter().any(|s| s == "uuid");
    let inc_priv = include_private_enrollments(&call);
    let beta = include_beta(&call.params);
    let me_admin = inbox_store::user_has_active_account_user(pool, me).await?;

    let mut ab: Option<AddressBook> = None;
    let mut out = Vec::with_capacity(slice.len());
    for cp in slice {
        let Some(conv) = convs_map.get(&cp.conversation_id) else {
            continue;
        };
        let parts = parts_by_conv
            .get(&cp.conversation_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let opts = ConvJsonOpts {
            include_participant_avatars: inc_avatars,
            include_participant_uuid: inc_uuid,
            include_participant_contexts: false,
            include_indirect_participants: false,
            include_private_enrollments: inc_priv,
            include_context_name_inside: false,
            include_context_name_after: true,
            include_reply_permission_check: false,
            include_beta: beta,
            include_submissions: false,
            visible: true,
            messages: None,
        };
        let val = conversation_json(
            &call,
            pool,
            cp,
            conv,
            parts,
            latest_map.get(&cp.conversation_id),
            latest_auth_map.get(&cp.conversation_id),
            &mut ab,
            &root,
            me_admin,
            &opts,
        )
        .await?;
        out.push(val);
    }

    let body = if include_all_ids(&call.params) {
        let all_ids: Vec<i64> = all_cps.iter().map(|cp| cp.conversation_id).collect();
        json!({
            "conversations": out,
            "conversation_ids": all_ids,
        })
    } else {
        Value::Array(out)
    };

    let base_url = format!("{}/api/v1/conversations", call.origin);
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(body), &link))
}

// ---------------------------------------------------------------------------
// 2. GET /api/v1/conversations/:id (`conversations#show`)
// ---------------------------------------------------------------------------

pub async fn show(
    call: Call,
    raw_id: String,
    xhr: bool,
    has_json_ext: bool,
    lang: Option<String>,
) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let Some(conv_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    let Some(mut cp) = inbox_store::find_participant(pool, me, conv_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let spec = match infer_scope(&call).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };

    // Non-XHR, non-JSON format redirect (for HTML visits to /conversations/:id)
    let is_json_req = call.ctx.api || xhr || has_json_ext || call.params.get("format") == Some("json");
    if !is_json_req {
        // `conversations_path(scope:, id:, message:)` on the `resources`
        // route drops every option: Rails redirects to `/conversations?`
        return Ok(crate::redirect::found(&format!("{}/conversations?", call.origin)));
    }

    let msgs_wt = inbox_store::participant_messages(pool, conv_id, me).await?;
    // auto_mark_as_read?
    let auto_mark = param_bool(&call.params, "auto_mark_as_read", call.ctx.api);
    if cp.workflow_state == "unread" && auto_mark {
        // An unsupported stored YAML value has to go to Rails before the
        // read receipt. Ruby event formatter exceptions still follow the save.
        for message in msgs_wt.iter().filter(|m| m.generated == Some(true)) {
            crate::api::raised::yaml(message.body.as_deref().unwrap_or(""))?;
        }
        cp.workflow_state = "read".into();
        let now = call.ctx.clock.now_naive();
        cp = inbox_store::save_participant(pool, &cp, now).await?;
        inbox_store::bump_unread_count(pool, me, -1, now).await?;
    }

    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;

    let msgs: Vec<ConversationMessageRow> = msgs_wt.iter().map(msg_from_with_tags).collect();
    let latest = if cp.last_message_at.is_some() {
        msgs_wt.iter().find(|m| !m.generated.unwrap_or(false))
    } else {
        None
    };
    let latest_auth = if cp.visible_last_authored_at.is_some() {
        msgs_wt
            .iter()
            .find(|m| !m.generated.unwrap_or(false) && m.author_id == Some(me))
    } else {
        None
    };

    let parts = inbox_store::preload_participants(pool, &[conv_id]).await?;
    let vis_set = infer_visibility(pool, me, &spec, &[conv_id]).await?;
    let me_admin = inbox_store::user_has_active_account_user(pool, me).await?;
    let includes = include_list(&call.params);

    let mut ab: Option<AddressBook> = None;
    let opts = ConvJsonOpts {
        include_participant_avatars: true,
        include_participant_uuid: includes.iter().any(|s| s == "uuid"),
        include_participant_contexts: param_bool(&call.params, "include_participant_contexts", true),
        include_indirect_participants: true,
        include_private_enrollments: include_private_enrollments(&call),
        include_context_name_inside: true,
        include_context_name_after: false,
        include_reply_permission_check: true,
        include_beta: include_beta(&call.params),
        include_submissions: true,
        visible: vis_set.contains(&conv_id),
        messages: Some(&msgs),
    };
    let val = conversation_json(
        &call,
        pool,
        &cp,
        &conv,
        &parts,
        latest,
        latest_auth,
        &mut ab,
        &root,
        me_admin,
        &opts,
    )
    .await?;
    Ok(call.json(val))
}

// ---------------------------------------------------------------------------
// 3. POST /api/v1/conversations & POST /conversations (`conversations#create`)
// ---------------------------------------------------------------------------

pub async fn create(call: Call, lang: Option<String>) -> Outcome {
    create_with(call, lang, false).await
}

/// `normalize_recipients` as `create` runs it, for the `CreateConversation`
/// mutation's `validate_context`: the recipient user ids, or `None` where
/// `create` would answer with an error.
pub(crate) async fn create_recipient_ids(
    call: &Call,
    me: i64,
    raw_recipients: &[String],
    context_code: Option<&str>,
    from_conversation_id: Option<&str>,
    group_conversation: bool,
    bulk_message: bool,
) -> Result<Option<Vec<i64>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let mut ab = AddressBook::load(call, me, &[], &[]).await?;
    let recipients = normalize_recipients(
        call,
        pool,
        &mut ab,
        me,
        raw_recipients,
        context_code,
        from_conversation_id,
        group_conversation,
        bulk_message,
        site_admin,
    )
    .await?;
    Ok(recipients.ok().map(|r| r.iter().map(|u| u.id).collect()))
}

// ---------------------------------------------------------------------------
// 4. PUT /api/v1/conversations/:id (`conversations#update`)
// ---------------------------------------------------------------------------

pub async fn update(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let Some(conv_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    let Some(mut cp) = inbox_store::find_participant(pool, me, conv_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let spec = match infer_scope(&call).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `params.require(:conversation)`
    if let Err(e) = call.params.require("conversation") {
        return Ok(call.error(e));
    }

    let old_ws = cp.workflow_state.clone();
    let is_private = conv.private_hash.is_some();

    apply_participant_update(
        pool, &mut cp, is_private,
        call.params.get("conversation[subscribed]").map(str_to_bool),
        call.params.get("conversation[workflow_state]"),
        call.params.get("conversation[starred]").map(str_to_bool),
    ).await?;

    let now = call.ctx.clock.now_naive();
    let cp = inbox_store::save_participant(pool, &cp, now).await?;
    if old_ws != cp.workflow_state && (old_ws == "unread" || cp.workflow_state == "unread") {
        let delta = if cp.workflow_state == "unread" { 1 } else { -1 };
        inbox_store::bump_unread_count(pool, me, delta, now).await?;
    }

    render_single_cp(&call, pool, &cp, &conv, &spec, None, None, None)
        .await
        .map_err(crate::api::Fallback::after_write)
}

pub async fn destroy(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let Some(conv_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    let Some(cp) = inbox_store::find_participant(pool, me, conv_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `remove_or_delete_messages` ends with `StreamItem.generate_or_update(conversation)`
    let zone = request_zone(pool, me, call.ctx.domain_root_account.id).await?;
    let now = call.ctx.clock.now_naive();
    let cp = remove_all_messages(pool, cp, now).await?;
    regenerate_stream_item(pool, conv_id, &zone, now).await?;

    let spec = ScopeSpec {
        scope: ConversationScope::Inbox,
        filters: vec![],
        filter_mode: FilterMode::Or,
        masquerade_roots: None,
    };
    render_single_cp(&call, pool, &cp, &conv, &spec, Some(false), None, None)
        .await
        .map_err(crate::api::Fallback::after_write)
}

// ---------------------------------------------------------------------------
// 7. POST /api/v1/conversations/:id/add_recipients (`conversations#add_recipients`)
// ---------------------------------------------------------------------------

pub async fn add_recipients(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let Some(conv_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    let Some(cp) = inbox_store::find_participant(pool, me, conv_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let spec = match infer_scope(&call).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let raw_recipients: Vec<String> = match params.value("recipients") {
        None | Some(Param::Null) => vec![],
        Some(Param::List(items)) => items
            .iter()
            .filter_map(|p| p.text().map(str::to_string))
            .collect(),
        Some(other) => other
            .text()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.split(',').map(str::to_string).collect())
            .unwrap_or_default(),
    };
    if raw_recipients.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({})));
    }

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let mut ab = AddressBook::load(&call, me, &[], &[]).await?;
    let recipients = match normalize_for_action(
        &call,
        pool,
        &mut ab,
        me,
        &raw_recipients,
        params.get("context_code"),
        params.get("from_conversation_id"),
        params.boolean("group_conversation"),
        params.boolean("bulk_message"),
        site_admin,
    )
    .await?
    {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    if recipients.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({})));
    }

    let existing_pids = inbox_store::conversation_participant_user_ids(pool, conv_id).await?;
    let max_group_size: usize = canvas_db::settings::get(pool, "max_group_conversation_size")
        .await?
        .map_or(100, |v| crate::api::paginate::ruby_to_i(&v).max(0) as usize);
    let mut combined: HashSet<i64> = existing_pids.iter().copied().collect();
    for u in &recipients {
        combined.insert(u.id);
    }
    if combined.len() > max_group_size + 1 {
        return Ok(render_error(
            &call,
            "recipients",
            "too many participants for group conversation",
            StatusCode::BAD_REQUEST,
        ));
    }

    // Conversation#add_participants raises after the controller has checked
    // the recipients and group size, before dropping existing participants.
    if conv.private_hash.is_some() {
        return Err(Fallback::raised(
            "RuntimeError",
            "can't add participants to a private conversation".into(),
        ));
    }

    let existing_set: HashSet<i64> = existing_pids.into_iter().collect();
    let new_ids: Vec<i64> = recipients
        .iter()
        .map(|u| u.id)
        .filter(|id| !existing_set.contains(id))
        .collect();

    let now = call.ctx.clock.now_naive();
    let tags = infer_tags(
        pool,
        &param_array(params, "tags"),
        &raw_recipients,
        &param_array(params, "context_code"),
    )
    .await?;

    if !new_ids.is_empty() {
        let added = inbox_store::add_group_participants(
            pool,
            conv_id,
            me,
            &new_ids,
            false,
            conv.has_attachments,
            conv.has_media_objects,
            conv.root_account_ids.as_deref().unwrap_or(""),
            now,
        )
        .await?;
        if added {
            // Event YAML body: `{ event_type: :users_added, user_ids: new_ids }.to_yaml`
            let mut yaml = String::from("---\n:event_type: :users_added\n:user_ids:\n");
            for id in &new_ids {
                yaml.push_str(&format!("- {id}\n"));
            }
            add_message_to_conversation(
                &call,
                pool,
                &conv,
                me,
                &yaml,
                true, // generated
                false,
                call.ctx.domain_root_account.id,
                None,
                &MessageMediaExtras::default(),
                &tags,
                true,
                None,
                now,
            )
            .await.map_err(Fallback::after_write)?;
            inbox_store::touch_conversation(pool, conv_id, now).await?;
        }
    }

    let conv = inbox_store::find_conversation(pool, conv_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let cp = inbox_store::find_participant(pool, me, conv_id, true)
        .await?
        .unwrap_or(cp);
    let msgs_wt = inbox_store::participant_messages(pool, conv_id, me).await?;
    let first_msg: Vec<ConversationMessageRow> = msgs_wt
        .first()
        .map(|m| vec![msg_from_with_tags(m)])
        .unwrap_or_default();

    render_single_cp(&call, pool, &cp, &conv, &spec, None, Some(&first_msg), None)
        .await
        .map_err(crate::api::Fallback::after_write)
}

// ---------------------------------------------------------------------------
// 8. POST /api/v1/conversations/:id/remove_messages (`conversations#remove_messages`)
// ---------------------------------------------------------------------------

pub async fn remove_messages(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let Some(conv_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    let Some(mut cp) = inbox_store::find_participant(pool, me, conv_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let spec = match infer_scope(&call).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    if !call.params.has("remove") {
        return Ok(axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT));
    }
    let remove_ids: Vec<i64> = param_array(&call.params, "remove")
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .collect();
    let old_ws = cp.workflow_state.clone();
    let zone = request_zone(pool, me, call.ctx.domain_root_account.id).await?;
    let now = call.ctx.clock.now_naive();

    inbox_store::soft_delete_message_participants(pool, conv_id, me, Some(&remove_ids), now)
        .await?;
    // "if the only messages left are generated ones ... delete those too"
    let left = inbox_store::participant_messages(pool, conv_id, me).await?;
    if !left.iter().any(|m| !m.generated.unwrap_or(false)) {
        inbox_store::soft_delete_message_participants(pool, conv_id, me, None, now).await?;
    }
    recalculate_cached_data(pool, &mut cp, conv.private_hash.is_some(), true, true, true).await?;

    let remaining = inbox_store::participant_messages(pool, conv_id, me).await?;
    if remaining.is_empty() {
        cp.last_message_at = None;
    }

    let cp = inbox_store::save_participant(pool, &cp, now).await?;
    if old_ws == "unread" && cp.workflow_state != "unread" {
        inbox_store::bump_unread_count(pool, me, -1, now).await?;
    }
    // `remove_or_delete_messages` ends with `StreamItem.generate_or_update(conversation)`
    regenerate_stream_item(pool, conv_id, &zone, now).await?;

    render_single_cp(&call, pool, &cp, &conv, &spec, None, None, None)
        .await
        .map_err(crate::api::Fallback::after_write)
}

// ---------------------------------------------------------------------------
// 9. POST /api/v1/conversations/mark_all_as_read (`conversations#mark_all_as_read`)
// ---------------------------------------------------------------------------

pub async fn mark_all_as_read(call: Call, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    inbox_store::mark_all_as_read(call.ctx.app.db.default_pool(), login.user.id).await?;
    Ok(call.json(json!({})))
}

// ---------------------------------------------------------------------------
// 10. GET /api/v1/conversations/batches (`conversations#batches`)
// ---------------------------------------------------------------------------

pub async fn batches(call: Call, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let all = inbox_store::in_progress_batches(pool, login.user.id).await?;
    let page = Page::from_params(&call.params, all.len()).ok_or(Fallback::INVALID_PAGE)?;
    let now = call.ctx.clock.now_naive();
    let mut out = Vec::new();
    for b in page.slice(&all) {
        out.push(conversation_batch_json(&call, pool, login.user.id, b, now).await?);
    }
    let base_url = format!("{}/api/v1/conversations/batches", call.origin);
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ---------------------------------------------------------------------------
// 11. PUT /api/v1/conversations (`conversations#batch_update`)
// ---------------------------------------------------------------------------

pub async fn batch_update(call: Call, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    let Some(Param::List(ids)) = params.value("conversation_ids") else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "conversation_ids not specified" }),
        ));
    };
    if ids.len() > 500 {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "conversation batch size limit (500) exceeded" }),
        ));
    }
    let Some(event) = params.get("event").filter(|s| !s.is_empty()) else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "event not specified" }),
        ));
    };
    const ALLOWED_EVENTS: &[&str] = &[
        "mark_as_read",
        "mark_as_unread",
        "star",
        "unstar",
        "archive",
        "destroy",
    ];
    if !ALLOWED_EVENTS.contains(&event) {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "invalid event" }),
        ));
    }

    // ConversationParticipant.batch_update (`app/models/conversation_participant.rb:614`)
    // The job receives the original parameter types. A nested hash is
    // ActionController::Parameters, whose encode_with raises after the
    // Progress is saved (config/initializers/strong_parameters.rb).
    let conv_ids = ids.iter().map(job_param).collect::<Option<Vec<_>>>();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let mut progress = canvas_jobs::progress::create(
        &mut tx,
        "conversation_batch_update",
        "User",
        me,
        conv_ids.as_ref().map(|_| me),
        now,
    )
    .await?;
    progress.completion = Some(0.0);

    let Some(conv_ids) = conv_ids else {
        inbox_store::update_progress_completion_and_job(&mut tx, progress.id, 0.0, None, now)
            .await.map_err(Fallback::after_write)?;
        tx.commit().await.map_err(Fallback::after_write)?;
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "RuntimeError",
            message: "Strong parameters should not be dumped to YAML".into(),
        }));
    };

    let update_params = canvas_jobs::ruby::RubyValue::HashWithIndifferentAccess(vec![(
        canvas_jobs::ruby::RubyValue::Str("event".into()),
        canvas_jobs::ruby::RubyValue::Str(event.to_string()),
    )]);
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_class(
            "ConversationParticipant",
            "do_batch_update",
        )
        .sender(if call.ctx.app.test_mode {
            canvas_jobs::ruby::Sender::SelfObject
        } else {
            canvas_jobs::ruby::Sender::Bypass
        })
        .arg(canvas_jobs::ruby::RubyValue::ActiveRecord {
            class: "Progress".into(),
            id: progress.id,
        })
        .arg(canvas_jobs::ruby::RubyValue::ActiveRecord {
            class: "User".into(),
            id: me,
        })
        .arg(canvas_jobs::ruby::RubyValue::Array(conv_ids))
        .arg(update_params),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let enq = canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    let dj_id = enq.id().map(|id| id.to_string());
    inbox_store::update_progress_completion_and_job(
        &mut tx,
        progress.id,
        0.0,
        dj_id.as_deref(),
        now,
    )
    .await?;
    progress.delayed_job_id = dj_id;
    tx.commit().await?;
    Ok(call.enc.render(StatusCode::OK, progress.json(None, &call.origin)))
}

// ---------------------------------------------------------------------------
// 12. DELETE /api/v1/conversations/:id/delete_for_all (`conversations#delete_for_all`)
// ---------------------------------------------------------------------------

pub async fn delete_for_all(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin)],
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
    let now = call.ctx.clock.now_naive();
    let allowed = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            facts
                .accounts
                .get(&AccountId(site_admin))
                .is_some_and(|sa| p.grants(sa, Some(UserId(me)), "manage_students"))
        })
        .await?;
    if !allowed {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let Some(conv_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if inbox_store::find_conversation(pool, conv_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    inbox_store::delete_conversation_for_all(pool, conv_id).await?;
    Ok(call.json(json!({})))
}

// ---------------------------------------------------------------------------
// 13. GET /api/v1/conversations/deleted (`conversations#deleted_index`)
// ---------------------------------------------------------------------------

pub async fn deleted_index(call: Call, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    if !inbox_store::user_is_site_admin(pool, me, site_admin).await? {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let user_ids: Vec<i64> = param_array(&call.params, "user_id")
        .iter()
        .filter_map(|s| parse_local_id(s).ok().flatten())
        .collect();
    let conv_id: Option<i64> = match call.params.get("conversation_id") {
        Some(raw) if !raw.is_empty() => {
            let Some(cid) = parse_local_id(raw)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            if inbox_store::find_conversation(pool, cid).await?.is_none() {
                return Ok(call.error(ApiError::NotFound));
            }
            Some(cid)
        }
        _ => None,
    };

    // `where(deleted_at: ...params["deleted_before"])` casts with the column
    // type, in UTC; a nil bound matches nothing
    let deleted_before = match call.params.get("deleted_before") {
        Some(s) => Some(crate::time_parse::db_cast(s)?),
        None => None,
    };
    let deleted_after = call.params.get("deleted_after");

    let all = inbox_store::query_deleted_messages(
        pool,
        &user_ids,
        conv_id,
        deleted_before,
        deleted_after,
    )
    .await?;
    let page = Page::from_params(&call.params, all.len()).ok_or(Fallback::INVALID_PAGE)?;
    let mut out = Vec::new();
    for row in page.slice(&all) {
        out.push(deleted_conversation_json(&call, pool, me, row).await?);
    }
    let base_url = format!("{}/api/v1/conversations/deleted", call.origin);
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ---------------------------------------------------------------------------
// 14. PUT /api/v1/conversations/restore (`conversations#restore_message`)
// ---------------------------------------------------------------------------

pub async fn restore_message(call: Call, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    if !inbox_store::user_is_site_admin(pool, me, site_admin).await? {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let Some(msg_id_raw) = call.params.get("message_id").filter(|s| !s.is_empty()) else {
        return Ok(render_error(&call, "message_id", "required", StatusCode::BAD_REQUEST));
    };
    let Some(user_id_raw) = call.params.get("user_id").filter(|s| !s.is_empty()) else {
        return Ok(render_error(&call, "user_id", "required", StatusCode::BAD_REQUEST));
    };
    let Some(conv_id_raw) = call.params.get("conversation_id").filter(|s| !s.is_empty()) else {
        return Ok(render_error(&call, "conversation_id", "required", StatusCode::BAD_REQUEST));
    };

    let Some(conv_id) = parse_local_id(conv_id_raw)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(user_id) = parse_local_id(user_id_raw)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(msg_id) = parse_local_id(msg_id_raw)? else {
        return Ok(call.error(ApiError::NotFound));
    };

    if inbox_store::find_conversation(pool, conv_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let now = call.ctx.clock.now_naive();
    let restored_ids =
        inbox_store::restore_message_participant(pool, user_id, conv_id, msg_id, now).await?;
    let msgs = inbox_store::find_messages_by_ids(pool, &restored_ids).await?;
    let mut out = Vec::with_capacity(msgs.len());
    for m in &msgs {
        out.push(conversation_message_json(&call, pool, me, m).await?);
    }
    Ok(call.json(Value::Array(out)))
}

#[allow(dead_code)]
fn _unused(_: &AccountBrief, _: &str) {
    let _ = strip_json;
}
