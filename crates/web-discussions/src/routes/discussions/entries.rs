//! `DiscussionTopicsApiController` entry & view actions (`entries`, `replies`,
//! `entry_list`, `view`, `add_entry`, `add_reply`, `rate_entry`) and
//! `DiscussionEntriesController` (`update`, `destroy`).

pub use canvas_web_core::routes::discussions::entries::*;
use crate::file_store::UploadedFile;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::http::StatusCode;
use canvas_db::discussions_store::{self as ddb, TopicRow};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::discussion::{
    ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, EntryArgs,
};
use canvas_serializers::{Need, Rows};
use serde_json::{Map, Value, json};

use super::super::courses::{Outcome, ruby_array, unauthorized};
use super::{
    ContextParam, DiscPerm, ResolvedContext, check_prereqs, context_base_scope, context_can,
    encryption_key, forbidden_require_initial_post, jwt_encryption_key, no_content,
    not_found_anonymous, page_offset, parse_local_id, resolve_context, view,
};
use crate::api::{self, ApiError, Call, Fallback, Page};

/// Resolves context + active topic + checks context `:read` and topic `:read`.
/// Returns `Ok(Ok((ctx, topic)))` on success, `Ok(Err(response))` on 401/403/404.
pub(crate) async fn load_readable_topic(
    call: &Call,
    ctx_param: &ContextParam,
    topic_raw: &str,
    me: i64,
) -> Result<Result<(ResolvedContext, TopicRow), axum::response::Response>, Fallback> {
    let ctx = match resolve_context(call, ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(Err(res)),
    };
    let topic_id = parse_local_id(topic_raw)?;
    let pool = call.ctx.app.db.default_pool();

    let base_scope = context_base_scope(&ctx, Some(me));
    let mut bperm = DiscPerm::load(
        call,
        &base_scope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    if !bperm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?
    {
        return Ok(Err(unauthorized(call)));
    }

    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };

    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut tperm = DiscPerm::load(call, &base_scope, &cw, &FilesScope::default()).await?;
    let can_read = tperm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            p.grants(dt, Some(UserId(me)), "read")
        })
        .await?;
    if !can_read {
        return Ok(Err(unauthorized(call)));
    }
    Ok(Ok((ctx, topic)))
}

