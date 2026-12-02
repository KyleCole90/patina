//! Batch 2 Wave 16 route-coverage ports for `discussion_entries` and `discussion_topics`:
//! - `GET /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#show`)
//! - `POST /{courses,groups}/:id/discussion_entries` (`discussion_entries#create`)
//! - `PUT/PATCH /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#update`)
//! - `DELETE /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#destroy`)
//! - `DELETE /{courses,groups}/:id/discussion_topics/:id` (`discussion_topics#destroy`)

use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::discussions_store as ddb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use serde_json::{Value, json};

use super::entries::enqueue_materialized_view_update;
use super::{
    ContextParam, DiscPerm, context_base_scope, context_can, no_content, parse_local_id,
    resolve_context,
};
use crate::api::{Call, Fallback};

type Outcome = Result<Response, Fallback>;

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

fn require_session_user(call: &Call) -> Result<Option<i64>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(None);
    };
    if !matches!(login.source, crate::Source::Session) {
        return Err(Fallback("non-api discussion route bearer token"));
    }
    Ok(Some(login.user.id))
}

fn refuse(call: &Call, wants_json: bool) -> Outcome {
    crate::routes::files::web_refuse(call, wants_json, "discussion web route unauthorized HTML")
}

/// [`refuse`] once the context is known, for a GET: an HTML request gets
/// the login page or the unauthorized page in that context (the handler's
/// route must go through `files::render_unauthorized_marker`). Other
/// methods keep [`refuse`], whose fallback still has the request body.
fn refuse_in(call: &Call, wants_json: bool, ctx: &super::ResolvedContext) -> Outcome {
    if wants_json {
        return refuse(call, wants_json);
    }
    let c = match ctx {
        super::ResolvedContext::Course(c) => ("Course", c.id),
        super::ResolvedContext::Group(g) => ("Group", g.id),
    };
    Ok(crate::routes::files::unauthorized_page_marker_no_cache(Some(c)))
}

fn topic_url(call: &Call, ctx: &super::ResolvedContext, topic_id: i64) -> String {
    match ctx {
        super::ResolvedContext::Course(c) => {
            format!("{}/courses/{}/discussion_topics/{topic_id}", call.origin, c.id)
        }
        super::ResolvedContext::Group(g) => {
            format!("{}/groups/{}/discussion_topics/{topic_id}", call.origin, g.id)
        }
    }
}

/// `GET /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#show`).
pub(crate) async fn web_entry_show(
    call: Call,
    ctx_param: ContextParam,
    entry_raw: String,
    wants_json: bool,
    xhr: bool,
) -> Outcome {
    let me = require_session_user(&call)?;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback("discussion_entries#show context not found")),
    };
    let Some(me) = me else {
        return refuse_in(&call, wants_json, &ctx);
    };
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
        return refuse_in(&call, wants_json, &ctx);
    }
    let Some(entry) = ddb::find_entry_in_context(pool, ctx.context_type(), ctx.id(), entry_id).await? else {
        return Err(Fallback("discussion_entries#show entry not found"));
    };
    if entry.deleted() {
        // Sets flash[:notice] = "That entry has been deleted" and redirects
        return Err(Fallback("discussion_entries#show deleted entry flash"));
    }
    let Some(tid) = entry.discussion_topic_id else {
        return Err(Fallback("discussion_entries#show missing topic_id"));
    };
    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), tid, true).await? else {
        return Err(Fallback("discussion_entries#show topic missing"));
    };
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &base_scope, &cw, &FilesScope::default()).await?;
    let can_read = perm
        .ask(|p| {
            let de = &p.facts.coursework.discussion_entries[&entry.id];
            p.grants(de, Some(UserId(me)), "read")
        })
        .await?;
    if !can_read {
        return refuse_in(&call, wants_json, &ctx);
    }
    if !wants_json {
        let mut res = crate::redirect::found(&topic_url(&call, &ctx, tid));
        apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }
    let read_state = if ddb::entry_is_read_by_user(pool, entry.id, me).await? {
        "read"
    } else {
        "unread"
    };
    let raw = ddb::entry_row_json(pool, entry.id)
        .await?
        .ok_or(Fallback("discussion_entries#show row"))?;
    let Value::Object(mut m) = serde_json::from_str::<Value>(&raw)
        .map_err(|_| Fallback("discussion_entries#show json"))?
    else {
        return Err(Fallback("discussion_entries#show non-object"));
    };
    for v in m.values_mut() {
        if let Value::String(s) = v {
            let b = s.as_bytes();
            if b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' {
                *s = format!("{}Z", &s[..19]);
            }
        }
    }
    m.insert("read_state".into(), json!(read_state));
    let mut res = call.json(json!({ "discussion_entry": m }));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `DELETE /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#destroy`).
