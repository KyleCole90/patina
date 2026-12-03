//! `ConversationsController` JSON actions:
//! `index`, `show`, `create`, `update`, `destroy`, `add_message`,
//! `add_recipients`, `remove_messages`, `mark_all_as_read`, `batches`,
//! `batch_update`, `delete_for_all`, `deleted_index`, `restore_message`.

use std::collections::{HashMap, HashSet};

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::inbox_store::{
    self, AccountBrief, ConversationMessageRow, ConversationMessageWithTags,
    ConversationParticipantRow, ConversationRow, ConversationScope, FilterMode,
    MessageParticipantInsert, ParticipantUserRow, UserBrief,
};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::address_book::{AddressBook, parse_context_recipient, partition_recipients};
use super::serialize::{
    ConvJsonOpts, conversation_batch_json, conversation_json, conversation_message_json,
    current_context_strings, deleted_conversation_json, msg_from_with_tags, parse_context_tags,
    replies_locked_for, user_conversation_context_codes,
};
use super::{
    Outcome, include_list, param_array, param_bool, parse_local_id, private_hash_for,
    render_error, require_inbox_user, str_to_bool, strip_json,
};
use crate::api::{self, ApiError, Call, Fallback, Page, Param, Params};
use crate::policy_flags::PolicyFlags;

// ---------------------------------------------------------------------------
// Shared scope / filter / visibility helpers
// ---------------------------------------------------------------------------

struct ScopeSpec {
    scope: ConversationScope,
    filters: Vec<String>,
    filter_mode: FilterMode,
    /// `Some(sorted_ids)` when masquerading as a non-site-admin: every comma-separated
    /// root account ID in `conversation_participants.root_account_ids` must appear in
    /// order as a subsequence of `sorted_ids` (`ConversationParticipant.for_masquerading_user`).
    masquerade_roots: Option<Vec<i64>>,
}

/// `ConversationParticipant.for_masquerading_user(masquerading_user, user_being_viewed)`.
async fn masquerade_allowed_roots(call: &Call) -> Result<Option<Vec<i64>>, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(None);
    };
    let Some(real) = login.real.as_ref() else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    let real_id = real.user.id;
    let me = login.user.id;
    let scope = GroupScope {
        users: vec![UserId(real_id), UserId(me)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    // Site admins can see everything
    if facts
        .account_users
        .iter()
        .any(|au| au.user == UserId(real_id) && au.active && au.account == facts.site_admin)
    {
        return Ok(None);
    }
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(facts.site_admin.0),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
    let now = call.ctx.clock.now_naive();
    let mut candidate_roots: Vec<AccountId> = facts
        .user_accounts
        .iter()
        .filter(|(u, _, _)| *u == UserId(real_id) || *u == UserId(me))
        .filter_map(|(_, a, _)| {
            let acct = facts.accounts.get(a)?;
            (acct.parent.is_none() && acct.active).then_some(*a)
        })
        .collect();
    candidate_roots.sort_unstable_by_key(|a| a.0);
    candidate_roots.dedup();
    let allowed_local: Vec<i64> = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            candidate_roots
                .iter()
                .filter_map(|&aid| {
                    let acct = facts.accounts.get(&aid)?;
                    p.grants(acct, Some(UserId(real_id)), "become_user")
                        .then_some(aid.0)
                })
                .collect()
        })
        .await?;
    let base = canvas_db::default_shard_id(pool).await? * 10_000_000_000_000i64;
    let mut ids: Vec<i64> = Vec::with_capacity(allowed_local.len() * 2);
    for id in allowed_local {
        ids.push(id);
        ids.push(base + id);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(Some(ids))
}

fn matches_masquerade_roots(root_account_ids: Option<&str>, allowed: &[i64]) -> bool {
    let Some(csv) = root_account_ids.filter(|s| !s.is_empty()) else {
        return false;
    };
    let mut pos = 0usize;
    for part in csv.split(',') {
        let Ok(id) = part.parse::<i64>() else {
            return false;
        };
        match allowed[pos..].iter().position(|&a| a == id) {
            Some(idx) => pos += idx + 1,
            None => return false,
        }
    }
    true
}

async fn infer_scope(call: &Call) -> Result<Result<ScopeSpec, Response>, Fallback> {
    let filter_mode = match call.params.get("filter_mode") {
        None | Some("") | Some("or") => FilterMode::Or,
        Some("and") => FilterMode::And,
        Some(_) => return Ok(Err(render_error(call, "filter_mode", "invalid", StatusCode::BAD_REQUEST))),
    };
    let scope = match call.params.get("scope") {
        Some("unread") => ConversationScope::Unread,
        Some("starred") => ConversationScope::Starred,
        Some("sent") => ConversationScope::Sent,
        Some("archived") => ConversationScope::Archived,
        _ => ConversationScope::Inbox,
    };
    let raw_filters = param_array(&call.params, "filter");
    // Resolve `uuid:<uuid>`? Wait: `conversations#index` docs mention uuid: in filter, check for it
    for f in &raw_filters {
        if f.starts_with("uuid:") {
            return Err(Fallback("uuid filter in conversations"));
        }
        // Check cross-shard ids in filters (`course_10000000000001`)
        if let Some(rest) = f
            .strip_prefix("course_")
            .or_else(|| f.strip_prefix("group_"))
            .or_else(|| f.strip_prefix("section_"))
            .or_else(|| f.strip_prefix("user_"))
        {
            if let Some(gid) = canvas_core::id::GlobalId::parse(rest) {
                if gid.shard() != 0 {
                    return Err(Fallback("cross-shard filter id"));
                }
            }
        }
    }
    let masquerade_roots = masquerade_allowed_roots(call).await?;
    Ok(Ok(ScopeSpec {
        scope,
        filters: raw_filters,
        filter_mode,
        masquerade_roots,
    }))
}

async fn infer_visibility(
    pool: &PgPool,
    user_id: i64,
    spec: &ScopeSpec,
    conversation_ids: &[i64],
) -> Result<HashSet<i64>, Fallback> {
    if conversation_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut rows = inbox_store::list_conversation_participants(
        pool,
        user_id,
        spec.scope,
        &spec.filters,
        spec.filter_mode,
        false,
        Some(conversation_ids),
    )
    .await?;
    if let Some(allowed) = &spec.masquerade_roots {
        rows.retain(|r| matches_masquerade_roots(r.root_account_ids.as_deref(), allowed));
    }
    Ok(rows.into_iter().map(|r| r.conversation_id).collect())
}

fn include_private_enrollments(call: &Call) -> bool {
    if call.params.has("include_private_conversation_enrollments") {
        call.params.boolean("include_private_conversation_enrollments")
    } else {
        call.ctx.api
    }
}

