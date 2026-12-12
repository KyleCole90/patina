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
    // An id on another shard (`course_10000000000001`) stays whole in
    // Rails' `tagged` handlers (`relative_id_for` keeps an id of a shard
    // that doesn't exist; `users_by_conversation_shard` is the current
    // shard), so it matches no tag or participant, as in the query.
    // SimpleTags treats uuid:... as a literal tag. Only recipients go
    // through convert_uuid_recipients_to_regular_recipients.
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

/// Only course instructors are forced to send individual messages.
async fn individual_messages(
    env: &Env<'_>,
    ab: &AddressBook,
    kind: Option<&str>,
    id: Option<i64>,
) -> Result<bool, Fallback> {
    let (Some("Course"), Some(course)) = (kind, id) else {
        return Ok(false);
    };
    if !ab.my_enrollments.iter().any(|e| e.course_id == course
        && e.date_state.as_deref() == Some("active")
        && matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment"))
    {
        return Ok(false);
    }
    let Some(c) = inbox_store::find_course(env.pool, course).await? else { return Ok(false) };
    let root = Target::existing(env, ContextRef::Account(c.root_account_id)).await?;
    Ok(env.feature_enabled(&root, "restrict_student_access").await?)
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

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    // Check flags that alter create side-effects
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root.id),
        local: call.ctx.app.test_mode,
    };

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
    let recipients = match normalize_for_action(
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

    // CreateConversation uses its own batch selection.
    let batch_private_messages = (!group_conversation && recipients.len() > 1)
        || (!graphql && individual_messages(&fenv, &ab, context_type.as_deref(), context_id).await?);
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
        // The batch template has no conversation. Root ids are set on
        // delivery, and relativize_attachment_ids joins even an empty list.
        let snapshot = message_snapshot(&call, me, root.id).await.map_err(Fallback::after_write)?;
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
            Some(extras.attachment_ids_csv.as_deref().unwrap_or("")),
            extras.media_comment_id.as_deref(),
            extras.media_comment_type.as_deref(),
            extras.has_attachments,
            extras.has_media_objects,
            None,
            snapshot.hash.as_deref(),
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
                &call,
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
            .await.map_err(Fallback::after_write)?;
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
                .await.map_err(Fallback::after_write)?,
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
        &call,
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
    .await.map_err(Fallback::after_write)?;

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
    .await.map_err(Fallback::after_write)?;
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

// ---------------------------------------------------------------------------
// 5. DELETE /api/v1/conversations/:id (`conversations#destroy`)
// ---------------------------------------------------------------------------

pub(crate) use super::stream_items::{regenerate as regenerate_stream_item, request_zone};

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

    let Some(cp) = inbox_store::find_participant(pool, me, conv_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root.id),
        local: call.ctx.app.test_mode,
    };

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
            match normalize_for_action(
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

    let now = call.ctx.clock.now_naive();
    let mut rec_id_list: Option<Vec<i64>> = normalized_recipients
        .as_ref()
        .map(|rs| rs.iter().map(|u| u.id).collect());

    // read before any write below
    let (forwarded_ids_str, fwd_has_att, fwd_has_media) =
        validate_forwarded_messages(pool, me, &param_array(params, "forwarded_message_ids"))
            .await?;

    if rec_id_list.as_ref().is_some_and(|ids| !ids.is_empty())
        && individual_messages(&fenv, &ab, conv.context_type.as_deref(), conv.context_id).await?
    {
        let ids = rec_id_list.take().expect("nonempty recipients");
        // An existing group reply still goes to all participants. Adding
        // anyone new instead starts one private reply per requested user.
        if ids.iter().any(|uid| *uid == me || !existing_pids.contains(uid)) {
            let course = conv.context_id.expect("course context");
            let mut first = None;
            for uid in ids {
                let users = if uid == me { vec![me] } else { vec![me, uid] };
                let mut private = initiate_conversation(
                    pool, &users, true, None, None, None, None, None, now,
                ).await.map_err(Fallback::after_write)?;
                inbox_store::change_reply_course(pool, private.id, course, now)
                    .await.map_err(Fallback::after_write)?;
                private.context_type = Some("Course".into());
                private.context_id = Some(course);
                let pids: Vec<_> = users.iter().map(ToString::to_string).collect();
                let tags = infer_tags(pool, &[], &pids, &param_array(params, "context_code"))
                    .await.map_err(Fallback::after_write)?;
                let extras = resolve_message_media_and_attachments(
                    pool, me, root.id, &param_array(params, "attachment_ids"),
                    params.get("media_comment_id"), params.get("media_comment_type"),
                    fwd_has_att, fwd_has_media, now,
                ).await.map_err(Fallback::after_write)?;
                if users.len() as i64 >= max_imm {
                    let recipient = inbox_store::find_participant(pool, me, private.id, true)
                        .await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
                    let msg = queue_reply(
                        &call, &recipient, body, None, &tags, forwarded_ids_str.as_deref(), &extras,
                    ).await.map_err(Fallback::after_write)?;
                    first.get_or_insert(msg);
                    continue;
                }
                for &mid in included_msg_ids.iter().flatten() {
                    share_existing_message(pool, &private, mid, me, None)
                        .await.map_err(Fallback::after_write)?;
                }
                let msg = add_message_to_conversation(
                    &call, pool, &private, me, body, false, false, root.id, forwarded_ids_str.as_deref(),
                    &extras, &tags, false, None, now,
                ).await.map_err(Fallback::after_write)?;
                first.get_or_insert(msg);
            }
            let cp = inbox_store::find_participant(pool, me, conv_id, true)
                .await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
            let messages = [first.expect("nonempty recipients")];
            return render_single_cp(&call, pool, &cp, &conv, &spec, None, Some(&messages), Some(ab))
                .await.map_err(Fallback::after_write);
        }
    }

    if existing_pids.len() as i64 >= max_imm {
        let tags = infer_tags(
            pool, &param_array(params, "tags"), &param_array(params, "recipients"),
            &param_array(params, "context_code"),
        ).await?;
        let extras = resolve_message_media_and_attachments(
            pool, me, root.id, &param_array(params, "attachment_ids"),
            params.get("media_comment_id"), params.get("media_comment_type"),
            fwd_has_att, fwd_has_media, now,
        ).await?;
        let msg = queue_reply(
            &call, &cp, body, rec_id_list.as_deref(), &tags, forwarded_ids_str.as_deref(), &extras,
        ).await.map_err(Fallback::after_write)?;
        let mut response = render_single_cp(&call, pool, &cp, &conv, &spec, None, Some(&[msg]), Some(ab))
            .await.map_err(Fallback::after_write)?;
        *response.status_mut() = StatusCode::ACCEPTED;
        return Ok(response);
    }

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
            share_existing_message(pool, &conv, mid, me, rec_id_list.as_deref()).await?;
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
        &call,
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
    .await.map_err(Fallback::after_write)?;

    let conv = inbox_store::find_conversation(pool, conv_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let cp = inbox_store::find_participant(pool, me, conv_id, true)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let _ = cp.id;

    let msgs = [msg];
    render_single_cp(&call, pool, &cp, &conv, &spec, None, Some(&msgs), Some(ab))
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
    mut ab: Option<AddressBook>,
) -> Outcome {
    let me = cp.user_id;
    let root = inbox_store::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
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
    normalize_inner(
        call, pool, ab, me, raw_recipients, context_code, conversation_id_raw,
        group_conversation, bulk_message, site_admin, true,
    ).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn normalize_for_action(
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
    normalize_inner(
        call, pool, ab, me, raw_recipients, context_code, conversation_id_raw,
        group_conversation, bulk_message, site_admin, false,
    ).await
}

#[allow(clippy::too_many_arguments)]
async fn normalize_inner(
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
    rescue_tag_errors: bool,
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
                "discussion_topic" => canvas_db::graphql_w17_discussions::topic_context(pool, parsed.id)
                    .await?.is_some(),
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

    let (mut user_ids, context_strs) = partition_recipients(&resolved);
    // Switchman translates a global id on the current shard to its local id.
    // IDs on other shards cannot match any rows in a single-shard install.
    if user_ids.iter().any(|id| canvas_core::id::GlobalId(*id).shard() != 0) {
        let shard = canvas_db::default_shard_id(pool).await?;
        for id in &mut user_ids {
            let gid = canvas_core::id::GlobalId(*id);
            if gid.shard() == shard {
                *id = gid.local();
            }
        }
    }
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
            // The context lookup is restricted to the requested IDs in
            // Rails. Other participants need the full common context lookup
            // when this address book is reused for the conversation JSON.
            ab.cache.retain(|id, _| uid_set.contains(id));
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
                            let (class, message) = if !may_tag {
                                ("ConversationsHelper::InsufficientPermissionsForDifferentiationTagsError",
                                 "Insufficient permissions for differentiation tags")
                            } else {
                                ("ConversationsHelper::GroupConversationForDifferentiationTagsNotAllowedError",
                                 "Group conversation for differentiation tags not allowed")
                            };
                            if rescue_tag_errors {
                                return Ok(Err(call.enc.render(StatusCode::BAD_REQUEST, json!({"message": message}))));
                            }
                            crate::after_write::note_team("vice");
                            return Err(Fallback::raised(class, class.into()));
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
    media_object_id: Option<i64>,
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

    let mut media_object_id = None;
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
        media_object_id = Some(mo.id);
        resolved_mc_id = Some(mo.media_id);
        resolved_mc_type = mo.media_type;
    }

    let has_attachments = !attachment_ids.is_empty() || forwarded_has_attachments;
    let has_media_objects = resolved_mc_id.is_some() || forwarded_has_media_objects;
    Ok(MessageMediaExtras {
        media_object_id,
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
        return Err(Fallback::raised(
            "RuntimeError",
            "can only forward one conversation at a time".into(),
        ));
    }
    if inbox_store::find_participant(pool, me, conv_ids[0], true)
        .await?
        .is_none()
    {
        return Err(Fallback::raised(
            "RuntimeError",
            "user doesn't have permission to forward these messages".into(),
        ));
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

#[derive(Default)]
struct MessageSnapshot {
    hash: Option<String>,
    auto_response: bool,
    signature: bool,
}

/// `InboxSettingsRepository.create_inbox_settings_ooo_hash`.
fn settings_hash(row: &inbox_store::InboxSettings, zone: &crate::routes::calendar::tz::CalTz) -> String {
    let date = |t: Option<NaiveDateTime>| t.map(|t| {
        crate::time_parse::oj_time(zone, t).replace('Z', "+00:00")
    }).unwrap_or_default();
    let input = format!("{}{}{}{}{}", row.user_id, date(row.out_of_office_first_date),
        date(row.out_of_office_last_date), row.out_of_office_subject.as_deref().unwrap_or(""),
        row.out_of_office_message.as_deref().unwrap_or(""));
    super::sha1_hex(input.as_bytes())
}

async fn message_snapshot(call: &Call, author: i64, root: i64) -> Result<MessageSnapshot, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let sa = crate::site_admin::id(&call.ctx).await?;
    let env = Env {
        pool, registry: &call.ctx.app.flags, site_admin_id: Some(sa),
        domain_root_account_id: Some(root), local: call.ctx.app.test_mode,
    };
    let target = Target::existing(&env, ContextRef::Account(sa)).await?;
    if !env.feature_enabled(&target, "inbox_settings").await? {
        return Ok(MessageSnapshot::default());
    }
    let author_settings = inbox_store::inbox_settings(pool, root, &[author], None).await?;
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let account = inbox_store::find_account(pool, root).await?.ok_or(Fallback::NOT_FOUND)?;
    let settings = canvas_policy::facts::Settings::parse(account.settings.as_deref());
    Ok(MessageSnapshot {
        hash: author_settings.first().map(|s| settings_hash(s, &zone)),
        auto_response: settings.truthy("enable_inbox_auto_response"),
        signature: settings.truthy("enable_inbox_signature_block"),
    })
}

/// `ConversationMessage#check_for_out_of_office_participants` runs after
/// the message insert, before the sender's participant rows are updated.
async fn auto_responses(
    call: &Call, participants: &[i64], sender: i64, root: i64, roots: &str,
    signature: bool, now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    for row in inbox_store::inbox_settings(pool, root, participants, Some(now)).await? {
        let (Ok(author), Some(since)) = (row.user_id.parse::<i64>(), row.out_of_office_first_date) else { continue };
        if author == sender {
            continue;
        }
        if let Some((Some(previous),)) = inbox_store::last_auto_response(pool, author, sender, roots, since).await? {
            if previous == settings_hash(&row, &zone) {
                continue;
            }
        }
        let response = initiate_conversation(
            pool, &[author, sender], false, row.out_of_office_subject.as_deref(),
            Some("Account"), Some(root), Some(root), None, now,
        ).await?;
        let mut body = row.out_of_office_message.unwrap_or_default();
        if signature && row.use_signature == Some(true) {
            body.push_str("\n\n---\n");
            body.push_str(row.signature.as_deref().unwrap_or_default());
        }
        let tags = infer_tags(pool, &[], &[sender.to_string(), author.to_string()], &[format!("account_{root}")]).await?;
        Box::pin(add_message_to_conversation(
            call, pool, &response, author, &body, false, true, root, None,
            &MessageMediaExtras::default(), &tags, false, Some(&[sender]), now,
        )).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn add_message_to_conversation(
    call: &Call,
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
    let snapshot = message_snapshot(call, author_id, root_account_id).await?;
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

    let zone = request_zone(pool, author_id, root_account_id).await?;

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
        if root_ids_csv != conv.root_account_ids.as_deref().unwrap_or("") {
            inbox_store::cascade_root_account_ids(pool, conv.id, &root_ids_csv).await?;
        }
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
        // `relativize_attachment_ids` always writes the joined list
        Some(extras.attachment_ids_csv.as_deref().unwrap_or("")),
        extras.media_comment_id.as_deref(),
        extras.media_comment_type.as_deref(),
        extras.has_attachments,
        extras.has_media_objects,
        Some(&root_ids_csv),
        snapshot.hash.as_deref(),
        now,
    )
    .await?;
    // check_for_out_of_office_participants reads and memoizes participants
    // before update_participants changes last_authored_at. Automated
    // messages skip the callback and first load participants at broadcast.
    let cached_participants = if !automated && snapshot.auto_response {
        let users = inbox_store::preload_participants(pool, &[conv.id]).await?;
        auto_responses(call, &all_uids, author_id, root_account_id, &root_ids_csv, snapshot.signature, now)
            .await.map_err(Fallback::after_write)?;
        Some(users)
    } else {
        None
    };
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
    // `cps.each` runs with no ORDER BY, after those `update_all`s
    let heap = inbox_store::participant_ids_unordered(pool, conv.id).await?;
    let mut target_cps = target_cps;
    target_cps.sort_by_key(|cp| heap.iter().position(|id| *id == cp.id).unwrap_or(usize::MAX));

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
            // `update_attribute(:tags)` saves nothing when the tags are unchanged
            if merged != parse_context_tags(cp.tags.as_deref()) {
                inbox_store::update_participant_tags(pool, cp.id, &merged.join(","), &root_ids_csv, now)
                    .await?;
            }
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
    inbox_store::upsert_message_participants(pool, msg.id, &cmp_inserts).await?;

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
    let participants = match cached_participants {
        Some(users) => users,
        None => inbox_store::preload_participants(pool, &[conv.id]).await?,
    };
    super::stream_items::generate(call, pool, conv.id, msg.id, author_id, &participants, &zone, now)
        .await
        .map_err(Fallback::after_write)?;

    Ok(msg)
}

async fn share_existing_message(
    pool: &PgPool,
    conv: &ConversationRow,
    message_id: i64,
    author_id: i64,
    only_users: Option<&[i64]>,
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
    inbox_store::upsert_message_participants(pool, message_id, &inserts).await?;
    Ok(())
}

/// Apply ConversationParticipant#update without saving. GraphQL prepares
/// all participants before saving any of them.
pub(crate) async fn apply_participant_update(
    pool: &PgPool,
    cp: &mut ConversationParticipantRow,
    is_private: bool,
    subscribed: Option<bool>,
    workflow_state: Option<&str>,
    starred: Option<bool>,
) -> Result<(), Fallback> {
    // 1. subscribed= runs BEFORE workflow_state= (`ConversationParticipant#update`)
    if let Some(new_sub) = subscribed {
        if !is_private {
            let old_sub = cp.subscribed.unwrap_or(true);
            cp.subscribed = Some(new_sub);
            if new_sub != old_sub {
                if new_sub {
                    let old_lma = cp.last_message_at;
                    recalculate_cached_data(pool, cp, is_private, false, false, false).await?;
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
    if let Some(ws) = workflow_state {
        // Workflow's `before_validation :write_initial_state` turns a state
        // outside the workflow (`""`, `"foo"`) into the initial `unread`
        cp.workflow_state = if matches!(ws, "read" | "unread" | "archived") { ws } else { "unread" }.to_string();
    }

    // 3. starred
    if let Some(st) = starred {
        cp.label = if st {
            Some("starred".into())
        } else {
            None
        };
    }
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

#[allow(dead_code)]
fn _unused(_: &AccountBrief, _: &str) {
    let _ = strip_json;
}

fn job_param(value: &Param) -> Option<canvas_jobs::ruby::RubyValue> {
    use canvas_jobs::ruby::RubyValue as R;
    Some(match value {
        Param::Null => R::Nil,
        Param::Str(s) => R::Str(s.clone()),
        Param::Bool(b) => R::Bool(*b),
        Param::Num(n) => n.parse().map(R::Int)
            .or_else(|_| n.parse().map(R::Float)).ok()?,
        Param::List(items) => R::Array(items.iter().map(job_param).collect::<Option<_>>()?),
        Param::Hash(_) => return None,
    })
}

/// A delayed reply queues the original Ruby arguments. The response uses
/// an unsaved ConversationMessage, so it has id 0 and no participants.
async fn queue_reply(
    call: &Call,
    cp: &ConversationParticipantRow,
    body: &str,
    recipients: Option<&[i64]>,
    tags: &[String],
    forwarded: Option<&str>,
    extras: &MessageMediaExtras,
) -> Result<ConversationMessageRow, Fallback> {
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let root = call.ctx.domain_root_account.id;
    let param = |key: &str| match call.params.value(key) {
        None => Ok(R::Nil),
        Some(value) => job_param(value).ok_or_else(|| Fallback::after_write(
            crate::after_write::RubyError {
                class: "RuntimeError",
                message: "Strong parameters should not be dumped to YAML".into(),
            },
        )),
    };
    let args = R::Array(vec![
        R::ActiveRecord { class: "User".into(), id: cp.user_id },
        R::Str(body.into()),
        R::Hash(vec![
            (R::Symbol("attachment_ids".into()), param("attachment_ids")?),
            (R::Symbol("forwarded_message_ids".into()), param("forwarded_message_ids")?),
            (R::Symbol("automated".into()), R::Bool(false)),
            (R::Symbol("root_account_id".into()), R::Int(root)),
            (R::Symbol("media_comment".into()), extras.media_object_id.map_or(R::Nil, |id|
                R::ActiveRecord { class: "MediaObject".into(), id }
            )),
        ]),
    ]);
    let users = recipients.map_or(R::Nil, |ids| {
        R::Array(ids.iter().map(|&id| R::ActiveRecord { class: "MessageableUser".into(), id }).collect())
    });
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("ConversationParticipant", cp.id, "process_new_message")
            .sender(if call.ctx.app.test_mode { ruby::Sender::Other } else { ruby::Sender::Bypass })
            .arg(args)
            .arg(users)
            .arg(param("included_messages")?)
            .arg(R::Array(tags.iter().cloned().map(R::Str).collect())),
    );
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = crate::routes::gradebook::global_id(shard, cp.conversation_id);
    let opts = RubyOptions {
        strand: canvas_jobs::queue::Strand::One(format!("add_message_{global}")),
        shard_id: ruby::shard_id_from_default(shard),
        ..Default::default()
    };
    let mut conn = pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(ConversationMessageRow {
        id: 0,
        conversation_id: Some(cp.conversation_id),
        author_id: Some(cp.user_id),
        created_at: Some(now),
        generated: Some(false),
        body: Some(body.into()),
        forwarded_message_ids: forwarded.map(str::to_string),
        media_comment_id: extras.media_comment_id.clone(),
        media_comment_type: extras.media_comment_type.clone(),
        context_type: Some("Account".into()),
        context_id: Some(root),
        asset_id: None,
        asset_type: None,
        attachment_ids: extras.attachment_ids_csv.clone(),
        has_attachments: Some(extras.has_attachments),
        has_media_objects: Some(extras.has_media_objects),
        root_account_ids: None,
        automated: false,
        inbox_settings_ooo_hash: None,
    })
}
