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

/// `require_context` missing: the hoisted `require_user` sends a logged-out
/// request to login first.
fn context_nf(me: Option<i64>) -> Fallback {
    if me.is_none() { Fallback::LOGIN_REQUIRED } else { Fallback::NOT_FOUND }
}

/// `RecordNotFound` inside a found context (`discussion_entries` sets no tab).
fn in_context_nf(ctx: &super::ResolvedContext) -> Fallback {
    Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(ctx.context_type(), ctx.id(), None))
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
        Err(_) => return Err(context_nf(me)),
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
        return Err(in_context_nf(&ctx));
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
        Err(_) => return Err(Fallback::NOT_FOUND),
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
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let mut m = match serde_json::from_str::<Value>(&raw)
            .map_err(crate::api::Fallback::after_write)?
        {
            Value::Object(m) => m,
            _ => return Err(crate::api::Fallback::AFTER_WRITE),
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
        Err(_) => return Err(context_nf(me)),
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
        return Err(in_context_nf(&ctx));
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
pub(crate) async fn web_entry_create(call: Call, ctx_param: ContextParam, wants_json: bool, headers: axum::http::HeaderMap) -> Outcome {
    let me = require_session_user(&call)?;
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(context_nf(me)),
    };
    let Some(crate::api::Param::Hash(h)) = call.params.value("discussion_entry") else {
        return Err(Fallback("discussion_entries#create without discussion_entry"));
    };
    let Some(topic_id) = h.get("discussion_topic_id").and_then(crate::api::Param::text).and_then(|t| t.parse::<i64>().ok()) else {
        return Err(Fallback("discussion_entries#create topic id"));
    };
    let pool = call.ctx.app.db.default_pool();
    if ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true).await?.is_none() {
        // `require_context_and_read_access` refuses first, which this
        // handler doesn't check yet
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
    if !maybe {
        return refuse(&call, wants_json);
    }
    let me = me.ok_or(Fallback("discussion_entries#create user"))?;
    if h.get("parent_id").and_then(crate::api::Param::text).is_some_and(|v| !v.is_empty())
        || h.contains_key("plaintext_message")
    {
        return Err(Fallback("discussion_entries#create reply or plaintext"));
    }
    let message = match h.get("message") {
        None => "",
        Some(m) => m.text().ok_or(Fallback("discussion_entries#create non-text message"))?,
    };
    // `authorized_action(@entry, :create)` refusals and invalid entries fall back
    // before any write
    let entry_id = match super::entry_create::save_entry(&call, &ctx, topic_id, None, me, None, message).await? {
        Ok(id) => id,
        // write-safety: save_entry refuses before any write
        Err(_) => return Err(Fallback("discussion_entries#create refused or invalid")),
    };
    let (seg, cid) = match &ctx {
        super::ResolvedContext::Course(c) => ("courses", c.id),
        super::ResolvedContext::Group(g) => ("groups", g.id),
    };
    let mut res = if wants_json {
        let body = web_entry_json(&call, &ctx, topic_id, entry_id, me)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let mut r = call.json(body);
        *r.status_mut() = axum::http::StatusCode::CREATED;
        r
    } else {
        crate::redirect::found(&format!("{}/{seg}/{cid}/discussion_topics/{topic_id}", call.origin))
    };
    crate::routes::accounts::reports_misc::add_flash_cookie(&call, &headers, &mut res, "notice", "Entry was successfully created.");
    let xhr = headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest"));
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}

/// `@entry.as_json(include: :attachment, methods: [:user_name, :read_state],
/// permissions: ...)`: the row's columns, then the methods and every right of
/// the entry's policy in its declared order. A new entry has no attachment.
async fn web_entry_json(call: &Call, ctx: &super::ResolvedContext, topic_id: i64, entry_id: i64, me: i64) -> Result<Value, Fallback> {
    use canvas_policy::coursework_facts::DiscussionEntry as PolicyEntry;
    let pool = call.ctx.app.db.default_pool();
    let raw = canvas_db::fuc_tail3_rows::discussion_entry_row_json(pool, entry_id)
        .await?
        .ok_or(Fallback("discussion_entries#create row"))?;
    let Ok(Value::Object(mut row)) = serde_json::from_str::<Value>(&raw) else {
        return Err(Fallback("discussion_entries#create row json"));
    };
    for (k, v) in row.iter_mut() {
        if let (true, Value::String(t)) = (k.ends_with("_at"), &*v) {
            let t = chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f")
                .map_err(|_| Fallback("discussion_entries#create timestamp"))?;
            *v = json!(crate::api::json::time(t.and_utc()));
        }
    }
    let (user_name, read_state) = canvas_db::fuc_tail3_rows::entry_user_name_and_read_state(pool, entry_id, me).await?;
    row.insert("user_name".into(), json!(user_name));
    row.insert("read_state".into(), json!(read_state));
    let topic = canvas_db::graphql_discussions::find_topic(pool, topic_id)
        .await?
        .ok_or(Fallback("discussion_entries#create topic row"))?;
    let mut topics = vec![topic.id];
    topics.extend(topic.root_topic_id);
    let assignment = match topic.root_topic_id {
        Some(rt) => canvas_db::graphql_discussions::find_topic(pool, rt).await?.and_then(|t| t.assignment_id),
        None => None,
    };
    let cw = CourseworkScope {
        discussion_topics: topics,
        assignments: topic.assignment_id.or(assignment).into_iter().collect(),
        ..CourseworkScope::default()
    };
    let scope = context_base_scope(ctx, Some(me));
    let mut perm = DiscPerm::load(call, &scope, &cw, &FilesScope::default()).await?;
    const RIGHTS: [&str; 8] = ["read", "reply", "update", "delete", "create", "attach", "pin", "rate"];
    let granted = perm
        .ask(|p| {
            let e = PolicyEntry {
                id: entry_id,
                discussion_topic_id: topic.id,
                user_id: Some(UserId(me)),
                workflow_state: "active".into(),
            };
            RIGHTS.map(|r| p.grants(&e, Some(UserId(me)), r))
        })
        .await?;
    let mut perms = serde_json::Map::new();
    for (r, g) in RIGHTS.iter().zip(granted) {
        perms.insert((*r).into(), json!(g));
    }
    row.insert("permissions".into(), Value::Object(perms));
    Ok(json!({ "discussion_entry": row }))
}