/// Checks `require_initial_post` before_action (`DiscussionTopicsApiController#require_initial_post`).
pub(crate) async fn check_initial_post(
    call: &Call,
    ctx: &ResolvedContext,
    topic: &TopicRow,
    me: i64,
) -> Result<bool, Fallback> {
    if !topic.require_initial_post && topic.root_topic_id.is_none() {
        return Ok(false);
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            course: match ctx.kind() {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx.kind() {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            topics: vec![topic.id],
            viewer: Some(me),
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        now,
    )
    .await?;
    crate::user_content::prerender_discussions(&call, &mut drows, Some(me)).await;
    let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(call, &gs, &cw, &fs).await?;
    let enc_key = encryption_key(call)?;
    let jwt_key = jwt_encryption_key()?;
    perm.ask(|p| {
        let v = view(call, p, &drows.base);
        let dv = DiscussionView {
            view: &v,
            rows: &drows,
            encryption_key: enc_key,
            jwt_key,
        };
        dv.initial_post_required(drows.topics.get(&topic.id).unwrap())
    })
    .await
}

/// `DiscussionTopicsApiController#visible_topics(topic)`
async fn visible_topic_ids(
    call: &Call,
    ctx: &ResolvedContext,
    topic: &TopicRow,
    me: i64,
) -> Result<Vec<i64>, Fallback> {
    let mut ids = vec![topic.id];
    if !topic.root_topic() {
        return Ok(ids);
    }
    let pool = call.ctx.app.db.default_pool();
    let kids = ddb::child_topics_for_roots(pool, &[topic.id]).await?;
    if kids.is_empty() {
        return Ok(ids);
    }
    let gids: Vec<i64> = kids.iter().map(|(_, _, gid)| *gid).collect();
    let mut gscope = context_base_scope(ctx, Some(me));
    gscope.groups.extend(gids.iter().copied());
    let mut perm = DiscPerm::load(
        call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    let allowed_groups: HashSet<i64> = perm
        .ask(|p| {
            gids.iter()
                .copied()
                .filter(|gid| {
                    p.facts
                        .group_facts
                        .groups
                        .get(gid)
                        .is_some_and(|g| p.grants(g, Some(UserId(me)), "read"))
                })
                .collect()
        })
        .await?;
    for (_, cid, gid) in kids {
        if allowed_groups.contains(&gid) {
            ids.push(cid);
        }
    }
    Ok(ids)
}

pub(super) async fn serialize_entries(
    call: &Call,
    ctx: &ResolvedContext,
    entry_ids: &[i64],
    eargs: EntryArgs,
) -> Result<Vec<Value>, Fallback> {
    serialize_entries_with(call, ctx, entry_ids, eargs, false).await
}

/// `serialize_entries`; `brand_added_after` means the caller adds the mobile brand
/// overrides itself (`include_mobile_overrides`), so messages render without them.
async fn serialize_entries_with(
    call: &Call,
    ctx: &ResolvedContext,
    entry_ids: &[i64],
    eargs: EntryArgs,
    brand_added_after: bool,
) -> Result<Vec<Value>, Fallback> {
    if entry_ids.is_empty() {
        return Ok(vec![]);
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            course: match ctx.kind() {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx.kind() {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            entries: entry_ids.to_vec(),
            viewer: me,
            include_subentries: eargs.include_subentries,
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        now,
    )
    .await?;
    if brand_added_after {
        drows.has_brand_overrides = false;
    }
    crate::user_content::prerender_discussions(&call, &mut drows, me).await;
    let (gs, cw, fs) = drows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(call, &gs, &cw, &fs).await?;
    let enc_key = encryption_key(call)?;
    let jwt_key = jwt_encryption_key()?;
    perm.ask(|p| -> Result<Vec<Value>, Fallback> {
        let v = view(call, p, &drows.base);
        let dv = DiscussionView {
            view: &v,
            rows: &drows,
            encryption_key: enc_key,
            jwt_key,
        };
        let mut out = Vec::with_capacity(entry_ids.len());
        for &eid in entry_ids {
            out.push(Value::Object(dv.discussion_entry_api_json(eid, &eargs)?));
        }
        Ok(out)
    })
    .await?
}

async fn serialize_single_entry(
    call: &Call,
    ctx: &ResolvedContext,
    entry_id: i64,
    eargs: EntryArgs,
    rewritten_message: Option<Option<String>>,
) -> Result<Value, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut drows = DiscussionRows::load(
        pool,
        &DiscussionNeed {
            course: match ctx.kind() {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx.kind() {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            entries: vec![entry_id],
            viewer: me,
            include_subentries: eargs.include_subentries,
            ..DiscussionNeed::default()
        },
        call.ctx.domain_root_account.id,
        now,
    )
    .await?;
    crate::user_content::prerender_discussions(&call, &mut drows, me).await;
    let (gs, cw, fs) = drows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = DiscPerm::load(call, &gs, &cw, &fs).await?;
    let enc_key = encryption_key(call)?;
    let jwt_key = jwt_encryption_key()?;
    perm.ask(|p| -> Result<Value, Fallback> {
        let v = view(call, p, &drows.base);
        let dv = DiscussionView {
            view: &v,
            rows: &drows,
            encryption_key: enc_key,
            jwt_key,
        };
        Ok(Value::Object(dv.discussion_entry_api_json_with_message(
            entry_id,
            &eargs,
            rewritten_message.clone(),
        )?))
    })
    .await?
}

/// `DiscussionTopicsApiController#entries`
pub(crate) async fn entries(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if topic.anonymous() {
        return Ok(not_found_anonymous(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let vids = visible_topic_ids(&call, &ctx, &topic, me).await?;
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(pre_page) = Page::from_params(&call.params, usize::MAX / 4) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    let (rows, total) =
        ddb::list_root_entries(pool, &vids, pre_page.per_page, page_offset(&pre_page)).await?;
    let page = Page { total: total as i64, ..pre_page };
    let eids: Vec<i64> = rows.iter().map(|e| e.id).collect();
    let mut eargs = EntryArgs::default_for(ctx.kind());
    eargs.no_avatar_fallback = call.params.boolean("no_avatar_fallback");
    let out = serialize_entries(&call, &ctx, &eids, eargs).await?;

    let url = format!(
        "{}{}/discussion_topics/{}/entries",
        call.origin,
        ctx.api_prefix(),
        crate::shard::to_param(topic.id)
    );
    let link = page.link_header(&url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `DiscussionTopicsApiController#replies`
pub(crate) async fn replies(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    entry_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if topic.anonymous() {
        return Ok(not_found_anonymous(&call));
    }

    let entry_id = parse_local_id(&entry_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let vids = visible_topic_ids(&call, &ctx, &topic, me).await?;
    let Some(parent) = ddb::find_root_entry_in_topics(pool, &vids, entry_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(pre_page) = Page::from_params(&call.params, usize::MAX / 4) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    let (rows, total) =
        ddb::list_reply_entries(pool, parent.id, pre_page.per_page, page_offset(&pre_page))
            .await?;
    let page = Page { total: total as i64, ..pre_page };
    let eids: Vec<i64> = rows.iter().map(|e| e.id).collect();
    let mut eargs = EntryArgs::default_for(ctx.kind());
    eargs.no_avatar_fallback = call.params.boolean("no_avatar_fallback");
    let out = serialize_entries(&call, &ctx, &eids, eargs).await?;

    let url = format!(
        "{}{}/discussion_topics/{}/entries/{}/replies",
        call.origin,
        ctx.api_prefix(),
        crate::shard::to_param(topic.id),
        crate::shard::to_param(parent.id)
    );
    let link = page.link_header(&url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `DiscussionTopicsApiController#entry_list`
pub(crate) async fn entry_list(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    if topic.anonymous() {
        return Ok(not_found_anonymous(&call));
    }

    let raw_ids = ruby_array(&call.params, "ids").unwrap_or_default();
    let mut ids = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        ids.push(parse_local_id(raw)?);
    }
    let unique_ids: Vec<i64> = ids
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let pool = call.ctx.app.db.default_pool();
    let rows = ddb::list_topic_entries_by_ids(pool, topic.id, &unique_ids).await?;
    if rows.len() != unique_ids.len() {
        return Ok(call.error(ApiError::NotFound));
    }

    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    let slice: Vec<i64> = page.slice(&rows).iter().map(|e| e.id).collect();

    let eargs = EntryArgs {
        context: ctx.kind(),
        include_user_name: false,
        include_subentries: false,
        include_display_user: true,
        include_read_state: true,
        placeholder_host: false,
        no_avatar_fallback: call.params.boolean("no_avatar_fallback"),
    };
    let out = serialize_entries(&call, &ctx, &slice, eargs).await?;
    let url = format!(
        "{}{}/discussion_topics/{}/entries",
        call.origin,
        ctx.api_prefix(),
        crate::shard::to_param(topic.id)
    );
    let link = page.link_header(&url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `DiscussionTopicsApiController#view` (`GET /api/v1/{courses,groups}/:id/discussion_topics/:topic_id/view`).
pub(crate) async fn view_action(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }

    // Check `read_replies`
    let gscope = context_base_scope(&ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let (can_read_replies, read_as_admin) = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (
                p.grants(dt, Some(UserId(me)), "read_replies"),
                context_can(p, &ctx, Some(UserId(me)), "read_as_admin"),
            )
        })
        .await?;
    if !can_read_replies {
        return Ok(unauthorized(&call));
    }
    if topic.anonymous() {
        return Ok(not_found_anonymous(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    // `mobile_brand_config = !in_app? && @context.account.effective_brand_config`: a token
    // request (no pseudonym session) gets each message re-serialized with the overrides
    let in_app = call.ctx.login.as_ref().is_some_and(|l| !matches!(l.source, crate::auth::Source::Token(_)));
    let mobile_overrides = if in_app {
        None
    } else {
        let account_id = match &ctx {
            ResolvedContext::Course(c) => c.account_id,
            ResolvedContext::Group(g) => g.account_id,
        };
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        ddb::mobile_brand_overrides(pool, account_id, site_admin).await?.map_err(Fallback)?
    };

    // `MaterializedView.for` creates a missing row; `materialized_view_json` enqueues the
    // rebuild unless `up_to_date?`, and a blank `json_structure` is `head :service_unavailable`
    let now = call.ctx.clock.now_naive();
    let mv = match ddb::find_materialized_view(pool, topic.id).await? {
        Some(mv) => mv,
        None => ddb::create_materialized_view_row(pool, topic.id, now).await.map_err(Fallback::after_write)?,
    };
    let structure = mv.json_structure.as_deref().filter(|s| !s.trim().is_empty());
    // Rails parses the stored structure only to unstringify ids or add mobile overrides,
    // otherwise it splices the string in as is.
    let splice_raw = call.enc.string_ids && mobile_overrides.is_none();
    if let Some(raw) = structure.filter(|_| !splice_raw) {
        if let Err(error) = serde_json::from_str::<Value>(raw) {
            // The Oj parser used by Canvas reports the position and the
            // current array index when the first element is malformed.
            let (message, location, code) = match raw.trim_start().as_bytes().first() {
                Some(b'{') if error.is_eof() => ("unexpected character", "", 863),
                Some(b'{') => ("unexpected character", "", 931),
                Some(b'[') => ("unexpected character", "[0]", 931),
                _ => ("Empty input", "", 1239),
            };
            return Err(Fallback::raised("JSON::ParserError", format!(
                "{message} (after {location}) at line {}, column {} [parse.c:{code}] in '{raw}",
                error.line(), error.column(),
            )));
        }
    }
    if structure.is_none() || mv.updated_at < topic.updated_at {
        enqueue_materialized_view_update(pool, topic.id, canvas_jobs::ruby::Sender::SelfObject, now).await?;
    }
    let Some(raw_structure) = structure else {
        // `log_asset_access(@topic, "topics", "topics")`, then `head :service_unavailable`
        super::log_topic_view(pool, &ctx, me, topic.id, topic.title.as_deref(), now).await?;
        let mut res = call.json(Value::Null);
        *res.body_mut() = axum::body::Body::empty();
        *res.status_mut() = axum::http::StatusCode::SERVICE_UNAVAILABLE;
        res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
        return Ok(res);
    };

    let include_new_entries = call.params.boolean("include_new_entries");
    let mut participant_ids = parse_yaml_i64_array(mv.participants_array.as_deref(), "participants_array")?;
    let mut entry_ids = parse_yaml_i64_array(mv.entry_ids_array.as_deref(), "entry_ids_array")?;

    let mut new_entries_json: Vec<Value> = vec![];
    if include_new_entries {
        let all = ddb::all_topic_entries_ordered(pool, topic.id, topic.sort_by_rating).await?;
        let existing_set: HashSet<i64> = entry_ids.iter().copied().collect();
        let new_eids: Vec<i64> = all
            .iter()
            .filter(|e| !existing_set.contains(&e.id))
            .map(|e| e.id)
            .collect();
        if !new_eids.is_empty() {
            for e in &all {
                if !existing_set.contains(&e.id) {
                    if let Some(u) = e.user_id {
                        if !participant_ids.contains(&u) {
                            participant_ids.push(u);
                        }
                    }
                    if let Some(ed) = e.editor_id {
                        if !participant_ids.contains(&ed) {
                            participant_ids.push(ed);
                        }
                    }
                    entry_ids.push(e.id);
                }
            }
            let eargs = EntryArgs {
                context: ctx.kind(),
                include_user_name: false,
                include_subentries: false,
                include_display_user: false,
                include_read_state: false,
                placeholder_host: false,
                no_avatar_fallback: false,
            };
            new_entries_json =
                serialize_entries_with(&call, &ctx, &new_eids, eargs, mobile_overrides.is_some()).await?;
        }
    }

    // Resolve placeholder URLs in structure: https://placeholder.invalid -> origin
    // (both escaped JSON slashes `https:\/\/placeholder.invalid` and unescaped, matching `Api#resolve_placeholders`)
    let escaped_origin = call.origin.replace('/', "\\/");
    let resolved_structure = raw_structure
        .replace("https:\\/\\/placeholder.invalid", &escaped_origin)
        .replace("https://placeholder.invalid", &call.origin);
    let mut view_val: Option<Value> = match serde_json::from_str::<Value>(&resolved_structure) {
        Ok(v) => Some(v),
        Err(_) if splice_raw => None,
        Err(e) => return Err(Fallback::after_write(e)),
    };
    if let Some(v) = view_val.as_mut().filter(|_| !call.enc.string_ids) {
        unstringify_ids(v);
    }

    // Load participants
    let include_context_card_info = call.params.boolean("include_context_card_info");
    let include_enrollment_state =
        call.params.get("include_enrollment_state").is_some_and(|s| !s.is_empty() && s != "false")
            && read_as_admin;

    let mut enroll_by_user: HashMap<i64, Vec<(String, String, Option<String>)>> = HashMap::new();
    let enrollment_course_id = match &ctx {
        ResolvedContext::Course(c) => Some(c.id),
        ResolvedContext::Group(g) if g.context_type == "Course" => Some(g.context_id),
        _ => None,
    };
    if (include_enrollment_state || include_context_card_info) && !participant_ids.is_empty() {
        if let Some(ecid) = enrollment_course_id {
            for (uid, kind, ws, es) in
                ddb::enrollment_states_for_users_in_course(pool, ecid, &participant_ids).await?
            {
                enroll_by_user.entry(uid).or_default().push((kind, ws, es));
            }
        }
    }

    let rows = Rows::load(
        pool,
        &Need {
            course: enrollment_course_id,
            users: participant_ids.clone(),
            viewer: Some(me),
            ..Need::default()
        },
        call.ctx.domain_root_account.id,
    )
    .await?;
    let mut p_gscope = rows.policy_scope(Some(me), call.ctx.domain_root_account.id);
    if let ResolvedContext::Group(g) = &ctx {
        p_gscope.groups.push(g.id);
        p_gscope
            .accounts
            .extend([AccountId(g.account_id), AccountId(g.root_account_id)]);
    }
    let mut p_perm = DiscPerm::load(
        &call,
        &p_gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;

    // `Shard.partition_by_shard`: shards in first-appearance order, and
    // `User.where(id:)` within each comes in table order
    let mut sorted_pids = ddb::user_ids_in_table_order(pool, &participant_ids).await?;
    let mut shards: Vec<i64> = Vec::new();
    for &id in &participant_ids {
        let shard = canvas_core::id::GlobalId(id).shard();
        if !shards.contains(&shard) {
            shards.push(shard);
        }
    }
    sorted_pids.sort_by_key(|&id| shards.iter().position(|&s| s == canvas_core::id::GlobalId(id).shard()));
    let participants_json: Vec<Value> = p_perm
        .ask(|p| -> Result<Vec<Value>, Fallback> {
            let v = view(&call, p, &rows);
            let mut out = Vec::new();
            for &uid in &sorted_pids {
                if !rows.users.contains_key(&uid) {
                    continue;
                }
                let mut umap = match ctx.kind() {
                    ContextKind::Course(cid) => v.user_display_json(uid, Some(cid), &[])?,
                    ContextKind::Group(gid) => {
                        let mut m = v.user_display_json(uid, None, &[])?;
                        m.insert(
                            "html_url".into(),
                            format!(
                                "{}/groups/{}/users/{}",
                                call.origin,
                                canvas_core::id::GlobalId(gid).to_param(),
                                canvas_core::id::GlobalId(uid).to_param()
                            )
                            .into(),
                        );
                        m
                    }
                };
                if include_enrollment_state {
                    let enrolls = enroll_by_user.get(&uid).map(Vec::as_slice).unwrap_or(&[]);
                    let is_inactive = !enrolls.is_empty()
                        && enrolls.iter().all(|(_, ws, es)| {
                            es.as_deref() == Some("inactive") || ws == "inactive"
                        });
                    umap.insert("isInactive".into(), is_inactive.into());
                }
                if include_context_card_info {
                    let enrolls = enroll_by_user.get(&uid).map(Vec::as_slice).unwrap_or(&[]);
                    let is_student = enrolls.iter().any(|(k, _, _)| k == "StudentEnrollment");
                    umap.insert("is_student".into(), is_student.into());
                    if let Some(ecid) = enrollment_course_id {
                        umap.insert("course_id".into(), Value::String(ecid.to_string()));
                    }
                }
                out.push(Value::Object(umap));
            }
            Ok(out)
        })
        .await??;

    // `DiscussionEntryParticipant.read_entry_ids`, `forced_read_state_entry_ids`
    // and `entry_ratings` key on no primary key, so Rails runs them on the
    // request (login) shard: a remote topic's participants are never found.
    let on_request_shard = canvas_core::id::GlobalId(topic.id).shard() == 0;
    let read_ids: HashSet<i64> = if on_request_shard {
        ddb::read_entry_ids(pool, &entry_ids, me).await?.into_iter().collect()
    } else {
        HashSet::new()
    };
    let unread_entries: Vec<Value> = entry_ids
        .iter()
        .copied()
        .filter(|id| !read_ids.contains(id))
        .map(|id| {
            if call.enc.string_ids {
                Value::String(id.to_string())
            } else {
                Value::from(id)
            }
        })
        .collect();

    let forced_ids = if on_request_shard {
        ddb::forced_read_state_entry_ids(pool, &entry_ids, me).await?
    } else {
        Vec::new()
    };
    let forced_entries: Vec<Value> = forced_ids
        .into_iter()
        .map(|id| {
            if call.enc.string_ids {
                Value::String(id.to_string())
            } else {
                Value::from(id)
            }
        })
        .collect();

    let mut entry_ratings = Map::new();
    if topic.allow_rating && on_request_shard {
        let ratings: BTreeMap<i64, i32> = ddb::entry_ratings(pool, &entry_ids, me)
            .await?
            .into_iter()
            .collect();
        for (eid, rating) in ratings {
            entry_ratings.insert(eid.to_string(), Value::from(rating));
        }
    }

    // Match Rails `DiscussionTopicsApiController#view` manual JSON framing:
    // `"{ \"unread_entries\": ..., \"forced_entries\": ..., ... }"`
    if let Some((css, js)) = &mobile_overrides {
        // `MaterializedView.include_mobile_overrides` on the view and new entries
        if let Some(v) = view_val.as_mut() {
            include_mobile_overrides(v, css, js)?;
        }
        for e in &mut new_entries_json {
            include_mobile_overrides(e, css, js)?;
        }
    }
    let s_unread = call.enc.encode(Value::Array(unread_entries));
    let s_forced = call.enc.encode(Value::Array(forced_entries));
    let s_ratings = call.enc.encode(Value::Object(entry_ratings));
    let s_parts = call.enc.encode(Value::Array(participants_json));
    let s_view = match view_val {
        Some(v) => call.enc.encode(v),
        None => resolved_structure.clone(),
    };
    let s_new = call.enc.encode(Value::Array(new_entries_json));
    // `log_asset_access(@topic, "topics", "topics")`, logged once nothing can fall back
    super::log_topic_view(pool, &ctx, me, topic.id, topic.title.as_deref(), now).await?;
    let raw_body = format!(
        "{{ \"unread_entries\": {s_unread}, \"forced_entries\": {s_forced}, \"entry_ratings\": {s_ratings}, \"participants\": {s_parts}, \"view\": {s_view}, \"new_entries\": {s_new} }}"
    );
    let mut res = axum::response::IntoResponse::into_response((StatusCode::OK, raw_body));
    res.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(crate::api::json::CONTENT_TYPE),
    );
    Ok(res)
}

fn type_mismatch(column: &str, class: &str, inspected: &str) -> Fallback {
    Fallback::raised(
        "ActiveRecord::SerializationTypeMismatch",
        format!("can't load `{column}`: was supposed to be a Array, but was a {class}. -- {inspected}"),
    )
}

/// `serialize :participants_array, type: Array` (and `entry_ids_array`): a NULL column
/// loads as `[]`; a stored value that isn't an Array raises `SerializationTypeMismatch`.
fn parse_yaml_i64_array(raw: Option<&str>, column: &str) -> Result<Vec<i64>, Fallback> {
    use canvas_core::yaml::Value as Y;
    let Some(text) = raw else {
        return Ok(vec![]);
    };
    let arr = match crate::api::raised::yaml(text)? {
        Y::Array(items) => items,
        // `"... but was a #{obj.class}. -- #{obj.inspect}"`, raised after the rebuild's enqueue
        Y::Int(i) => return Err(type_mismatch(column, "Integer", &i.to_string())),
        _ => return Err(Fallback::after_write(format!("{column} is not an Array"))),
    };
    Ok(arr
        .iter()
        .filter_map(|item| match item {
            Y::Int(i) => Some(*i),
            Y::Str(s) => s.parse::<i64>().ok(),
            _ => None,
        })
        .collect())
}

fn unstringify_ids(val: &mut Value) {
    match val {
        Value::Array(arr) => {
            for v in arr {
                unstringify_ids(v);
            }
        }
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if k == "id" || k.ends_with("_id") {
                    if let Value::String(s) = v {
                        if let Ok(n) = s.parse::<i64>() {
                            *v = Value::from(n);
                            continue;
                        }
                    }
                }
                unstringify_ids(v);
            }
        }
        _ => {}
    }
}

/// `DiscussionTopicsApiController#add_entry` (`POST .../entries`)
pub(crate) async fn add_entry(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    lang: Option<String>,
    upload: Option<UploadedFile>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    // Check `:reply` / entry `:create` permission for fast-path 403
    let gscope = context_base_scope(&ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let can_reply = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            p.grants(dt, Some(UserId(me)), "reply")
        })
        .await?;
    if !can_reply && !topic.is_announcement() {
        return Ok(unauthorized(&call));
    }
    super::entry_create::create_entry(&call, &ctx, topic.id, None, me, upload).await
}

/// `DiscussionTopicsApiController#add_reply` (`POST .../entries/:entry_id/replies`)
pub(crate) async fn add_reply(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    entry_raw: String,
    lang: Option<String>,
    upload: Option<UploadedFile>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    let entry_id = parse_local_id(&entry_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let vids = visible_topic_ids(&call, &ctx, &topic, me).await?;
    if ddb::find_active_entry_in_topics(pool, &vids, entry_id)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let parent = super::entry_create::Parent { id: entry_id };
    super::entry_create::create_entry(&call, &ctx, topic.id, Some(parent), me, upload).await
}

/// `DiscussionEntriesController#update` (`PUT .../entries/:entry_id`)
pub(crate) async fn update_entry(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    entry_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let topic_id = parse_local_id(&topic_raw)?;
    let entry_id = parse_local_id(&entry_raw)?;
    let pool = call.ctx.app.db.default_pool();

    let base_scope = context_base_scope(&ctx, Some(me));
    let mut bperm = DiscPerm::load(
        &call,
        &base_scope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    if !bperm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(entry) = ddb::find_entry_in_topic(pool, topic.id, entry_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if entry.deleted() {
        return Ok(call.error(ApiError::NotFound));
    }

    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &base_scope, &cw, &FilesScope::default()).await?;
    let can_update = perm
        .ask(|p| {
            let de = &p.facts.coursework.discussion_entries[&entry.id];
            p.grants(de, Some(UserId(me)), "update")
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    match apply_entry_update(&call, &ctx, &topic, &entry, me, super::entry_create::EntrySave::ApiUpdate).await? {
        Ok(out) => Ok(call.json(out)),
        // `render json: @entry.errors, status: :bad_request`
        Err(errors) => Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": errors }))),
    }
}

fn entry_param<'a>(call: &'a Call, key: &str) -> Option<&'a api::Param> {
    match call.params.value("discussion_entry") {
        Some(api::Param::Hash(h)) => h.get(key),
        _ => call.params.value(key),
    }
}

/// Strong parameters permit message first, then plaintext_message. The
/// model's second setter wins even if both keys were supplied in reverse.
pub(super) fn entry_message(call: &Call) -> Option<String> {
    if let Some(plain) = entry_param(call, "plaintext_message").and_then(api::Param::text) {
        return Some(crate::user_content::format_message(plain, "en"));
    }
    entry_param(call, "message").and_then(api::Param::text).map(str::to_owned)
}

pub(super) fn plaintext_entry(call: &Call) -> bool {
    entry_param(call, "plaintext_message").and_then(api::Param::text).is_some()
}

/// DiscussionEntriesController#can_attach? reads the nested uploaded_data
/// before saving. Invalid indexing raises even on an otherwise valid entry.
pub(super) fn entry_upload(call: &Call) -> Result<Option<&api::Param>, Fallback> {
    use api::Param;
    match call.params.value("attachment") {
        Some(Param::Hash(h)) => {
            let data = h.get("uploaded_data").filter(|v| !v.blank() && !matches!(v, Param::Bool(_)));
            Ok(data)
        }
        Some(Param::Str(_) | Param::List(_) | Param::Num(_)) => {
            Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()))
        }
        Some(v @ Param::Bool(true)) => Err(Fallback::no_method_on("[]", v)),
        _ => Ok(None),
    }
}

/// The write half of `DiscussionEntriesController#update` once the topic and
/// entry are found and `:update` is granted; returns `discussion_entry_api_json`,
/// or the model errors of a save that failed validation (nothing written).
pub(crate) async fn apply_entry_update(
    call: &Call,
    ctx: &ResolvedContext,
    topic: &ddb::TopicRow,
    entry: &ddb::EntryRow,
    me: i64,
    save: super::entry_create::EntrySave,
) -> Result<Result<serde_json::Value, serde_json::Value>, Fallback> {
    let attachment = entry_upload(call)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // mention stream items serialize times in the request's `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let new_msg = entry_message(call);
    let clean_msg = match new_msg.as_deref() {
        Some(m) => {
            let (clean, too_long) =
                super::topics::sanitize_entry_message_html(call, m, plaintext_entry(call)).await?;
            if too_long {
                return Ok(Err(json!({
                    "message": super::topics::message_too_long_error(super::topics::ENTRY_MESSAGE_MAX_CHARS)
                })));
            }
            Some(clean)
        }
        None => None,
    };
    let new_mention_user_ids: Vec<i64> = if let Some(ref cm) = clean_msg {
        let candidate_ids = super::entry_create::extract_data_mention_ids(cm)?;
        if candidate_ids.is_empty() {
            Vec::new()
        } else {
            let valid_ids = canvas_db::graphql_wave7::existing_user_ids(pool, &candidate_ids).await?;
            let existing_ids = ddb::existing_mention_user_ids(pool, entry.id).await?;
            valid_ids.into_iter().filter(|id| !existing_ids.contains(id)).collect()
        }
    } else {
        Vec::new()
    };
    let mention_broadcast = if new_mention_user_ids.is_empty() {
        None
    } else {
        // `discussion_entry.user.short_name` on a user-less entry
        let Some(author) = entry.user_id else {
            return Err(Fallback::raised("NoMethodError", "undefined method 'short_name' for nil".into()));
        };
        let readable = super::entry_create::mention_readers(
            call,
            ctx,
            (topic.id, topic.root_topic_id),
            topic.assignment_id,
            author,
            &new_mention_user_ids,
        )
        .await?;
        let entry_facts = crate::notifications::EntryFacts {
            topic_id: topic.id,
            topic_user_id: topic.user_id,
            title: topic.title.as_deref().unwrap_or(""),
            is_announcement: topic.is_announcement(),
            anonymous: topic.anonymous_state.is_some(),
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            graded: topic.assignment_id.is_some(),
            root_account_id: topic.root_account_id,
            author,
            message: clean_msg.as_deref().unwrap_or(""),
        };
        crate::notifications::plan_mentions(
            pool,
            &crate::notifications::MentionFacts {
                entry: &entry_facts,
                mentioned: &new_mention_user_ids,
                readable: &readable,
            },
        )
        .await?
    };

    let rewritten_msg: Option<Option<String>> = if let Some(ref cm) = clean_msg {
        Some(
            super::topics::resolve_disc_api_user_content(
                call,
                &ctx,
                me,
                Some(cm.as_str()),
                &format!("discussion_entry_{}", entry.id),
            )
            .await?,
        )
    } else {
        None
    };

    let remove_attachment = entry_param(call, "remove_attachment").and_then(api::Param::text) == Some("1")
        || matches!(call.params.value("attachment"), None | Some(api::Param::Null));

    let ucreq = crate::user_content::Req::from(call);
    let associations = match clean_msg.as_deref() {
        Some(m) if entry.message.as_deref() != Some(m) => Some(
            crate::user_content::plan_associations(
                &ucreq,
                Some(m),
                &crate::user_content::Owner {
                    class: "DiscussionEntry",
                    id: Some(entry.id),
                    context: Some((ctx.context_type(), ctx.id())),
                    root_account_id: Some(entry.root_account_id),
                    concern: None,
                },
                Some(me),
            )
            .await?,
        ),
        _ => None,
    };
    // `send_lti_asset_processor_notification`'s change check
    let notifies = clean_msg.as_deref().is_some_and(|m| entry.message.as_deref() != Some(m))
        || (remove_attachment && entry.attachment_id.is_some());
    if notifies {
        crate::routes::lti::asset_processor_entry_precheck(&call.ctx, topic.assignment_id, entry.root_account_id, Some(me)).await?;
    }
    let updated = ddb::update_entry_message(
        pool,
        entry.id,
        topic.id,
        me,
        entry.root_account_id,
        entry.message.as_deref(),
        entry.updated_at,
        clean_msg.as_deref(),
        remove_attachment,
        now,
    )
    .await?;
    if let Some(a) = &associations {
        a.apply(&ucreq, entry.id).await?;
    }
    // `context_module_action_later` on the save (inline outside production)
    if let (Some(course_id), Some(author)) = (super::module_action::context_course_id(ctx), entry.user_id) {
        super::module_action::topic_module_action(&call.ctx, course_id, author, &topic, super::module_action::ModuleAction::Contributed)
            .await
            .map_err(Fallback::after_write)?;
    }
    // `send_lti_asset_processor_notification`
    if notifies {
        crate::routes::lti::notify_asset_processors_of_entry_ctx(&call.ctx, crate::routes::lti::AssetProcessorEntrySave {
            entry: entry.id, user: entry.user_id, assignment: topic.assignment_id, root_account: entry.root_account_id,
            deleted: false, current_user: Some(me),
        }).await.map_err(crate::routes::lti::after_notify)?;
    }
    // `update_discussion`'s view job, then `parse_and_create_mentions`
    super::entry_create::enqueue_create_materialized_view(pool, topic.id, now).await?;
    if !new_mention_user_ids.is_empty() {
        canvas_db::graphql_wave7::insert_mentions(
            pool,
            entry.id,
            &new_mention_user_ids,
            entry.root_account_id,
            now,
        )
        .await?;
        let short_name = match &ctx {
            ResolvedContext::Course(c) => ddb::course_code(pool, c.id)
                .await
                .map_err(Fallback::after_write)?
                .unwrap_or_default(),
            ResolvedContext::Group(g) => canvas_db::graphql_discussions::find_group_context(pool, g.id)
                .await
                .map_err(Fallback::after_write)?
                .and_then(|gr| gr.name)
                .unwrap_or_default(),
        };
        let can_see = if topic.require_initial_post {
            let cid = matches!(ctx, ResolvedContext::Course(_)).then_some(topic.context_id);
            Some(
                canvas_db::graphql_wave7::topic_user_ids_who_have_posted_and_admins(pool, topic.id, cid)
                    .await
                    .map_err(Fallback::after_write)?,
            )
        } else {
            None
        };
        super::entry_create::upsert_mention_stream_item(
            pool,
            &zone,
            entry.id,
            topic.title.as_deref(),
            ctx.context_type(),
            ctx.id(),
            can_see.as_deref(),
            &short_name,
            &new_mention_user_ids,
            entry.user_id,
            save,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        if let Some(b) = mention_broadcast {
            let mentions = canvas_db::graphql_wave7::entry_mention_users(pool, entry.id).await.map_err(Fallback::after_write)?;
            b.send(pool, &crate::notifications::base_url(&call.ctx), entry.id, &mentions, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    if let Some(data) = attachment {
        return Err(super::entry_create::upload_error(call, data));
    }

    let eargs = EntryArgs {
        context: ctx.kind(),
        include_user_name: true,
        include_subentries: false,
        include_display_user: false,
        include_read_state: true,
        placeholder_host: false,
        no_avatar_fallback: false,
    };
    serialize_single_entry(call, ctx, updated.id, eargs, rewritten_msg).await.map(Ok).map_err(Fallback::after_write)
}

/// `DiscussionEntriesController#destroy` (`DELETE .../entries/:entry_id`)
pub(crate) async fn destroy_entry(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    entry_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let topic_id = parse_local_id(&topic_raw)?;
    let entry_id = parse_local_id(&entry_raw)?;
    let pool = call.ctx.app.db.default_pool();

    let base_scope = context_base_scope(&ctx, Some(me));
    let mut bperm = DiscPerm::load(
        &call,
        &base_scope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;
    if !bperm
        .ask(|p| context_can(p, &ctx, Some(UserId(me)), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(entry) = ddb::find_entry_in_topic(pool, topic.id, entry_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    if !destroy_entry_saves(&call, &ctx, &base_scope, &topic, &entry, me).await? {
        return Ok(unauthorized(&call));
    }
    Ok(no_content())
}

/// `authorized_action(@entry, :delete)` then `DiscussionEntry#destroy`: the
/// deleted save and its side effects. `false` when the user may not delete it.
pub(crate) async fn destroy_entry_saves(
    call: &Call,
    ctx: &ResolvedContext,
    base_scope: &canvas_policy::enrollment_facts::GroupScope,
    topic: &TopicRow,
    entry: &ddb::EntryRow,
    me: i64,
) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut scope = base_scope.clone();
    scope.users.extend(entry.user_id.map(UserId));
    let mut perm = DiscPerm::load(call, &scope, &cw, &FilesScope::default()).await?;
    let (can_delete, author_reads_as_admin) = perm
        .ask(|p| {
            let de = &p.facts.coursework.discussion_entries[&entry.id];
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (
                p.grants(de, Some(UserId(me)), "delete"),
                entry.user_id.is_some_and(|u| p.grants(dt, Some(UserId(u)), "read_as_admin")),
            )
        })
        .await?;
    if !can_delete {
        return Ok(false);
    }

    let mut submission = None;
    // a checkpointed topic's entry: the checkpoint submission it counted for,
    // and whether `aggregate_checkpoint_submissions` runs on its save
    let mut checkpoint = None;
    if let (Some(aid), Some(author)) = (topic.assignment_id, entry.user_id) {
        let parent = canvas_db::graphql_wave7::find_graded_topic_assignment(pool, aid).await?;
        let subs = canvas_db::graphql_wave10::checkpoint_sub_assignments(pool, aid).await?;
        if parent.as_ref().is_some_and(|a| a.has_sub_assignments) && subs.len() == 2 {
            let tag = if entry.parent_id.is_some() { "reply_to_entry" } else { "reply_to_topic" };
            if let Some((cp_aid, _)) = subs.iter().find(|(_, t)| t == tag) {
                if let Some((sid, _, _)) = canvas_db::graphql_wave10::find_submission_basic(pool, *cp_aid, author).await? {
                    let aggregate = match ctx {
                        ResolvedContext::Course(c) => checkpoints_enabled(call, c.account_id).await?,
                        ResolvedContext::Group(_) => false,
                    };
                    checkpoint = Some((sid, author, aid, aggregate));
                }
            }
        } else if let Some((sid, _, _)) = canvas_db::graphql_wave10::find_submission_basic(pool, aid, author).await? {
            submission = Some((sid, author));
        }
    }

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    if !entry.deleted() {
        crate::routes::lti::asset_processor_entry_precheck(&call.ctx, topic.assignment_id, entry.root_account_id, Some(me)).await?;
    }
    ddb::soft_delete_entry(pool, entry.id, topic.id, me, now).await?;
    if !entry.deleted() {
        crate::routes::lti::notify_asset_processors_of_entry_ctx(&call.ctx, crate::routes::lti::AssetProcessorEntrySave {
            entry: entry.id, user: entry.user_id, assignment: topic.assignment_id, root_account: entry.root_account_id,
            deleted: true, current_user: Some(me),
        }).await.map_err(crate::routes::lti::after_notify)?;
    }
    // DiscussionTopic#context_module_action(:deleted) only updates the
    // submission. It never advances module progression.
    if let Some((sid, author)) = submission {
        super::entry_create::sync_entry_attachments(pool, topic.id, author, sid, topic.root_account_id, now)
            .await.map_err(Fallback::after_write)?;
    }
    // `clear_stream_items_on_destroy` regenerates the topic's item from the
    // reloaded topic
    let short_name = match ctx {
        ResolvedContext::Course(c) => ddb::course_code(pool, c.id).await.map_err(Fallback::after_write)?,
        ResolvedContext::Group(g) => g.name.clone(),
    };
    crate::routes::graphql::regenerate_topic_stream_item(
        pool,
        topic.id,
        short_name.as_deref().unwrap_or(""),
        crate::routes::graphql::StreamTimes::Regenerated(&zone),
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    // `update_topic_subscription`: an author who can no longer see the posts
    // is unsubscribed (a write only when they had subscribed explicitly)
    if let (true, Some(author), false) = (topic.require_initial_post, entry.user_id, author_reads_as_admin) {
        let course_id = super::module_action::context_course_id(ctx);
        ddb::unsubscribe_author_without_posts(pool, topic.id, author, course_id, now).await?;
    }
    super::entry_create::enqueue_create_materialized_view(pool, topic.id, now).await?;
    if let Some((sid, author, parent_id, aggregate)) = checkpoint {
        use canvas_db::graphql_wave10 as gw10;
        let replies = entry.parent_id.is_some();
        let count = gw10::active_user_entries_summary(pool, topic.id, author)
            .await?
            .iter()
            .filter(|(_, is_reply)| *is_reply == replies)
            .count();
        let unsubmit = count == 0 || (replies && (count as i64) < i64::from(topic.reply_to_entry_required_count));
        if unsubmit {
            gw10::mark_submission_unsubmitted(pool, sid, now).await?;
            canvas_db::submission_callbacks::touch_user(pool, author, now).await?;
            super::entry_create::refresh_submission_version(
                pool, sid, &["assignment_id", "workflow_state", "submission_type", "submitted_at", "grade"],
            ).await?;
            if aggregate {
                canvas_db::submissions_grading::aggregate_checkpoint_submissions(pool, parent_id, author, now).await?;
            }
        }
    }
    if let Some((sid, author)) = submission {
        use canvas_db::graphql_wave10 as gw10;
        let active = gw10::active_user_entries_summary(pool, topic.id, author).await?;
        match active.first() {
            None => {
                gw10::mark_submission_unsubmitted(pool, sid, now).await?;
                canvas_db::submission_callbacks::touch_user(pool, author, now).await?;
                super::entry_create::refresh_submission_version(
                    pool, sid, &["assignment_id", "workflow_state", "submission_type", "submitted_at", "grade"],
                ).await?;
            }
            Some((date, _)) if *date > entry.created_at => {
                gw10::update_submission_submitted_at(pool, sid, *date, now).await?;
                canvas_db::submission_callbacks::touch_user(pool, author, now).await?;
                super::entry_create::refresh_submission_version(
                    pool, sid, &["assignment_id", "submitted_at", "grade"],
                ).await?;
            }
            _ => {}
        }
    }
    Ok(true)
}

/// `DiscussionTopicsApiController#rate_entry` (`POST .../entries/:entry_id/rating`)
pub(crate) async fn rate_entry(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    entry_raw: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    if check_initial_post(&call, &ctx, &topic, me).await? {
        return Ok(forbidden_require_initial_post(&call));
    }
    let entry_id = parse_local_id(&entry_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(entry) = ddb::find_entry_in_topic(pool, topic.id, entry_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let rating = call
        .params
        .get("rating")
        .map(api::paginate::ruby_to_i)
        .unwrap_or(0);
    if rating != 0 && rating != 1 {
        return Ok(call
            .enc
            .render(StatusCode::BAD_REQUEST, json!({ "message": "Invalid rating given" })));
    }

    let gscope = context_base_scope(&ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let can_rate = perm
        .ask(|p| {
            let de = &p.facts.coursework.discussion_entries[&entry.id];
            p.grants(de, Some(UserId(me)), "rate")
        })
        .await?;
    if !can_rate {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let changed =
        ddb::change_entry_rating(pool, entry.id, me, entry.root_account_id, rating as i32, now)
            .await?;
    if changed {
        super::entry_create::enqueue_create_materialized_view(pool, topic.id, now).await?;
    }
    Ok(no_content())
}

/// `Nokogiri::HTML5.fragment(message)` plus `Api::Html::Content.add_overrides_to_html`:
/// a `<link>` per CSS override first, a `<script>` per JS override last.
fn include_mobile_overrides(v: &mut Value, css: &[String], js: &[String]) -> Result<(), Fallback> {
    match v {
        Value::Array(items) => {
            for item in items {
                include_mobile_overrides(item, css, js)?;
            }
        }
        Value::Object(entry) => {
            if let Some(Value::String(m)) = entry.get_mut("message") {
                if !m.chars().all(char::is_whitespace) {
                    let frag = canvas_a11y::user_content::fragment_to_html(m)
                        .map_err(crate::user_content::gumbo_limit)?;
                    *m = crate::user_content::add_overrides_to_html(&frag, css, js);
                }
            }
            if let Some(replies) = entry.get_mut("replies") {
                include_mobile_overrides(replies, css, js)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// `context.discussion_checkpoints_enabled?`: the course account's flag.
pub(super) async fn checkpoints_enabled(call: &Call, account_id: i64) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let acct = canvas_flags::Target::account(&env, account_id).await?;
    Ok(env.feature_enabled(&acct, "discussion_checkpoints").await?)
}

/// Build replies bottom-up. A parent absent at the time of a visit makes
/// the entry a root, as in MaterializedView#build_materialized_view.
pub async fn serialize_materialized_entries(
    call: &Call,
    topic: &ddb::TopicRow,
) -> Result<(String, Vec<Option<i64>>, Vec<i64>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let ctx = if topic.context_type == "Course" {
        ResolvedContext::Course(
            canvas_db::serializer_rows::courses(pool, &[topic.context_id])
                .await?
                .into_iter()
                .next()
                .ok_or(Fallback::NOT_FOUND)?,
        )
    } else {
        ResolvedContext::Group(
            ddb::groups_by_ids(pool, &[topic.context_id])
                .await?
                .into_iter()
                .next()
                .ok_or(Fallback::NOT_FOUND)?,
        )
    };
    let rows = ddb::all_topic_entries_ordered(pool, topic.id, topic.sort_by_rating).await?;
    let mut users = Vec::new();
    let mut seen = HashSet::new();
    let mut positions = std::collections::HashMap::new();
    let mut ids = Vec::with_capacity(rows.len());
    let mut parents = Vec::with_capacity(rows.len());
    for row in &rows {
        for uid in std::iter::once(row.user_id).chain(row.editor_id.map(Some)) {
            if seen.insert(uid) {
                users.push(uid)
            }
        }
        parents.push(row.parent_id.and_then(|p| positions.get(&p).copied()));
        positions.insert(row.id, ids.len());
        ids.push(row.id);
    }
    let mut json = Vec::with_capacity(rows.len());
    for batch in ids.chunks(1000) {
        let args = EntryArgs {
            context: ctx.kind(),
            include_user_name: false,
            include_subentries: false,
            include_display_user: false,
            include_read_state: false,
            placeholder_host: true,
            no_avatar_fallback: false,
        };
        json.extend(serialize_entries_with(call, &ctx, batch, args, false).await?);
    }
    let mut children = vec![Vec::new(); json.len()];
    let mut roots = vec![];
    for (i, mut entry) in json.into_iter().enumerate().rev() {
        if !children[i].is_empty() {
            children[i].reverse();
            entry["replies"] = Value::Array(std::mem::take(&mut children[i]));
        }
        if let Some(p) = parents[i] {
            children[p].push(entry)
        } else {
            roots.push(entry)
        }
    }
    roots.reverse();
    let mut view = Value::Array(roots);
    crate::api::json::stringify_ids(&mut view);
    Ok((
        crate::api::json::escape_html_entities(&view.to_string()),
        users,
        ids,
    ))
}