fn include_beta(params: &Params) -> bool {
    match params.value("include_beta") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => false,
        Some(_) => true,
    }
}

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
        .ok_or(Fallback("root account row"))?;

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
    let page = Page::from_params(&call.params, all_cps.len()).ok_or(Fallback("invalid page"))?;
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

    // auto_mark_as_read?
    let auto_mark = param_bool(&call.params, "auto_mark_as_read", call.ctx.api);
    if cp.workflow_state == "unread" && auto_mark {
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

    let msgs_wt = inbox_store::participant_messages(pool, conv_id, me).await?;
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
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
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

/// `conversations#create`; `graphql` is the `CreateConversation` mutation,
/// which doesn't mark bulk messages `automated` and goes async whenever
/// the batch has more recipients than `max_group_conversation_size`.
pub async fn create_with(call: Call, lang: Option<String>, graphql: bool) -> Outcome {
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
    let params = &call.params;

    let forwarded_ids_raw = param_array(params, "forwarded_message_ids");

    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;

    // Check flags that alter create side-effects
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root.id),
        local: call.ctx.app.test_mode,
    };
    let sa_target = Target::load(&fenv, ContextRef::Account(site_admin))
        .await?
        .ok_or(Fallback("site_admin flag target"))?;
    if fenv.feature_enabled(&sa_target, "inbox_settings").await? {
        return Err(Fallback("inbox_settings feature flag (OOO auto-response)"));
    }
    let root_target = Target::load(&fenv, ContextRef::Account(root.id))
        .await?
        .ok_or(Fallback("root flag target"))?;
    if fenv.feature_enabled(&root_target, "restrict_student_access").await? {
        return Err(Fallback("restrict_student_access feature flag"));
    }

    // Raw recipients param
    let raw_recipients: Vec<String> = match params.value("recipients") {
        None | Some(Param::Null) => vec![],
        Some(Param::List(items)) => {
            let mut v = Vec::with_capacity(items.len());
            for item in items {
                match item.text() {
                    Some(t) => v.push(t.to_string()),
                    None => {
                        return Ok(render_error(
                            &call,
                            "recipients",
                            "invalid",
                            StatusCode::BAD_REQUEST,
                        ));
                    }
                }
            }
            v
        }
        Some(other) => match other.text() {
            Some(s) if !s.trim().is_empty() => s.split(',').map(str::to_string).collect(),
            _ => vec![],
        },
    };
    if raw_recipients.is_empty() {
        return Ok(render_error(&call, "recipients", "blank", StatusCode::BAD_REQUEST));
    }

    let group_conversation = params.boolean("group_conversation");
    let bulk_message = params.boolean("bulk_message");
    let automated = bulk_message && !graphql;
    let force_new = params.boolean("force_new");

    // Normalize recipients (`ConversationsHelper#normalize_recipients`)
    let mut ab = AddressBook::load(&call, me, &[], &[]).await?;
    let recipients = match normalize_recipients(
        &call,
        pool,
        &mut ab,
        me,
        &raw_recipients,
        params.get("context_code"),
        params.get("from_conversation_id"),
        group_conversation,
        bulk_message,
        site_admin,
    )
    .await?
    {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };

    if recipients.is_empty() {
        return Ok(render_error(&call, "recipients", "invalid", StatusCode::BAD_REQUEST));
    }
    let body = params.get("body").unwrap_or("");
    if body.trim().is_empty() {
        return Ok(render_error(&call, "body", "blank", StatusCode::BAD_REQUEST));
    }

    // Validate `context_code`
    let mut context_type: Option<String> = None;
    let mut context_id: Option<i64> = None;
    let mut context_root_account_id: Option<i64> = None;
    let mut extra_group_parent_tag: Option<String> = None;
    if let Some(ctx_code) = params.get("context_code").filter(|s| !s.trim().is_empty()) {
        match validate_create_context(&call, pool, me, ctx_code, &recipients, site_admin).await? {
            Ok((ct, cid, raid, parent_tag)) => {
                context_type = Some(ct);
                context_id = Some(cid);
                context_root_account_id = raid;
                extra_group_parent_tag = parent_tag;
            }
            Err(res) => return Ok(res),
        }
    }

    // Check `send_messages_all` on `course_N` / `course_N_students` / `course_N_observers`
    for r in &raw_recipients {
        if let Some(rest) = r.strip_prefix("course_") {
            let (cid_s, sub) = match rest.find('_') {
                Some(i) => (&rest[..i], Some(&rest[i + 1..])),
                None => (rest, None),
            };
            if cid_s.bytes().all(|b| b.is_ascii_digit())
                && !cid_s.is_empty()
                && matches!(sub, None | Some("students") | Some("observers"))
            {
                let cid = cid_s.parse::<i64>().unwrap_or(0);
                if !course_grants_right(&call, pool, me, cid, "send_messages_all", site_admin).await?
                {
                    return Ok(render_error(
                        &call,
                        "recipients",
                        "restricted by role",
                        StatusCode::BAD_REQUEST,
                    ));
                }
            }
        }
    }

    // Validate subject length (<= 255)
    let subject = params.get("subject").map(str::to_string);
    if let Some(ref subj) = subject {
        if subj.chars().count() > 255 {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": {
                        "subject": [{
                            "attribute": "subject",
                            "message": "is too long (maximum is 255 characters)",
                            "type": "too_long"
                        }]
                    }
                }),
            ));
        }
    }

    let batch_private_messages = !group_conversation && recipients.len() > 1;
    let batch_group_messages = (group_conversation && bulk_message) || force_new;

    let max_group_size: usize = canvas_db::settings::get(pool, "max_group_conversation_size")
        .await?
        .map_or(100, |v| crate::api::paginate::ruby_to_i(&v).max(0) as usize);
    if !batch_group_messages && recipients.len() > max_group_size {
        return Ok(render_error(
            &call,
            "recipients",
            "too many for group conversation",
            StatusCode::BAD_REQUEST,
        ));
    }

    let is_async_batch =
        (batch_private_messages || batch_group_messages)
            && (params.get("mode") == Some("async") || (graphql && recipients.len() > max_group_size));

    // Validate forwarded_message_ids
    let (forwarded_ids_str, fwd_has_att, fwd_has_media) =
        validate_forwarded_messages(pool, me, &forwarded_ids_raw).await?;

    // Infer tags (`ConversationsHelper#infer_tags`)
    let tags = infer_tags(
        pool,
        &param_array(params, "tags"),
        &raw_recipients,
        &param_array(params, "context_code"),
    )
    .await?;

    let now = call.ctx.clock.now_naive();
    let extras = resolve_message_media_and_attachments(
        pool,
        me,
        root.id,
        &param_array(params, "attachment_ids"),
        params.get("media_comment_id"),
        params.get("media_comment_type"),
        fwd_has_att,
        fwd_has_media,
        now,
    )
    .await?;
    let me_admin = inbox_store::user_has_active_account_user(pool, me).await?;
    let inc_uuid = include_list(params).iter().any(|s| s == "uuid");
    let inc_priv = include_private_enrollments(&call);

    if batch_private_messages || batch_group_messages {
        // Synchronous ConversationBatch creation + delivery
        let root_id_str = root.id.to_string();
        let root_msg = inbox_store::insert_conversation_message(
            pool,
            None,
            me,
            body,
            false,
            automated,
            Some("Account"),
            Some(root.id),
            forwarded_ids_str.as_deref(),
            extras.attachment_ids_csv.as_deref(),
            extras.media_comment_id.as_deref(),
            extras.media_comment_type.as_deref(),
            extras.has_attachments,
            extras.has_media_objects,
            Some(&root_id_str),
            now,
        )
        .await?;
        inbox_store::insert_message_attachment_associations(
            pool,
            root_msg.id,
            &extras.attachment_ids,
            now,
        )
        .await?;

        let rec_ids_csv = recipients
            .iter()
            .map(|u| u.id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let tags_csv = tags.join(",");

        let batch = inbox_store::create_conversation_batch(
            pool,
            me,
            root_msg.id,
            &rec_ids_csv,
            &tags_csv,
            context_type.as_deref(),
            context_id,
            subject.as_deref(),
            batch_group_messages,
            if is_async_batch { "created" } else { "sending" },
            now,
        )
        .await?;

        if is_async_batch {
            let default_shard = canvas_db::default_shard_id(pool).await?;
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record(
                    "ConversationBatch",
                    batch.id,
                    "deliver",
                )
                .kwarg("update_progress", canvas_jobs::ruby::RubyValue::Bool(true)),
            );
            let opts = canvas_jobs::ruby::RubyOptions {
                shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            let mut conn = pool.acquire().await?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
            let mut resp = call.enc.render(StatusCode::ACCEPTED, json!([]));
            if let Ok(hv) = HeaderValue::from_str(&batch.id.to_string()) {
                resp.headers_mut().insert(
                    header::HeaderName::from_static("x-conversation-batch-id"),
                    hv,
                );
            }
            return Ok(resp);
        }

        let mut cp_ids: Vec<i64> = Vec::with_capacity(recipients.len());
        let mut created_msg_ids: Vec<String> = Vec::with_capacity(recipients.len());
        for rec in &recipients {
            let mut uids = vec![me];
            if rec.id != me {
                uids.push(rec.id);
            }
            let conv = initiate_conversation(
                pool,
                &uids,
                !batch_group_messages,
                subject.as_deref(),
                context_type.as_deref(),
                context_id,
                context_root_account_id,
                extra_group_parent_tag.as_deref(),
                now,
            )
            .await?;
            let msg = add_message_to_conversation(
                pool,
                &conv,
                me,
                body,
                false,
                automated,
                root.id,
                forwarded_ids_str.as_deref(),
                &extras,
                &tags,
                false, // update_for_sender: false
                None,  // only_users: None
                now,
            )
            .await?;
            created_msg_ids.push(msg.id.to_string());
            if let Some(cp) = inbox_store::find_participant(pool, me, conv.id, true).await? {
                cp_ids.push(cp.id);
            }
        }
        inbox_store::finish_conversation_batch(
            pool,
            batch.id,
            "sent",
            &created_msg_ids.join(","),
            now,
        )
        .await?;

        let cps = inbox_store::find_participants_by_ids(pool, &cp_ids).await?;
        let conv_ids: Vec<i64> = cps.iter().map(|c| c.conversation_id).collect();
        let convs_map: HashMap<i64, ConversationRow> =
            inbox_store::find_conversations(pool, &conv_ids)
                .await?
                .into_iter()
                .map(|c| (c.id, c))
                .collect();
        let part_rows = inbox_store::preload_participants(pool, &conv_ids).await?;
        let mut parts_by_conv: HashMap<i64, Vec<ParticipantUserRow>> = HashMap::new();
        for pr in part_rows {
            parts_by_conv.entry(pr.conversation_id).or_default().push(pr);
        }
        let lma_ids: Vec<i64> = cps
            .iter()
            .filter(|c| c.last_message_at.is_some())
            .map(|c| c.conversation_id)
            .collect();
        let latest_map: HashMap<i64, ConversationMessageWithTags> =
            inbox_store::preload_latest_messages(pool, me, &lma_ids, None)
                .await?
                .into_iter()
                .filter_map(|m| m.conversation_id.map(|cid| (cid, m)))
                .collect();
        let vla_ids: Vec<i64> = cps
            .iter()
            .filter(|c| c.visible_last_authored_at.is_some())
            .map(|c| c.conversation_id)
            .collect();
        let latest_auth_map: HashMap<i64, ConversationMessageWithTags> =
            inbox_store::preload_latest_messages(pool, me, &vla_ids, Some(me))
                .await?
                .into_iter()
                .filter_map(|m| m.conversation_id.map(|cid| (cid, m)))
                .collect();
        let vis_set = infer_visibility(pool, me, &spec, &conv_ids).await?;

        let mut ab_opt = Some(ab);
        let mut out = Vec::with_capacity(cps.len());
        for cp in &cps {
            let Some(conv) = convs_map.get(&cp.conversation_id) else {
                continue;
            };
            let parts = parts_by_conv
                .get(&cp.conversation_id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let opts = ConvJsonOpts {
                include_participant_avatars: false,
                include_participant_uuid: inc_uuid,
                include_participant_contexts: false,
                include_indirect_participants: false,
                include_private_enrollments: inc_priv,
                include_context_name_inside: false,
                include_context_name_after: false,
                include_reply_permission_check: false,
                include_beta: false,
                include_submissions: false,
                visible: vis_set.contains(&cp.conversation_id),
                messages: None,
            };
            out.push(
                conversation_json(
                    &call,
                    pool,
                    cp,
                    conv,
                    parts,
                    latest_map.get(&cp.conversation_id),
                    latest_auth_map.get(&cp.conversation_id),
                    &mut ab_opt,
                    &root,
                    me_admin,
                    &opts,
                )
                .await?,
            );
        }
        return Ok(call.enc.render(StatusCode::CREATED, Value::Array(out)));
    }

    // Single conversation (private or group)
    let mut uids = vec![me];
    for r in &recipients {
        if !uids.contains(&r.id) {
            uids.push(r.id);
        }
    }
    let conv = initiate_conversation(
        pool,
        &uids,
        !group_conversation,
        subject.as_deref(),
        context_type.as_deref(),
        context_id,
        context_root_account_id,
        extra_group_parent_tag.as_deref(),
        now,
    )
    .await?;
    let msg = add_message_to_conversation(
        pool,
        &conv,
        me,
        body,
        false,
        false,
        root.id,
        forwarded_ids_str.as_deref(),
        &extras,
        &tags,
        false, // update_for_sender: false
        None,
        now,
    )
    .await?;

    let conv = inbox_store::find_conversation(pool, conv.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let cp = inbox_store::find_participant(pool, me, conv.id, true)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let parts = inbox_store::preload_participants(pool, &[conv.id]).await?;
    let latest_vec = if cp.last_message_at.is_some() {
        inbox_store::preload_latest_messages(pool, me, &[conv.id], None).await?
    } else {
        vec![]
    };
    let latest_auth_vec = if cp.visible_last_authored_at.is_some() {
        inbox_store::preload_latest_messages(pool, me, &[conv.id], Some(me)).await?
    } else {
        vec![]
    };
    let vis_set = infer_visibility(pool, me, &spec, &[conv.id]).await?;

    let mut ab_opt = Some(ab);
    let msgs_slice = [msg];
    let opts = ConvJsonOpts {
        include_participant_avatars: true,
        include_participant_uuid: inc_uuid,
        include_participant_contexts: true,
        include_indirect_participants: true,
        include_private_enrollments: inc_priv,
        include_context_name_inside: false,
        include_context_name_after: false,
        include_reply_permission_check: false,
        include_beta: false,
        include_submissions: false,
        visible: vis_set.contains(&conv.id),
        messages: Some(&msgs_slice),
    };
    let val = conversation_json(
        &call,
        pool,
        &cp,
        &conv,
        &parts,
        latest_vec.first(),
        latest_auth_vec.first(),
        &mut ab_opt,
        &root,
        me_admin,
        &opts,
    )
    .await?;
    Ok(call.enc.render(StatusCode::CREATED, Value::Array(vec![val])))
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
    if !call.params.has("conversation") {
        return Err(Fallback("missing conversation param on update"));
    }

    let old_ws = cp.workflow_state.clone();
    let is_private = conv.private_hash.is_some();

    // 1. subscribed= runs BEFORE workflow_state= (`ConversationParticipant#update`)
    if let Some(sub_str) = call.params.get("conversation[subscribed]") {
        let new_sub = str_to_bool(sub_str);
        if !is_private {
            let old_sub = cp.subscribed.unwrap_or(true);
            cp.subscribed = Some(new_sub);
            if new_sub != old_sub {
                if new_sub {
                    let old_lma = cp.last_message_at;
                    recalculate_cached_data(pool, &mut cp, is_private, false, false, false).await?;
                    if cp.last_message_at != old_lma
                        && cp.last_message_at.zip(old_lma).is_some_and(|(a, b)| a > b)
                    {
                        cp.workflow_state = "unread".into();
                    }
                } else if cp.workflow_state == "unread" {
                    cp.workflow_state = "read".into();
                }
            }
        }
    }

    // 2. workflow_state
    if let Some(ws) = call.params.get("conversation[workflow_state]") {
        if !matches!(ws, "read" | "unread" | "archived") {
            return Err(Fallback("invalid workflow_state on update"));
        }
        cp.workflow_state = ws.to_string();
    }

    // 3. starred
    if let Some(st) = call.params.get("conversation[starred]") {
        cp.label = if str_to_bool(st) {
            Some("starred".into())
        } else {
            None
        };
    }

    let now = call.ctx.clock.now_naive();
    let cp = inbox_store::save_participant(pool, &cp, now).await?;
    if old_ws != cp.workflow_state && (old_ws == "unread" || cp.workflow_state == "unread") {
        let delta = if cp.workflow_state == "unread" { 1 } else { -1 };
        inbox_store::bump_unread_count(pool, me, delta, now).await?;
    }

    render_single_cp(&call, pool, &cp, &conv, &spec, None, None)
        .await
        .map_err(crate::api::Fallback::after_write)
}

// ---------------------------------------------------------------------------
// 5. DELETE /api/v1/conversations/:id (`conversations#destroy`)
// ---------------------------------------------------------------------------

pub(crate) use super::stream_items::{check_regenerate_supported, regenerate as regenerate_stream_item};

/// `ConversationParticipant#remove_messages(:all)`.
pub(crate) async fn remove_all_messages(
    pool: &canvas_db::PgPool,
    mut cp: inbox_store::ConversationParticipantRow,
    now: chrono::NaiveDateTime,
) -> Result<inbox_store::ConversationParticipantRow, Fallback> {
    let old_ws = cp.workflow_state.clone();
    inbox_store::soft_delete_message_participants(pool, cp.conversation_id, cp.user_id, None, now).await?;

    cp.tags = Some(String::new());
    if cp.workflow_state == "unread" {
        cp.workflow_state = "read".into();
    }
    cp.message_count = Some(0);
    cp.last_message_at = None;
    cp.has_attachments = false;
    cp.has_media_objects = false;
    cp.label = None;
    cp.visible_last_authored_at = None;

    let cp = inbox_store::save_participant(pool, &cp, now).await?;
    if old_ws == "unread" {
        inbox_store::bump_unread_count(pool, cp.user_id, -1, now).await?;
    }
    Ok(cp)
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
    check_regenerate_supported(pool, conv_id, me, call.ctx.domain_root_account.id).await?;
    let now = call.ctx.clock.now_naive();
    let cp = remove_all_messages(pool, cp, now).await?;
    regenerate_stream_item(pool, conv_id, now).await?;

    let spec = ScopeSpec {
        scope: ConversationScope::Inbox,
        filters: vec![],
        filter_mode: FilterMode::Or,
        masquerade_roots: None,
    };
    render_single_cp(&call, pool, &cp, &conv, &spec, Some(false), None)
        .await
        .map_err(crate::api::Fallback::after_write)
}

// ---------------------------------------------------------------------------
// 6. POST /api/v1/conversations/:id/add_message (`conversations#add_message`)
// ---------------------------------------------------------------------------

pub async fn add_message(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let login = match require_inbox_user(&call, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(res) => return Ok(res),
    };
    let spec = match infer_scope(&call).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let Some(conv_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    let Some(_cp) = inbox_store::find_participant(pool, me, conv_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root.id),
        local: call.ctx.app.test_mode,
    };
    let sa_target = Target::load(&fenv, ContextRef::Account(site_admin))
        .await?
        .ok_or(Fallback("site_admin flag target"))?;
    if fenv.feature_enabled(&sa_target, "inbox_settings").await? {
        return Err(Fallback("inbox_settings feature flag (OOO auto-response)"));
    }
    let root_target = Target::load(&fenv, ContextRef::Account(root.id))
        .await?
        .ok_or(Fallback("root flag target"))?;
    if fenv.feature_enabled(&root_target, "restrict_student_access").await? {
        return Err(Fallback("restrict_student_access feature flag"));
    }

    let existing_pids = inbox_store::conversation_participant_user_ids(pool, conv_id).await?;
    let raw_recipients_opt = if params.has("recipients") {
        let v = match params.value("recipients") {
            Some(Param::List(items)) => items
                .iter()
                .filter_map(|p| p.text().map(str::to_string))
                .collect(),
            Some(other) => other
                .text()
                .map(|s| s.split(',').map(str::to_string).collect())
                .unwrap_or_default(),
            None => vec![],
        };
        Some(v)
    } else {
        None
    };

    // Check `replies_locked_for?`
    let raw_rec_ids: Vec<i64> = raw_recipients_opt
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .collect();
    if replies_locked_for(&call, pool, &conv, me, &raw_rec_ids, &existing_pids).await? {
        return Ok(call.error(ApiError::Unauthorized));
    }

    // Check concluded course
    if conv.context_type.as_deref() == Some("Course") {
        if let Some(cid) = conv.context_id {
            if let Some(c) = inbox_store::find_course(pool, cid).await? {
                if c.workflow_state == "completed"
                    && !course_grants_right(&call, pool, me, cid, "read_as_admin", site_admin).await?
                {
                    return Ok(render_error(
                        &call,
                        "workflow_state",
                        "Course concluded, unable to send messages",
                        StatusCode::UNAUTHORIZED,
                    ));
                }
            }
        }
    }

    let body = params.get("body").unwrap_or("");
    if body.trim().is_empty() {
        return Ok(render_error(
            &call,
            "empty_message",
            "Unable to create message without a body",
            StatusCode::BAD_REQUEST,
        ));
    }

    let mut ab = AddressBook::load(&call, me, &[], &[]).await?;
    let normalized_recipients: Option<Vec<UserBrief>> = match raw_recipients_opt {
        None => None,
        Some(raw) => {
            let conv_id_str = conv_id.to_string();
            match normalize_recipients(
                &call,
                pool,
                &mut ab,
                me,
                &raw,
                params.get("context_code"),
                Some(&conv_id_str),
                false,
                false,
                site_admin,
            )
            .await?
            {
                Ok(r) => Some(r),
                Err(res) => return Ok(res),
            }
        }
    };

    // `can_add_participants?`
    if let Some(ref recs) = normalized_recipients {
        let max_group_size: usize = canvas_db::settings::get(pool, "max_group_conversation_size")
            .await?
            .map_or(100, |v| crate::api::paginate::ruby_to_i(&v).max(0) as usize);
        let mut combined: HashSet<i64> = existing_pids.iter().copied().collect();
        for u in recs {
            combined.insert(u.id);
        }
        if combined.len() > max_group_size + 1 {
            return Ok(render_error(
                &call,
                "recipients",
                "Too many participants for group conversation",
                StatusCode::BAD_REQUEST,
            ));
        }

        // `get_invalid_recipients`: student-only sender in an available course
        if conv.context_type.as_deref() == Some("Course") {
            if let Some(cid) = conv.context_id {
                if let Some(c) = inbox_store::find_course(pool, cid).await? {
                    if c.workflow_state == "available" {
                        let is_student = ab.my_enrollments.iter().any(|e| {
                            e.course_id == cid
                                && e.workflow_state == "active"
                                && e.kind == "StudentEnrollment"
                        });
                        let is_instructor = ab.my_enrollments.iter().any(|e| {
                            e.course_id == cid
                                && e.workflow_state == "active"
                                && matches!(
                                    e.kind.as_str(),
                                    "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                                )
                        });
                        let is_admin =
                            course_grants_right(&call, pool, me, cid, "read_as_admin", site_admin)
                                .await?;
                        if is_student && !is_instructor && !is_admin {
                            let valid_ids: HashSet<i64> =
                                inbox_store::course_current_user_ids(pool, cid)
                                    .await?
                                    .into_iter()
                                    .collect();
                            let invalid_names: Vec<String> = recs
                                .iter()
                                .filter(|u| !valid_ids.contains(&u.id))
                                .map(|u| u.name.clone().unwrap_or_default())
                                .collect();
                            if !invalid_names.is_empty() {
                                let formatted = format!(
                                    "[{}]",
                                    invalid_names
                                        .iter()
                                        .map(|n| format!("\"{n}\""))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                );
                                return Ok(render_error(
                                    &call,
                                    "recipients",
                                    &format!(
                                        "The following recipients have no active enrollment in the course, {formatted}, unable to send messages"
                                    ),
                                    StatusCode::UNAUTHORIZED,
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    // Validate `included_messages`
    let included_msgs_raw = param_array(params, "included_messages");
    let included_msg_ids: Option<Vec<i64>> = if params.has("included_messages") {
        let ids: Vec<i64> = included_msgs_raw
            .iter()
            .filter_map(|s| s.parse::<i64>().ok())
            .collect();
        let db_cnt = inbox_store::count_messages_in_conversation(pool, conv_id, &ids).await?;
        if db_cnt as usize != ids.len() {
            return Ok(render_error(
                &call,
                "included_messages",
                "not for this conversation",
                StatusCode::BAD_REQUEST,
            ));
        }
        let user_cnt = inbox_store::count_user_message_participants(pool, me, &ids).await?;
        if user_cnt as usize != ids.len() {
            return Ok(render_error(
                &call,
                "included_messages",
                "not a participant",
                StatusCode::BAD_REQUEST,
            ));
        }
        Some(ids)
    } else {
        None
    };

    // Check `should_process_immediately?`
    let max_imm = canvas_db::settings::get(pool, "max_immediate_conversation_participants")
        .await?
        .map_or(100i64, |v| crate::api::paginate::ruby_to_i(&v));
    if (existing_pids.len() as i64) >= max_imm {
        return Err(Fallback("delayed add_message (> max_immediate_conversation_participants)"));
    }

    let now = call.ctx.clock.now_naive();
    let rec_id_list: Option<Vec<i64>> = normalized_recipients
        .as_ref()
        .map(|rs| rs.iter().map(|u| u.id).collect());

    // read before any write below
    let (forwarded_ids_str, fwd_has_att, fwd_has_media) =
        validate_forwarded_messages(pool, me, &param_array(params, "forwarded_message_ids"))
            .await?;

    // `process_new_message`:
    // 1. Add new participants (no_messages: true) if group conversation
    if let Some(ref rids) = rec_id_list {
        if conv.private_hash.is_none() {
            let existing_set: HashSet<i64> = existing_pids.iter().copied().collect();
            let new_ids: Vec<i64> = rids
                .iter()
                .copied()
                .filter(|id| !existing_set.contains(id))
                .collect();
            if !new_ids.is_empty() {
                inbox_store::add_group_participants(
                    pool,
                    conv_id,
                    me,
                    &new_ids,
                    true,
                    conv.has_attachments,
                    conv.has_media_objects,
                    conv.root_account_ids.as_deref().unwrap_or(""),
                    now,
                )
                .await?;
            }
        }
    }

    // 2. Share `included_messages` with recipients (or all participants)
    if let Some(ref inc_ids) = included_msg_ids {
        for &mid in inc_ids {
            share_existing_message(pool, &conv, mid, me, rec_id_list.as_deref(), now).await?;
        }
    }

    // 3. Infer tags, resolve attachments/media/forwarded_message_ids, & add new message
    let all_pids_now = inbox_store::conversation_participant_user_ids(pool, conv_id).await?;
    let pid_strs: Vec<String> = all_pids_now.iter().map(ToString::to_string).collect();
    let ctx_codes = param_array(params, "context_code");
    let tags = infer_tags(pool, &[], &pid_strs, &ctx_codes).await?;
    let extras = resolve_message_media_and_attachments(
        pool,
        me,
        root.id,
        &param_array(params, "attachment_ids"),
        params.get("media_comment_id"),
        params.get("media_comment_type"),
        fwd_has_att,
        fwd_has_media,
        now,
    )
    .await?;

    let msg = add_message_to_conversation(
        pool,
        &conv,
        me,
        body,
        false,
        false,
        root.id,
        forwarded_ids_str.as_deref(),
        &extras,
        &tags,
        false, // update_for_sender: false
        rec_id_list.as_deref(),
        now,
    )
    .await?;

    let conv = inbox_store::find_conversation(pool, conv_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let cp = inbox_store::find_participant(pool, me, conv_id, true)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let _ = cp.id;

    let msgs = [msg];
    render_single_cp(&call, pool, &cp, &conv, &spec, None, Some(&msgs))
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
    if conv.private_hash.is_some() {
        return Err(Fallback("add_recipients on private conversation"));
    }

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

    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let mut ab = AddressBook::load(&call, me, &[], &[]).await?;
    let recipients = match normalize_recipients(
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
            .await?;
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

    render_single_cp(&call, pool, &cp, &conv, &spec, None, Some(&first_msg))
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
        return Err(Fallback("remove_messages without remove param"));
    }
    let remove_ids: Vec<i64> = param_array(&call.params, "remove")
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .collect();
    let old_ws = cp.workflow_state.clone();
    check_regenerate_supported(pool, conv_id, me, call.ctx.domain_root_account.id).await?;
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
    regenerate_stream_item(pool, conv_id, now).await?;

    render_single_cp(&call, pool, &cp, &conv, &spec, None, None)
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
    let page = Page::from_params(&call.params, all.len()).ok_or(Fallback("invalid page"))?;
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
    let mut conv_ids: Vec<canvas_jobs::ruby::RubyValue> = Vec::with_capacity(ids.len());
    for item in ids {
        let Some(s) = item.text() else {
            return Err(Fallback("non-scalar conversation_id in batch_update"));
        };
        conv_ids.push(canvas_jobs::ruby::RubyValue::Str(s.to_string()));
    }
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let mut progress = canvas_jobs::progress::create(
        &mut tx,
        "conversation_batch_update",
        "User",
        me,
        Some(me),
        now,
    )
    .await?;
    progress.completion = Some(0.0);

    let update_params = canvas_jobs::ruby::RubyValue::Hash(vec![(
        canvas_jobs::ruby::RubyValue::Symbol("event".into()),
        canvas_jobs::ruby::RubyValue::Str(event.to_string()),
    )]);
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_class(
            "ConversationParticipant",
            "do_batch_update",
        )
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
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;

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
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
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

    let deleted_before = parse_optional_timestamp(call.params.get("deleted_before"))?;
    let deleted_after = parse_optional_timestamp(call.params.get("deleted_after"))?;

    let all = inbox_store::query_deleted_messages(
        pool,
        &user_ids,
        conv_id,
        deleted_before,
        deleted_after,
    )
    .await?;
    let page = Page::from_params(&call.params, all.len()).ok_or(Fallback("invalid page"))?;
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
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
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

// ---------------------------------------------------------------------------
// Internal helpers for write operations
// ---------------------------------------------------------------------------

async fn render_single_cp(
    call: &Call,
    pool: &PgPool,
    cp: &ConversationParticipantRow,
    conv: &ConversationRow,
    spec: &ScopeSpec,
    force_visible: Option<bool>,
    messages: Option<&[ConversationMessageRow]>,
) -> Outcome {
    let me = cp.user_id;
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;
    let parts = inbox_store::preload_participants(pool, &[conv.id]).await?;
    let latest_vec = if cp.last_message_at.is_some() {
        inbox_store::preload_latest_messages(pool, me, &[conv.id], None).await?
    } else {
        vec![]
    };
    let latest_auth_vec = if cp.visible_last_authored_at.is_some() {
        inbox_store::preload_latest_messages(pool, me, &[conv.id], Some(me)).await?
    } else {
        vec![]
    };
    let visible = match force_visible {
        Some(v) => v,
        None => infer_visibility(pool, me, spec, &[conv.id])
            .await?
            .contains(&conv.id),
    };
    let me_admin = inbox_store::user_has_active_account_user(pool, me).await?;
    let inc_uuid = include_list(&call.params).iter().any(|s| s == "uuid");

    let mut ab: Option<AddressBook> = None;
    let opts = ConvJsonOpts {
        include_participant_avatars: true,
        include_participant_uuid: inc_uuid,
        include_participant_contexts: true,
        include_indirect_participants: false,
        include_private_enrollments: include_private_enrollments(call),
        include_context_name_inside: false,
        include_context_name_after: false,
        include_reply_permission_check: false,
        include_beta: false,
        include_submissions: false,
        visible,
        messages,
    };
    let val = conversation_json(
        call,
        pool,
        cp,
        conv,
        &parts,
        latest_vec.first(),
        latest_auth_vec.first(),
        &mut ab,
        &root,
        me_admin,
        &opts,
    )
    .await?;
    Ok(call.json(val))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn normalize_recipients(
    call: &Call,
    pool: &PgPool,
    ab: &mut AddressBook,
    me: i64,
    raw_recipients: &[String],
    context_code: Option<&str>,
    conversation_id_raw: Option<&str>,
    group_conversation: bool,
    bulk_message: bool,
    site_admin: i64,
) -> Result<Result<Vec<UserBrief>, Response>, Fallback> {
    // Convert `uuid:<uuid>` recipients to numeric user IDs
    let uuids: Vec<String> = raw_recipients
        .iter()
        .filter_map(|r| r.strip_prefix("uuid:").map(str::to_string))
        .collect();
    let uuid_map: HashMap<String, i64> = if uuids.is_empty() {
        HashMap::new()
    } else {
        inbox_store::users_by_uuids(pool, &uuids)
            .await?
            .into_iter()
            .collect()
    };
    let resolved: Vec<String> = raw_recipients
        .iter()
        .map(|r| {
            if let Some(u) = r.strip_prefix("uuid:") {
                uuid_map
                    .get(u)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| r.clone())
            } else {
                r.clone()
            }
        })
        .collect();

    // Check cross-shard IDs
    for r in &resolved {
        let num_part = if let Some(p) = parse_context_recipient(r) {
            Some(p.id)
        } else {
            r.parse::<i64>().ok()
        };
        if let Some(id) = num_part {
            if id >= 10_000_000_000_000 {
                return Err(Fallback("cross-shard recipient id"));
            }
        }
    }

    // Load optional `context_code`
    let mut admin_ctx: Option<(String, i64)> = None;
    let mut ctx_str_for_ab: Option<String> = None;
    if let Some(cc) = context_code.filter(|s| !s.is_empty()) {
        if let Some(parsed) = parse_context_recipient(cc) {
            let exists = match parsed.kind.as_str() {
                "course" => inbox_store::find_course(pool, parsed.id).await?.is_some(),
                "section" => inbox_store::find_section(pool, parsed.id).await?.is_some(),
                "group" | "differentiation_tag" => {
                    inbox_store::find_group(pool, parsed.id).await?.is_some()
                }
                _ => false,
            };
            if !exists {
                return Ok(Err(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "ConversationsHelper::InvalidContextError" }),
                )));
            }
            admin_ctx = Some((parsed.kind, parsed.id));
            ctx_str_for_ab = Some(cc.to_string());
        }
    }

    let (user_ids, context_strs) = partition_recipients(&resolved);
    let conv_id = conversation_id_raw
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok());

    // Site admin send_messages relaxes strict_checks
    let site_admin_can_send = {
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
        pflags
            .settle(&fenv, |features| {
                let p = Policy::new(&facts, features, now);
                facts
                    .accounts
                    .get(&AccountId(site_admin))
                    .is_some_and(|sa| p.grants(sa, Some(UserId(me)), "send_messages"))
            })
            .await?
    };

    let mut known: Vec<UserBrief> = Vec::new();
    if !user_ids.is_empty() {
        let uid_set: HashSet<i64> = user_ids.iter().copied().collect();
        if let Some(ref cc) = ctx_str_for_ab {
            let is_admin = match admin_ctx.as_ref() {
                Some((k, id)) if k == "course" => {
                    course_grants_right(call, pool, me, *id, "read_roster", site_admin).await?
                }
                Some((k, id)) if k == "group" => {
                    group_grants_right(call, pool, me, *id, "read_roster", site_admin).await?
                }
                _ => false,
            };
            let entries = ab
                .users_in_context(pool, cc, is_admin, false, true, false)
                .await?;
            for e in entries {
                if uid_set.contains(&e.user.id) {
                    known.push(e.user);
                }
            }
            // Also check course groups the sender belongs to
            if let Some((k, cid)) = admin_ctx.as_ref() {
                if k == "course" {
                    let cgroups = inbox_store::active_groups_in_courses(pool, &[*cid], None).await?;
                    let my_gids: HashSet<i64> = ab.my_current_group_ids.iter().copied().collect();
                    for g in cgroups {
                        if my_gids.contains(&g.id) {
                            let gs = ab
                                .users_in_context(pool, &format!("group_{}", g.id), false, false, true, false)
                                .await?;
                            for e in gs {
                                if uid_set.contains(&e.user.id) && !known.iter().any(|u| u.id == e.user.id) {
                                    known.push(e.user);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            let entries = ab
                .load_messageable_users(pool, &user_ids, None, conv_id, !site_admin_can_send)
                .await?;
            for e in entries {
                known.push(e.user);
            }
        }

        // Include users already participating in `conversation_id`
        if let Some(cid) = conv_id {
            let known_ids: HashSet<i64> = known.iter().map(|u| u.id).collect();
            let unknown: Vec<i64> = user_ids
                .iter()
                .copied()
                .filter(|id| !known_ids.contains(id))
                .collect();
            if !unknown.is_empty() {
                let cp_uids: HashSet<i64> =
                    inbox_store::conversation_participant_user_ids(pool, cid)
                        .await?
                        .into_iter()
                        .collect();
                let add_ids: Vec<i64> = unknown
                    .into_iter()
                    .filter(|id| cp_uids.contains(id))
                    .collect();
                if !add_ids.is_empty() {
                    let extra = inbox_store::users_by_ids(pool, &add_ids).await?;
                    known.extend(extra);
                }
            }
        }
    }

    // Expand context recipients
    for ctxt in &context_strs {
        if let Some(parsed) = parse_context_recipient(ctxt) {
            if parsed.kind == "group" || parsed.kind == "differentiation_tag" {
                if let Some(g) = inbox_store::find_group(pool, parsed.id).await? {
                    if g.non_collaborative {
                        // `grants_any_right?(*GRANULAR_MANAGE_TAGS_PERMISSIONS)`; the
                        // two error cases stay with Rails.
                        let mut may_tag = false;
                        if g.context_type == "Course" {
                            for right in ["manage_tags_add", "manage_tags_manage", "manage_tags_delete"] {
                                if course_grants_right(call, pool, me, g.context_id, right, site_admin).await? {
                                    may_tag = true;
                                    break;
                                }
                            }
                        }
                        if !may_tag || (group_conversation && !bulk_message) {
                            return Err(Fallback("differentiation_tag group recipient"));
                        }
                    }
                }
            }
            let entries = ab
                .users_in_context(pool, ctxt, false, false, true, false)
                .await?;
            for e in entries {
                known.push(e.user);
            }
        }
    }

    // Deduplicate by id, preserving order
    let mut seen: HashSet<i64> = HashSet::new();
    known.retain(|u| seen.insert(u.id));

    // Reject self unless sending solely to self (`@recipients == [current_user] && recipients.one?`)
    if !(known.len() == 1 && known[0].id == me && raw_recipients.len() == 1) {
        known.retain(|u| u.id != me);
    }
    Ok(Ok(known))
}

async fn validate_create_context(
    call: &Call,
    pool: &PgPool,
    me: i64,
    ctx_code: &str,
    recipients: &[UserBrief],
    site_admin: i64,
) -> Result<Result<(String, i64, Option<i64>, Option<String>), Response>, Fallback> {
    if let Some(rest) = ctx_code.strip_prefix("course_") {
        let Some(cid) = parse_local_id(rest)? else {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        };
        let Some(course) = inbox_store::find_course(pool, cid).await? else {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        };
        // Check `missing_right_to_send_any_recipient`
        let admins: HashSet<i64> = inbox_store::course_active_admin_user_ids(pool, cid)
            .await?
            .into_iter()
            .collect();
        let observed: HashSet<i64> = inbox_store::all_observed_student_ids(pool, me)
            .await?
            .into_iter()
            .collect();
        let missing_any = recipients
            .iter()
            .any(|r| !admins.contains(&r.id) && !observed.contains(&r.id));

        let can_send = course_grants_right(call, pool, me, cid, "send_messages", site_admin).await?;
        if missing_any && !can_send {
            let cname = course.name.as_deref().unwrap_or("");
            return Ok(Err(render_error(
                call,
                &format!("Unable to send messages to users in {cname}"),
                "",
                StatusCode::BAD_REQUEST,
            )));
        }
        let my_enrs = inbox_store::user_enrollments_with_course_state(pool, &[me]).await?;
        let has_membership = my_enrs.iter().any(|e| {
            e.course_id == cid
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        });
        if !has_membership && !can_send {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        }
        if course.workflow_state == "completed"
            && !course_grants_right(call, pool, me, cid, "read_as_admin", site_admin).await?
        {
            return Ok(Err(render_error(
                call,
                "Course concluded",
                "Unable to send messages",
                StatusCode::BAD_REQUEST,
            )));
        }
        Ok(Ok(("Course".into(), cid, Some(course.root_account_id), None)))
    } else if let Some(rest) = ctx_code.strip_prefix("group_") {
        let Some(gid) = parse_local_id(rest)? else {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        };
        let Some(group) = inbox_store::find_group(pool, gid).await? else {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        };
        let my_groups = inbox_store::user_group_memberships(pool, &[me]).await?;
        let has_mem = my_groups.iter().any(|g| g.group_id == gid);
        let can_send = group_grants_right(call, pool, me, gid, "send_messages", site_admin).await?;
        if !has_mem && !can_send {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        }
        let (raid, parent_tag) = if group.context_type == "Course" {
            let c = inbox_store::find_course(pool, group.context_id).await?;
            (
                c.map(|c| c.root_account_id),
                Some(format!("course_{}", group.context_id)),
            )
        } else if group.context_type == "Account" {
            let a = inbox_store::find_account(pool, group.context_id).await?;
            (
                a.map(|a| a.root_account_id.filter(|&id| id != 0).unwrap_or(a.id)),
                Some(format!("account_{}", group.context_id)),
            )
        } else {
            (None, None)
        };
        Ok(Ok(("Group".into(), gid, raid, parent_tag)))
    } else if let Some(rest) = ctx_code.strip_prefix("account_") {
        let Some(aid) = parse_local_id(rest)? else {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        };
        let Some(acc) = inbox_store::find_account(pool, aid).await? else {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        };
        if acc.root_account_id != Some(0) {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        }
        let sub_accounts = inbox_store::user_associated_sub_accounts(pool, me, aid).await?;
        let mut accounts = vec![AccountId(aid), AccountId(site_admin)];
        for sa in &sub_accounts {
            accounts.push(AccountId(*sa));
        }
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts,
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
        let valid = pflags
            .settle(&fenv, |features| {
                let p = Policy::new(&facts, features, now);
                facts
                    .accounts
                    .get(&AccountId(aid))
                    .is_some_and(|a| p.grants(a, Some(UserId(me)), "read_roster"))
                    || sub_accounts.iter().any(|sa| {
                        facts
                            .accounts
                            .get(&AccountId(*sa))
                            .is_some_and(|a| p.grants(a, Some(UserId(me)), "read_roster"))
                    })
            })
            .await?;
        if !valid {
            return Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)));
        }
        Ok(Ok(("Account".into(), aid, Some(aid), None)))
    } else {
        Ok(Err(render_error(call, "context_code", "invalid", StatusCode::BAD_REQUEST)))
    }
}

async fn course_grants_right(
    call: &Call,
    pool: &PgPool,
    me: i64,
    course_id: i64,
    right: &str,
    site_admin: i64,
) -> Result<bool, Fallback> {
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        courses: vec![CourseId(course_id)],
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
    let ok = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            facts
                .courses
                .get(&CourseId(course_id))
                .is_some_and(|c| p.grants(c, Some(UserId(me)), right))
        })
        .await?;
    Ok(ok)
}

async fn group_grants_right(
    call: &Call,
    pool: &PgPool,
    me: i64,
    group_id: i64,
    right: &str,
    site_admin: i64,
) -> Result<bool, Fallback> {
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        groups: vec![group_id],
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
    let ok = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            facts
                .group_facts
                .groups
                .get(&group_id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), right))
        })
        .await?;
    Ok(ok)
}

#[derive(Default)]
struct MessageMediaExtras {
    attachment_ids: Vec<i64>,
    attachment_ids_csv: Option<String>,
    media_comment_id: Option<String>,
    media_comment_type: Option<String>,
    has_attachments: bool,
    has_media_objects: bool,
}

#[allow(clippy::too_many_arguments)]
async fn resolve_message_media_and_attachments(
    pool: &PgPool,
    author_id: i64,
    root_account_id: i64,
    raw_att_ids: &[String],
    media_comment_id: Option<&str>,
    media_comment_type: Option<&str>,
    forwarded_has_attachments: bool,
    forwarded_has_media_objects: bool,
    now: NaiveDateTime,
) -> Result<MessageMediaExtras, Fallback> {
    let mut attachment_ids: Vec<i64> = Vec::new();
    let mut attachment_ids_csv: Option<String> = None;
    if !raw_att_ids.is_empty() {
        let parsed: Vec<i64> = raw_att_ids
            .iter()
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .collect();
        let folder_id = inbox_store::get_or_create_conversation_attachments_folder(
            pool,
            author_id,
            root_account_id,
            now,
        )
        .await?;
        let valid =
            inbox_store::filter_user_conversation_attachment_ids(pool, folder_id, &parsed).await?;
        attachment_ids_csv = Some(
            valid
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );
        attachment_ids = valid;
    }

    let mut resolved_mc_id: Option<String> = None;
    let mut resolved_mc_type: Option<String> = None;
    if let (Some(mid), Some(mtype)) = (
        media_comment_id.map(str::trim).filter(|s| !s.is_empty()),
        media_comment_type.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        let mo = match inbox_store::find_media_object_by_media_id(pool, mid).await? {
            Some(existing) => {
                inbox_store::update_media_object_context(pool, existing.id, "User", author_id, now)
                    .await?
            }
            None => {
                inbox_store::create_media_object_for_user(
                    pool,
                    mid,
                    mtype,
                    author_id,
                    root_account_id,
                    now,
                )
                .await?
            }
        };
        resolved_mc_id = Some(mo.media_id);
        resolved_mc_type = mo.media_type;
    }

    let has_attachments = !attachment_ids.is_empty() || forwarded_has_attachments;
    let has_media_objects = resolved_mc_id.is_some() || forwarded_has_media_objects;
    Ok(MessageMediaExtras {
        attachment_ids,
        attachment_ids_csv,
        media_comment_id: resolved_mc_id,
        media_comment_type: resolved_mc_type,
        has_attachments,
        has_media_objects,
    })
}

async fn validate_forwarded_messages(
    pool: &PgPool,
    me: i64,
    raw: &[String],
) -> Result<(Option<String>, bool, bool), Fallback> {
    if raw.is_empty() {
        return Ok((None, false, false));
    }
    let ids: Vec<i64> = raw.iter().filter_map(|s| s.parse::<i64>().ok()).collect();
    let msgs = inbox_store::find_messages_by_ids(pool, &ids).await?;
    let mut conv_ids: Vec<i64> = msgs
        .iter()
        .filter(|m| m.asset_id.is_none())
        .filter_map(|m| m.conversation_id)
        .collect();
    conv_ids.sort_unstable();
    conv_ids.dedup();
    if conv_ids.len() != 1 {
        return Err(Fallback("forwarded_message_ids from != 1 conversation"));
    }
    if inbox_store::find_participant(pool, me, conv_ids[0], true)
        .await?
        .is_none()
    {
        return Err(Fallback("forwarded_message_ids unauthorized"));
    }
    let has_att = msgs.iter().any(|m| m.has_attachments == Some(true));
    let has_media = msgs.iter().any(|m| m.has_media_objects == Some(true));
    Ok((
        Some(
            msgs.iter()
                .map(|m| m.id.to_string())
                .collect::<Vec<_>>()
                .join(","),
        ),
        has_att,
        has_media,
    ))
}

/// `ConversationsHelper#infer_tags` + `SimpleTags.normalize_tags`.
async fn infer_tags(
    pool: &PgPool,
    tags_in: &[String],
    recipients: &[String],
    context_code: &[String],
) -> Result<Vec<String>, Fallback> {
    let mut normalized: Vec<String> = Vec::new();
    for raw in tags_in
        .iter()
        .chain(recipients.iter())
        .chain(context_code.iter())
    {
        if let Some(p) = parse_context_recipient(raw) {
            match p.kind.as_str() {
                "course" | "group" => {
                    let tag = format!("{}_{}", p.kind, p.id);
                    if !normalized.contains(&tag) {
                        normalized.push(tag);
                    }
                }
                "section" => {
                    if let Some(sec) = inbox_store::find_section(pool, p.id).await? {
                        let tag = format!("course_{}", sec.course_id);
                        if !normalized.contains(&tag) {
                            normalized.push(tag);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // For any `group_N` tag, also add its parent context asset string
    let mut extra = Vec::new();
    for t in &normalized {
        if let Some(gid_s) = t.strip_prefix("group_") {
            if let Ok(gid) = gid_s.parse::<i64>() {
                if let Some(g) = inbox_store::find_group(pool, gid).await? {
                    let ptag = format!("{}_{}", g.context_type.to_ascii_lowercase(), g.context_id);
                    if !normalized.contains(&ptag) && !extra.contains(&ptag) {
                        extra.push(ptag);
                    }
                }
            }
        }
    }
    normalized.extend(extra);
    Ok(normalized)
}

#[allow(clippy::too_many_arguments)]
async fn initiate_conversation(
    pool: &PgPool,
    user_ids: &[i64],
    is_private: bool,
    subject: Option<&str>,
    context_type: Option<&str>,
    context_id: Option<i64>,
    context_root_account_id: Option<i64>,
    extra_group_parent_tag: Option<&str>,
    now: NaiveDateTime,
) -> Result<ConversationRow, Fallback> {
    let context_code = match (context_type, context_id) {
        (Some(ct), Some(cid)) => Some(format!("{ct}_{cid}")),
        _ => None,
    };
    let p_hash = if is_private {
        Some(private_hash_for(user_ids, context_code.as_deref()))
    } else {
        None
    };

    if is_private {
        let first_uid = user_ids[0];
        if let Some(ref h) = p_hash {
            if let Some(conv) = inbox_store::find_private_conversation_by_hash(pool, first_uid, h).await? {
                return Ok(conv);
            }
        }
        if let (Some(ct), Some(cid)) = (context_type, context_id) {
            let legacy_hash = private_hash_for(user_ids, None);
            if let Some(conv) =
                inbox_store::find_legacy_private_conversation(pool, first_uid, &legacy_hash, ct, cid)
                    .await?
            {
                return Ok(conv);
            }
        }
    }

    let mut init_tags: Vec<String> = Vec::new();
    if let (Some(ct), Some(cid)) = (context_type, context_id) {
        if ct == "Course" || ct == "Group" {
            init_tags.push(format!("{}_{cid}", ct.to_ascii_lowercase()));
        }
    }
    if let Some(pt) = extra_group_parent_tag {
        if !init_tags.iter().any(|t| t == pt) {
            init_tags.push(pt.to_string());
        }
    }
    let root_acc_csv = context_root_account_id
        .map(|id| id.to_string())
        .unwrap_or_default();

    let conv = inbox_store::create_conversation_with_participants(
        pool,
        p_hash.as_deref(),
        subject,
        context_type,
        context_id,
        &init_tags.join(","),
        &root_acc_csv,
        user_ids,
        now,
    )
    .await?;
    Ok(conv)
}

#[allow(clippy::too_many_arguments)]
async fn add_message_to_conversation(
    pool: &PgPool,
    conv: &ConversationRow,
    author_id: i64,
    body: &str,
    generated: bool,
    automated: bool,
    root_account_id: i64,
    forwarded_message_ids: Option<&str>,
    extras: &MessageMediaExtras,
    input_tags: &[String],
    update_for_sender: bool,
    only_users: Option<&[i64]>,
    now: NaiveDateTime,
) -> Result<ConversationMessageRow, Fallback> {
    let cps = inbox_store::participants_for_conversation(pool, conv.id).await?;
    let all_uids: Vec<i64> = cps.iter().map(|cp| cp.user_id).collect();
    let is_private = conv.private_hash.is_some();

    let all_codes = user_conversation_context_codes(pool, &all_uids, true).await?;
    let active_codes = user_conversation_context_codes(pool, &all_uids, false).await?;

    let ccs_1 = current_context_strings(is_private, &all_uids, &all_codes, Some(1));
    let ccs_default = current_context_strings(is_private, &all_uids, &all_codes, None);

    let existing_conv_tags = parse_context_tags(conv.tags.as_deref());
    let mut new_tags: Vec<String> = input_tags
        .iter()
        .filter(|t| ccs_1.contains(*t))
        .cloned()
        .collect();
    if new_tags.is_empty() && existing_conv_tags.is_empty() {
        new_tags = ccs_default.clone();
    }

    let mut conv_tags = existing_conv_tags.clone();
    for t in &new_tags {
        if !conv_tags.contains(t) {
            conv_tags.push(t.clone());
        }
    }

    let mut root_ids: Vec<i64> = conv
        .root_account_ids
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    if !root_ids.contains(&root_account_id) {
        root_ids.push(root_account_id);
    }
    root_ids.sort_unstable();
    root_ids.dedup();
    let root_ids_csv = root_ids
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");

    let utc = inbox_store::request_zone_is_utc(pool, author_id, root_account_id).await?;
    super::stream_items::check_supported(pool, &conv_tags, utc).await?;

    let conv_has_att = conv.has_attachments || extras.has_attachments;
    let conv_has_media = conv.has_media_objects || extras.has_media_objects;
    let conv_tags_csv = conv_tags.join(",");
    if conv_tags_csv != conv.tags.as_deref().unwrap_or("")
        || root_ids_csv != conv.root_account_ids.as_deref().unwrap_or("")
        || conv_has_att != conv.has_attachments
        || conv_has_media != conv.has_media_objects
    {
        inbox_store::update_conversation_meta(
            pool,
            conv.id,
            &conv_tags_csv,
            &root_ids_csv,
            conv_has_att,
            conv_has_media,
            now,
        )
        .await?;
    }

    let msg = inbox_store::insert_conversation_message(
        pool,
        Some(conv.id),
        author_id,
        body,
        generated,
        automated,
        Some("Account"),
        Some(root_account_id),
        forwarded_message_ids,
        extras.attachment_ids_csv.as_deref(),
        extras.media_comment_id.as_deref(),
        extras.media_comment_type.as_deref(),
        extras.has_attachments,
        extras.has_media_objects,
        Some(&root_ids_csv),
        now,
    )
    .await?;
    inbox_store::insert_message_attachment_associations(
        pool,
        msg.id,
        &extras.attachment_ids,
        now,
    )
    .await?;

    // Target CPs (`only_users + [author]` if `only_users` is Some)
    let target_cps: Vec<&ConversationParticipantRow> = match only_users {
        Some(only) => cps
            .iter()
            .filter(|cp| cp.user_id == author_id || only.contains(&cp.user_id))
            .collect(),
        None => cps.iter().collect(),
    };

    if !generated {
        let cp_ids: Vec<i64> = target_cps.iter().map(|cp| cp.id).collect();
        inbox_store::increment_participant_message_counts(pool, &cp_ids, &root_ids_csv).await?;
    }

    // Build message_participant inserts & update CP tags
    let mut cmp_inserts: Vec<MessageParticipantInsert> = Vec::with_capacity(target_cps.len());
    for cp in &target_cps {
        let user_active = active_codes.get(&cp.user_id).cloned().unwrap_or_default();
        let user_all = all_codes.get(&cp.user_id).cloned().unwrap_or_default();
        let context_codes = if !user_active.is_empty() {
            &user_active
        } else {
            &user_all
        };
        let visible_codes: Vec<String> = new_tags
            .iter()
            .filter(|t| context_codes.contains(*t))
            .cloned()
            .collect();
        let cp_new_tags: Vec<String> = if !visible_codes.is_empty() {
            visible_codes
        } else {
            ccs_default
                .iter()
                .filter(|t| context_codes.contains(*t))
                .cloned()
                .collect()
        };

        if !cp_new_tags.is_empty() {
            let mut merged = parse_context_tags(cp.tags.as_deref());
            for t in &cp_new_tags {
                if !merged.contains(t) {
                    merged.push(t.clone());
                }
            }
            if !user_active.is_empty() {
                merged.retain(|t| user_active.contains(t));
            }
            inbox_store::update_participant_tags(pool, cp.id, &merged.join(","), &root_ids_csv, now)
                .await?;
        }

        let msg_tags = if is_private && !cp_new_tags.is_empty() {
            Some(cp_new_tags.join(","))
        } else {
            None
        };

        cmp_inserts.push(MessageParticipantInsert {
            conversation_message_id: msg.id,
            conversation_participant_id: cp.id,
            user_id: cp.user_id,
            tags: msg_tags,
            root_account_ids: root_ids_csv.clone(),
        });
    }
    inbox_store::upsert_message_participants(pool, msg.id, &cmp_inserts, now).await?;

    if !generated {
        let msg_time = msg.created_at.unwrap_or(now);
        inbox_store::update_participants_after_message(
            pool,
            conv.id,
            author_id,
            msg_time,
            only_users,
            &[author_id],
            update_for_sender,
            extras.has_attachments,
            extras.has_media_objects,
        )
        .await?;
        inbox_store::reset_unread_counts_for_users(pool, &all_uids).await?;
    }
    // `after_participants_created_broadcast` -> `queue_create_stream_items`
    super::stream_items::generate(pool, conv.id, msg.id, author_id, now).await?;

    Ok(msg)
}

async fn share_existing_message(
    pool: &PgPool,
    conv: &ConversationRow,
    message_id: i64,
    author_id: i64,
    only_users: Option<&[i64]>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let existing_active: HashSet<i64> =
        inbox_store::active_message_participant_user_ids(pool, message_id)
            .await?
            .into_iter()
            .collect();
    let cps = inbox_store::participants_for_conversation(pool, conv.id).await?;
    let target_cps: Vec<&ConversationParticipantRow> = cps
        .iter()
        .filter(|cp| {
            !existing_active.contains(&cp.user_id)
                && match only_users {
                    Some(only) => cp.user_id == author_id || only.contains(&cp.user_id),
                    None => true,
                }
        })
        .collect();
    if target_cps.is_empty() {
        return Ok(());
    }
    let root_ids = conv.root_account_ids.as_deref().unwrap_or("");
    let cp_ids: Vec<i64> = target_cps.iter().map(|cp| cp.id).collect();
    inbox_store::increment_participant_message_counts(pool, &cp_ids, root_ids).await?;
    let inserts: Vec<MessageParticipantInsert> = target_cps
        .iter()
        .map(|cp| MessageParticipantInsert {
            conversation_message_id: message_id,
            conversation_participant_id: cp.id,
            user_id: cp.user_id,
            tags: None,
            root_account_ids: root_ids.to_string(),
        })
        .collect();
    inbox_store::upsert_message_participants(pool, message_id, &inserts, now).await?;
    Ok(())
}

/// `ConversationParticipant#update_cached_data`.
async fn recalculate_cached_data(
    pool: &PgPool,
    cp: &mut ConversationParticipantRow,
    is_private: bool,
    recalculate_count: bool,
    set_last_message_at: bool,
    regenerate_tags: bool,
) -> Result<(), Fallback> {
    let msgs = inbox_store::participant_messages(pool, cp.conversation_id, cp.user_id).await?;
    let human_msgs: Vec<&ConversationMessageWithTags> = msgs
        .iter()
        .filter(|m| !m.generated.unwrap_or(false))
        .collect();
    let latest = if cp.last_message_at.is_some() || set_last_message_at {
        human_msgs.first().copied()
    } else {
        None
    };

    if let Some(latest) = latest {
        if regenerate_tags && is_private {
            let mut tags: Vec<String> = Vec::new();
            for m in &msgs {
                for t in parse_context_tags(m.cmp_tags.as_deref()) {
                    if !tags.contains(&t) {
                        tags.push(t);
                    }
                }
            }
            cp.tags = Some(tags.join(","));
        }
        if recalculate_count {
            cp.message_count = Some(human_msgs.len() as i32);
        }
        cp.last_message_at = if cp.last_message_at.is_none() {
            if set_last_message_at {
                latest.created_at
            } else {
                None
            }
        } else if cp.subscribed.unwrap_or(true) {
            latest.created_at
        } else {
            let cur = cp.last_message_at.unwrap();
            let times: Vec<NaiveDateTime> = msgs.iter().filter_map(|m| m.created_at).collect();
            let older: Vec<NaiveDateTime> = times.iter().copied().filter(|&t| t <= cur).collect();
            older.first().copied().or_else(|| times.last().copied())
        };
        cp.has_attachments = msgs.iter().any(|m| m.has_attachments == Some(true));
        cp.has_media_objects = msgs.iter().any(|m| m.has_media_objects == Some(true));
        cp.visible_last_authored_at = if latest.author_id == Some(cp.user_id) {
            latest.created_at
        } else {
            human_msgs
                .iter()
                .find(|m| m.author_id == Some(cp.user_id))
                .and_then(|m| m.created_at)
        };
    } else {
        cp.tags = Some(String::new());
        if cp.workflow_state == "unread" {
            cp.workflow_state = "read".into();
        }
        cp.message_count = Some(0);
        cp.last_message_at = None;
        cp.has_attachments = false;
        cp.has_media_objects = false;
        cp.label = None;
        cp.visible_last_authored_at = None;
    }
    Ok(())
}

/// Parse an ISO-8601 or Ruby `Time.to_s` (`2026-11-23 15:00:00 UTC` / `2026-11-23 15:00:00 +0000`) timestamp.
fn parse_optional_timestamp(raw: Option<&str>) -> Result<Option<NaiveDateTime>, Fallback> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(Some(dt.naive_utc()));
    }
    if let Ok(dt) = chrono::DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %z") {
        return Ok(Some(dt.naive_utc()));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S UTC") {
        return Ok(Some(dt));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Ok(Some(dt));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        return Ok(Some(dt));
    }
    Err(Fallback("unrecognized timestamp format in deleted_index"))
}

#[allow(dead_code)]
fn _unused(_: &AccountBrief, _: &str) {
    let _ = strip_json;
}
