//! `DiscussionTopicsApiController` entry & view actions (`entries`, `replies`,
//! `entry_list`, `view`, `add_entry`, `add_reply`, `rate_entry`) and
//! `DiscussionEntriesController` (`update`, `destroy`).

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
    let topic_id = parse_local_id(topic_raw, "non-numeric topic_id")?;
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
        topic.id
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

    let entry_id = parse_local_id(&entry_raw, "non-numeric entry_id")?;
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
        topic.id,
        parent.id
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
        ids.push(parse_local_id(raw, "non-numeric entry_list id")?);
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
        topic.id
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

    // Check materialized view: if missing or empty, fallback to Rails; if stale (`updated_at < topic.updated_at`),
    // Rails `handle_asynchronously :update_materialized_view` enqueues a delayed job and serves the existing JSON.
    let Some(mv) = ddb::find_materialized_view(pool, topic.id).await? else {
        return Err(Fallback("discussion_topic#view no materialized view"));
    };
    let Some(raw_structure) = mv.json_structure.as_deref().filter(|s| !s.is_empty()) else {
        return Err(Fallback("discussion_topic#view empty materialized view"));
    };
    if mv.updated_at < topic.updated_at {
        enqueue_materialized_view_update(pool, topic.id, call.ctx.clock.now_naive()).await?;
    }

    let include_new_entries = call.params.boolean("include_new_entries");
    let mut participant_ids = parse_yaml_i64_array(mv.participants_array.as_deref())?;
    let mut entry_ids = parse_yaml_i64_array(mv.entry_ids_array.as_deref())?;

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
    let mut view_val: Value =
        serde_json::from_str(&resolved_structure).map_err(|_| Fallback("materialized_view json parse"))?;
    if !call.enc.string_ids {
        unstringify_ids(&mut view_val);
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
        let Some(ecid) = enrollment_course_id else {
            return Err(Fallback("view include_enrollment_state on non-course group"));
        };
        for (uid, kind, ws, es) in
            ddb::enrollment_states_for_users_in_course(pool, ecid, &participant_ids).await?
        {
            enroll_by_user.entry(uid).or_default().push((kind, ws, es));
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

    let mut sorted_pids = participant_ids.clone();
    sorted_pids.sort_unstable();
    sorted_pids.dedup();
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
                            format!("{}/groups/{gid}/users/{uid}", call.origin).into(),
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

    let read_ids: HashSet<i64> = ddb::read_entry_ids(pool, &entry_ids, me)
        .await?
        .into_iter()
        .collect();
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

    let forced_ids = ddb::forced_read_state_entry_ids(pool, &entry_ids, me).await?;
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
    if topic.allow_rating {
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
        include_mobile_overrides(&mut view_val, css, js)?;
        for e in &mut new_entries_json {
            include_mobile_overrides(e, css, js)?;
        }
    }
    let s_unread = call.enc.encode(Value::Array(unread_entries));
    let s_forced = call.enc.encode(Value::Array(forced_entries));
    let s_ratings = call.enc.encode(Value::Object(entry_ratings));
    let s_parts = call.enc.encode(Value::Array(participants_json));
    let s_view = call.enc.encode(view_val);
    let s_new = call.enc.encode(Value::Array(new_entries_json));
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


fn parse_yaml_i64_array(raw: Option<&str>) -> Result<Vec<i64>, Fallback> {
    let Some(text) = raw else {
        return Ok(vec![]);
    };
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "--- []" || trimmed == "[]" {
        return Ok(vec![]);
    }
    let docs = yaml_rust2::YamlLoader::load_from_str(trimmed)
        .map_err(|_| Fallback("materialized_view yaml parse"))?;
    let Some(doc) = docs.first() else {
        return Ok(vec![]);
    };
    let Some(arr) = doc.as_vec() else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(i) = item.as_i64() {
            out.push(i);
        } else if let Some(s) = item.as_str() {
            if let Ok(i) = s.parse::<i64>() {
                out.push(i);
            }
        }
    }
    Ok(out)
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
    let entry_id = parse_local_id(&entry_raw, "non-numeric entry_id")?;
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
    if call.params.has("attachment") {
        return Err(Fallback("discussion_entry#update attachment"));
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let topic_id = parse_local_id(&topic_raw, "non-numeric topic_id")?;
    let entry_id = parse_local_id(&entry_raw, "non-numeric entry_id")?;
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

    let out = apply_entry_update(&call, &ctx, &topic, &entry, me).await?;
    Ok(call.json(out))
}

/// The write half of `DiscussionEntriesController#update` once the topic and
/// entry are found and `:update` is granted; returns `discussion_entry_api_json`.
pub(crate) async fn apply_entry_update(
    call: &Call,
    ctx: &ResolvedContext,
    topic: &ddb::TopicRow,
    entry: &ddb::EntryRow,
    me: i64,
) -> Result<serde_json::Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // Extract message from `discussion_entry[message]` or top-level `message`
    let html_msg: Option<&str> = call
        .params
        .get("discussion_entry[message]")
        .or_else(|| call.params.get("message"));
    // `plaintext_message=` is `format_message(val)`: escaping, `<br/>` for newlines and
    // autolinked URLs; text that needs none of them comes through unchanged
    let plaintext: Option<&str> = call
        .params
        .get("discussion_entry[plaintext_message]")
        .or_else(|| call.params.get("plaintext_message"));
    let new_msg: Option<&str> = match (html_msg, plaintext) {
        (m, None) => m,
        (None, Some(t))
            if !t.contains(['<', '>', '&', '"', '\'', '\n', '\r', '@', '/', ':'])
                && !t.to_ascii_lowercase().contains("www.") =>
        {
            Some(t)
        }
        _ => return Err(Fallback("discussion_entry#update plaintext_message")),
    };
    let clean_msg: Option<String> = match new_msg {
        Some(m) => {
            Some(super::topics::sanitize_entry_message_html(&call, m, super::topics::ENTRY_MESSAGE_MAX_CHARS).await?)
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
    if !new_mention_user_ids.is_empty()
        && canvas_db::graphql_wave7::has_any_notification(pool, &["Discussion Mention"]).await?
    {
        return Err(Fallback("discussion_entry#update mention notification"));
    }
    if topic.root_topic_id.is_some() {
        return Err(Fallback("discussion_entry#update root_topic"));
    }
    let has_mv = ddb::find_materialized_view(pool, topic.id).await?.is_some();

    let rewritten_msg: Option<Option<String>> = if let Some(ref cm) = clean_msg {
        Some(
            super::topics::resolve_disc_api_user_content(
                &call,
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

    let remove_attachment = call
        .params
        .get("discussion_entry[remove_attachment]")
        .or_else(|| call.params.get("remove_attachment"))
        == Some("1")
        || !call.params.has("attachment");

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
            entry.id,
            topic.title.as_deref(),
            ctx.context_type(),
            ctx.id(),
            can_see.as_deref(),
            &short_name,
            &new_mention_user_ids,
            entry.user_id,
            true,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    if has_mv {
        enqueue_materialized_view_update(pool, topic.id, now).await?;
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
    serialize_single_entry(call, ctx, updated.id, eargs, rewritten_msg).await.map_err(Fallback::after_write)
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
    let topic_id = parse_local_id(&topic_raw, "non-numeric topic_id")?;
    let entry_id = parse_local_id(&entry_raw, "non-numeric entry_id")?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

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

    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &base_scope, &cw, &FilesScope::default()).await?;
    let can_delete = perm
        .ask(|p| {
            let de = &p.facts.coursework.discussion_entries[&entry.id];
            p.grants(de, Some(UserId(me)), "delete")
        })
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    if topic.assignment_id.is_some()
        || topic.require_initial_post
        || topic.root_topic_id.is_some()
    {
        return Err(Fallback("discussion_entry#destroy submission/subscription side effects"));
    }

    let has_mv = ddb::find_materialized_view(pool, topic.id).await?.is_some();
    ddb::soft_delete_entry(pool, entry.id, topic.id, me, now).await?;
    if has_mv {
        enqueue_materialized_view_update(pool, topic.id, now).await?;
    }
    Ok(no_content())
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
    let entry_id = parse_local_id(&entry_raw, "non-numeric entry_id")?;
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

    let has_mv = ddb::find_materialized_view(pool, topic.id).await?.is_some();
    let now = call.ctx.clock.now_naive();
    let changed =
        ddb::change_entry_rating(pool, entry.id, me, entry.root_account_id, rating as i32, now)
            .await?;
    if changed && has_mv {
        enqueue_materialized_view_update(pool, topic.id, now).await?;
    }
    Ok(no_content())
}

/// Enqueues `DiscussionTopic::MaterializedView#update_materialized_view(synchronous: true, xlog_location: nil)`
/// via `canvas_jobs::ruby`, matching `handle_asynchronously :update_materialized_view`.
pub(crate) async fn enqueue_materialized_view_update(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard_id);
    let global_topic_id = if default_shard_id == 0 {
        topic_id
    } else {
        default_shard_id * 10_000_000_000_000 + topic_id
    };
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record(
            "DiscussionTopic::MaterializedView",
            topic_id,
            "update_materialized_view",
        )
        .kwargs(vec![
            ("synchronous".into(), canvas_jobs::ruby::RubyValue::Bool(true)),
            ("xlog_location".into(), canvas_jobs::ruby::RubyValue::Nil),
        ]),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        singleton: Some(format!("materialized_discussion:{global_topic_id}")),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    // write-safety: singleton job; Rails' rerun updates the same row
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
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
                        .map_err(|_| Fallback("api_user_content HTML rewrite"))?;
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