pub(crate) async fn web_entry_destroy(
    call: Call,
    ctx_param: ContextParam,
    entry_raw: String,
    wants_json: bool,
    xhr: bool,
) -> Outcome {
    let Some(me) = require_session_user(&call)? else {
        return refuse(&call, wants_json);
    };
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback("discussion_entries#destroy context not found")),
    };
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
        return refuse(&call, wants_json);
    }
    let Some(entry) = ddb::find_entry_in_context(pool, ctx.context_type(), ctx.id(), entry_id).await? else {
        return Err(Fallback("discussion_entries#destroy entry not found"));
    };
    let Some(tid) = entry.discussion_topic_id else {
        return Err(Fallback("discussion_entries#destroy missing topic_id"));
    };
    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), tid, true).await? else {
        return Err(Fallback("discussion_entries#destroy topic missing"));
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
        return refuse(&call, wants_json);
    }
    if topic.assignment_id.is_some()
        || topic.require_initial_post
        || topic.root_topic_id.is_some()
    {
        return Err(Fallback("discussion_entries#destroy side effects"));
    }
    let has_mv = ddb::find_materialized_view(pool, topic.id).await?.is_some();
    ddb::soft_delete_entry(pool, entry.id, topic.id, me, now).await?;
    if has_mv {
        enqueue_materialized_view_update(pool, topic.id, now).await?;
    }
    let mut res = if wants_json {
        no_content()
    } else {
        crate::redirect::found(&topic_url(&call, &ctx, topic.id))
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `DELETE /{courses,groups}/:id/discussion_topics/:id` (`discussion_topics#destroy`).
pub(crate) async fn web_topic_destroy(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    headers: axum::http::HeaderMap,
    wants_json: bool,
    xhr: bool,
) -> Outcome {
    let Some(me) = require_session_user(&call)? else {
        return refuse(&call, wants_json);
    };
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback("discussion_topics#destroy context not found")),
    };
    let topic_id = parse_local_id(&topic_raw, "non-numeric topic_id")?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, false).await? else {
        return Err(Fallback("discussion_topics#destroy topic not found"));
    };
    let mut gscope = context_base_scope(&ctx, Some(me));
    if let Some(uid) = topic.user_id {
        gscope.users.push(UserId(uid));
    }
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let (ctx_read, can_delete) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let cr = context_can(p, &ctx, u, "read");
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            (cr, p.grants(dt, u, "delete"))
        })
        .await?;
    if !ctx_read || !can_delete {
        return refuse(&call, wants_json);
    }
    if topic.assignment_id.is_some()
        || topic.group_category_id.is_some()
        || topic.attachment_id.is_some()
        || topic.is_announcement()
        || ddb::topic_has_child_topics(pool, topic.id).await?
        || ddb::topic_has_content_tags(pool, topic.id, "DiscussionTopic").await?
    {
        return Err(Fallback("discussion_topics#destroy side effects"));
    }
    if let super::ResolvedContext::Course(c) = &ctx
        && ddb::course_is_blueprint_child(pool, c.id).await?
    {
        return Err(Fallback("discussion_topics#destroy blueprint child"));
    }
    let _ = ddb::soft_delete_topic(
        pool,
        topic.id,
        ctx.context_type(),
        ctx.id(),
        "DiscussionTopic",
        call.ctx.app.test_mode,
        now,
    )
    .await?;
    let mut res = if wants_json {
        let raw = ddb::topic_row_json(pool, topic.id)
            .await?
            .ok_or(Fallback("discussion_topics#destroy row"))?;
        let mut m = match serde_json::from_str::<Value>(&raw)
            .map_err(|_| Fallback("discussion_topics#destroy json"))?
        {
            Value::Object(m) => m,
            _ => return Err(Fallback("discussion_topics#destroy non-object")),
        };
        m.shift_remove("type");
        for v in m.values_mut() {
            if let Value::String(s) = v {
                let b = s.as_bytes();
                if b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' {
                    *s = format!("{}Z", &s[..19]);
                }
            }
        }
        if let Some(uid) = topic.user_id {
            if let Some(u) = canvas_db::users_rows::find_user(pool, uid).await? {
                m.insert("user".into(), json!({ "user": { "name": u.name } }));
            }
        }
        call.json(json!({ "discussion_topic": m }))
    } else {
        let base_path = match &ctx {
            super::ResolvedContext::Course(c) => format!("{}/courses/{}/discussion_topics", call.origin, c.id),
            super::ResolvedContext::Group(g) => format!("{}/groups/{}/discussion_topics", call.origin, g.id),
        };
        let notice = format!("{} deleted successfully", topic.title.as_deref().unwrap_or(""));
        let mut r = crate::redirect::found(&base_path);
        crate::routes::accounts::reports_misc::add_flash_cookie(&call, &headers, &mut r, "notice", &notice);
        r
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `PUT/PATCH /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#update`).
pub(crate) async fn web_entry_update(
    call: Call,
    ctx_param: ContextParam,
    entry_raw: String,
    headers: axum::http::HeaderMap,
    wants_json: bool,
    xhr: bool,
) -> Outcome {
    let me = require_session_user(&call)?;
    if call.params.has("topic_id") || call.params.has("attachment") {
        return Err(Fallback("discussion_entries#update topic_id or attachment"));
    }
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback("discussion_entries#update context not found")),
    };
    let Some(me) = me else {
        return refuse(&call, wants_json);
    };
    let entry_id = parse_local_id(&entry_raw, "non-numeric entry_id")?;
    let pool = call.ctx.app.db.default_pool();
    let base_scope = context_base_scope(&ctx, Some(me));
    let mut bperm = DiscPerm::load(&call, &base_scope, &CourseworkScope::default(), &FilesScope::default()).await?;
    if !bperm.ask(|p| context_can(p, &ctx, Some(UserId(me)), "read")).await? {
        return refuse(&call, wants_json);
    }
    let Some(entry) = ddb::find_entry_in_context(pool, ctx.context_type(), ctx.id(), entry_id).await? else {
        return Err(Fallback("discussion_entries#update entry not found"));
    };
    if entry.deleted() {
        return Err(Fallback("discussion_entries#update deleted entry"));
    }
    let Some(tid) = entry.discussion_topic_id else {
        return Err(Fallback("discussion_entries#update missing topic_id"));
    };
    // `@topic ||= @entry.discussion_topic`, in any state
    let Some(topic) = ddb::find_topic(pool, ctx.context_type(), ctx.id(), tid, false).await? else {
        return Err(Fallback("discussion_entries#update topic missing"));
    };
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &base_scope, &cw, &FilesScope::default()).await?;
    if !perm.ask(|p| p.grants(&p.facts.coursework.discussion_entries[&entry.id], Some(UserId(me)), "update")).await? {
        return refuse(&call, wants_json);
    }
    let out = super::entries::apply_entry_update(&call, &ctx, &topic, &entry, me).await?;
    let mut res = if wants_json {
        call.json(out)
    } else {
        let mut r = crate::redirect::found(&topic_url(&call, &ctx, topic.id));
        crate::routes::accounts::reports_misc::add_flash_cookie(&call, &headers, &mut r, "notice", "Entry was successfully updated.");
        r
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `POST /{courses,groups}/:id/discussion_entries` (`discussion_entries#create`):
/// JSON refusals only (an HTML refusal goes to Rails with its body). A viewer the entry's `:create` policy may grant goes to
/// Rails, which creates the entry.
pub(crate) async fn web_entry_create(call: Call, ctx_param: ContextParam, wants_json: bool) -> Outcome {
    let me = require_session_user(&call)?;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback("discussion_entries#create context not found")),
    };
    let Some(crate::api::Param::Hash(h)) = call.params.value("discussion_entry") else {
        return Err(Fallback("discussion_entries#create without discussion_entry"));
    };
    let Some(topic_id) = h.get("discussion_topic_id").and_then(crate::api::Param::text).and_then(|t| t.parse::<i64>().ok()) else {
        return Err(Fallback("discussion_entries#create topic id"));
    };
    let pool = call.ctx.app.db.default_pool();
    if ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await?.is_none() {
        return Err(Fallback("discussion_entries#create topic not found"));
    }
    // `can :create` needs `post_to_forum`, or `participate_as_student` on an announcement
    let base_scope = context_base_scope(&ctx, me);
    let mut perm = DiscPerm::load(&call, &base_scope, &CourseworkScope::default(), &FilesScope::default()).await?;
    let maybe = perm
        .ask(|p| {
            let u = me.map(UserId);
            context_can(p, &ctx, u, "post_to_forum") || context_can(p, &ctx, u, "participate_as_student")
        })
        .await?;
    if maybe {
        return Err(Fallback("discussion_entries#create"));
    }
    refuse(&call, wants_json)
}
