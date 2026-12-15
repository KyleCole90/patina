//! Batch 2 Wave 16 route-coverage ports for `discussion_entries` and `discussion_topics`:
//! - `GET /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#show`)
//! - `POST /{courses,groups}/:id/discussion_entries` (`discussion_entries#create`)
//! - `PUT/PATCH /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#update`)
//! - `DELETE /{courses,groups}/:id/discussion_entries/:id` (`discussion_entries#destroy`)
//! - `DELETE /{courses,groups}/:id/discussion_topics/:id` (`discussion_topics#destroy`)

use axum::http::{HeaderValue, header, request::Parts};
use axum::response::Response;
use canvas_db::discussions_store as ddb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use serde_json::{Value, json};

use super::{
    ContextParam, DiscPerm, context_base_scope, context_can, no_content, parse_local_id,
    resolve_context,
};
use crate::api::{Call, Fallback, Param, find};
use crate::page::{self, error_pages::ErrorAt};

type Outcome = Result<Response, Fallback>;

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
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

/// `respond_to_bad_request` renders "new" or "edit", neither of which
/// has an HTML template. Rails renders the unreported 500 in this context.
async fn invalid_html(call: Call, parts: Parts, ctx: &super::ResolvedContext) -> Outcome {
    let mut req = page::Req::from_parts(call.ctx, &parts);
    let at = ErrorAt::new(ctx.context_type(), ctx.id(), None);
    page::error_pages::render_missing_template_at(&mut req, &parts.headers, at).await
}

/// Both update and destroy first restrict the entry to an optional active
/// topic. An unscoped entry can belong to a deleted topic.
async fn entry_and_topic(
    call: &Call,
    ctx: &super::ResolvedContext,
    entry_id: i64,
    scoped: bool,
) -> Result<(ddb::EntryRow, ddb::TopicRow), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let missing = || in_context_nf(ctx);
    let requested = call.params.get("topic_id").filter(|v| scoped && !v.trim().is_empty());
    let (entry, topic) = if let Some(value) = requested {
        let id = find::find_id(value)?.ok_or_else(missing)?;
        let topic = ddb::find_topic(pool, ctx.context_type(), ctx.id(), id, true).await?.ok_or_else(missing)?;
        let entry = ddb::find_entry_in_topic(pool, id, entry_id).await?.ok_or_else(missing)?;
        (entry, topic)
    } else {
        let entry = ddb::find_entry_in_context(pool, ctx.context_type(), ctx.id(), entry_id).await?.ok_or_else(missing)?;
        // find_entry_in_context joins this very topic.
        let id = entry.discussion_topic_id.ok_or_else(missing)?;
        let topic = ddb::find_topic(pool, ctx.context_type(), ctx.id(), id, false).await?.ok_or_else(missing)?;
        (entry, topic)
    };
    Ok((entry, topic))
}

fn refuse(call: &Call, wants_json: bool) -> Outcome {
    if call.ctx.user_id().is_none() && !wants_json {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // HTML from nobody returned above; the HTML callers with a viewer use `refuse_in`/`refuse_write`
    crate::routes::files::web_refuse(call, wants_json, Default::default())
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

fn refuse_write(call: &Call, wants_json: bool, ctx: &super::ResolvedContext, halted: bool) -> Outcome {
    if wants_json || call.ctx.user_id().is_none() {
        return refuse(call, wants_json);
    }
    Err(Fallback::unauthorized_at(ErrorAt {
        page_no_cache: halted,
        ..ErrorAt::new(ctx.context_type(), ctx.id(), None)
    }))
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
    parts: Parts,
) -> Outcome {
    let xhr = is_xhr(&parts);
    let me = call.ctx.user_id();
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(context_nf(me)),
    };
    let Some(me) = me else {
        return refuse_in(&call, wants_json, &ctx);
    };
    let entry_id = find::find_id(super::strip_json_ext(&entry_raw))?.ok_or_else(|| in_context_nf(&ctx))?;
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
    let (entry, topic) = entry_and_topic(&call, &ctx, entry_id, false).await?;
    if entry.deleted() {
        // Rails continues after redirect_to. The second response raises
        // DoubleRenderError, leaving the redirect and its flash in place.
        let loc = topic_url(&call, &ctx, topic.id);
        let (key, raw) = match &ctx_param {
            ContextParam::Course(raw) => ("course_id", raw.as_str()),
            ContextParam::Group(raw) => ("group_id", raw.as_str()),
        };
        let action = crate::rescue::Action {
            controller: "discussion_entries",
            action: "show",
            path_params: &[(key, raw), ("id", &entry_raw)],
            format_json: false,
            context: Some((ctx.context_type(), ctx.id())),
        };
        let raised = crate::rescue::Raised {
            class: "AbstractController::DoubleRenderError",
            message: crate::rescue::DOUBLE_RENDER,
        };
        let req = page::Req::from_parts(call.ctx, &parts);
        let response = super::pages::redirect_with_notice(
            &req, &parts.headers, &loc, "That entry has been deleted",
        )?;
        let facts = crate::rescue::RequestFacts::new(&parts);
        crate::rescue::log_only_for_team(&req.ctx, &facts, &action, &raised, "vice").await?;
        if let Some(slot) = parts.extensions.get::<crate::activity::ActivitySlot>() {
            slot.clear();
        }
        return Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(response));
    }
    let tid = topic.id;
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
    let pool = call.ctx.app.db.default_pool();
    let read_state = if ddb::entry_is_read_by_user(pool, entry.id, me).await? {
        "read"
    } else {
        "unread"
    };
    let mut m = entry_attributes(pool, entry.id).await?.ok_or_else(|| in_context_nf(&ctx))?;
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
    let Some(me) = call.ctx.user_id() else {
        return refuse(&call, wants_json);
    };
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(context_nf(Some(me))),
    };
    let entry_id = find::find_id(super::strip_json_ext(&entry_raw))?.ok_or_else(|| in_context_nf(&ctx))?;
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
        return refuse_write(&call, wants_json, &ctx, true);
    }
    let (entry, topic) = entry_and_topic(&call, &ctx, entry_id, true).await?;
    if !super::entries::destroy_entry_saves(&call, &ctx, &base_scope, &topic, &entry, me).await? {
        // write-safety: destroy_entry_saves answers false before it writes
        return refuse_write(&call, wants_json, &ctx, false);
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
    parts: Parts,
    wants_json: bool,
    xhr: bool,
) -> Outcome {
    let Some(me) = call.ctx.user_id() else {
        return refuse(&call, wants_json);
    };
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let topic_id = parse_local_id(&topic_raw)?;
    let (json, is_announcement, title) = match super::topics::destroy_topic(&call, &ctx, topic_id, me).await? {
        super::topics::TopicDestroy::NotFound => {
            // write-safety-reset: destroy_topic returns NotFound before its first write.
            let req = page::Req::from_parts(call.ctx, &parts);
            let shell = page::Shell::load(&req).await?;
            let rights = &["manage_files_add", "manage_files_edit", "read_as_admin"];
            return match ctx {
                super::ResolvedContext::Course(c) => {
                    let course = page::CourseShell::load(&req, &shell, c.id, rights).await?;
                    super::pages::course_topic_not_found(&req, &shell, course, &parts.headers, false).await
                }
                super::ResolvedContext::Group(g) => {
                    let group = page::GroupShell::load(&req, &shell, g.id, rights).await?;
                    super::pages::group_topic_not_found(&req, &shell, group, &parts.headers).await
                }
            };
        }
        super::topics::TopicDestroy::Unauthorized => return refuse_write(&call, wants_json, &ctx, false),
        super::topics::TopicDestroy::Deleted { json, is_announcement, title } => (json, is_announcement, title),
    };
    let mut res = if wants_json {
        call.json(json)
    } else {
        let list = if is_announcement { "announcements" } else { "discussion_topics" };
        let base_path = match &ctx {
            super::ResolvedContext::Course(c) => format!("{}/courses/{}/{list}", call.origin, c.id),
            super::ResolvedContext::Group(g) => format!("{}/groups/{}/{list}", call.origin, g.id),
        };
        let notice = format!("{} deleted successfully", title.as_deref().unwrap_or(""));
        let mut r = crate::redirect::found(&base_path);
        crate::routes::accounts::reports_misc::add_flash_cookie(&call, &parts.headers, &mut r, "notice", &notice);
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
    parts: Parts,
    wants_json: bool,
    xhr: bool,
) -> Outcome {
    let me = call.ctx.user_id();
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(context_nf(me)),
    };
    let Some(me) = me else {
        return refuse_write(&call, wants_json, &ctx, true);
    };
    let entry_id = find::find_id(super::strip_json_ext(&entry_raw))?.ok_or_else(|| in_context_nf(&ctx))?;
    let base_scope = context_base_scope(&ctx, Some(me));
    let mut bperm = DiscPerm::load(&call, &base_scope, &CourseworkScope::default(), &FilesScope::default()).await?;
    if !bperm.ask(|p| context_can(p, &ctx, Some(UserId(me)), "read")).await? {
        return refuse_write(&call, wants_json, &ctx, true);
    }
    let (entry, topic) = entry_and_topic(&call, &ctx, entry_id, true).await?;
    if entry.deleted() {
        return Err(in_context_nf(&ctx));
    }
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: vec![entry.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &base_scope, &cw, &FilesScope::default()).await?;
    if !perm.ask(|p| p.grants(&p.facts.coursework.discussion_entries[&entry.id], Some(UserId(me)), "update")).await? {
        return refuse_write(&call, wants_json, &ctx, false);
    }
    let out = match super::entries::apply_entry_update(&call, &ctx, &topic, &entry, me, super::entry_create::EntrySave::WebUpdate).await? {
        Ok(out) => out,
        // `respond_to_bad_request(format, "edit")`
        Err(errors) if wants_json => {
            let mut res = call.enc.render(axum::http::StatusCode::BAD_REQUEST, json!({ "errors": errors }));
            apply_cache_buster(&mut res, xhr);
            return Ok(res);
        }
        // `render(action: "edit")` with no such view: Rails' `MissingTemplate` 500 writes no ErrorReport
        // write-safety: apply_entry_update answers validation errors before it writes
        Err(_) => return invalid_html(call, parts, &ctx).await,
    };
    let mut res = if wants_json {
        call.json(out)
    } else {
        let mut r = crate::redirect::found(&topic_url(&call, &ctx, topic.id));
        crate::routes::accounts::reports_misc::add_flash_cookie(&call, &parts.headers, &mut r, "notice", "Entry was successfully updated.");
        r
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `POST /{courses,groups}/:id/discussion_entries` (`discussion_entries#create`):
pub(crate) async fn web_entry_create(call: Call, ctx_param: ContextParam, wants_json: bool, parts: Parts) -> Outcome {
    let me = call.ctx.user_id();
    let ctx = match resolve_context(&call, &ctx_param).await? {
        Ok(c) => c,
        Err(_) => return Err(context_nf(me)),
    };
    let Some(me) = me else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let base_scope = context_base_scope(&ctx, Some(me));
    let mut perm = DiscPerm::load(&call, &base_scope, &CourseworkScope::default(), &FilesScope::default()).await?;
    let at = ErrorAt::new(ctx.context_type(), ctx.id(), None);
    if !perm.ask(|p| context_can(p, &ctx, Some(UserId(me)), "read")).await? {
        return Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..at }));
    }

    // The controller deletes discussion_topic_id before calling require.
    let h = match call.params.value("discussion_entry") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => {
            crate::after_write::note_error_at(at);
            return Err(Fallback::nil_method("delete"));
        }
        Some(Param::List(_)) => return Err(in_context_nf(&ctx)),
        Some(Param::Str(_)) => {
            crate::after_write::note_error_at(at);
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into String".into()));
        }
        Some(other) => {
            crate::after_write::note_error_at(at);
            return Err(Fallback::no_method_on("delete", other));
        }
    };
    let raw_id = h.get("discussion_topic_id").and_then(Param::text).unwrap_or_default();
    let topic_id = find::find_id(raw_id)?.ok_or_else(|| in_context_nf(&ctx))?;
    let pool = call.ctx.app.db.default_pool();
    let topic = ddb::find_topic(pool, ctx.context_type(), ctx.id(), topic_id, true)
        .await?.ok_or_else(|| in_context_nf(&ctx))?;
    if !h.keys().any(|k| !matches!(k.as_str(), "discussion_topic_id" | "remove_attachment" | "parent_id")) {
        return Err(Fallback::parameter_missing_at(at));
    }
    let parent = h.get("parent_id").and_then(Param::text).and_then(find::where_id)
        .map(|id| super::entry_create::Parent { id });
    let message = super::entries::entry_message(&call);
    let (entry_id, has_mentions) =
        match super::entry_create::save_entry(&call, &ctx, topic_id, parent, me, None, message.as_deref()).await? {
            Ok(pair) => pair,
            Err(res) if res.status() == axum::http::StatusCode::BAD_REQUEST => {
                // write-safety-reset: save_entry validates before inserting the entry.
                if !wants_json {
                    return invalid_html(call, parts, &ctx).await;
                }
                return Ok(crate::routes::auth::login_redirect::cache_buster(is_xhr(&parts), res));
            }
            // write-safety: save_entry refuses unauthorized users before inserting.
            Err(_) => return Err(Fallback::unauthorized_at(at)),
        };
    let mut res = if wants_json {
        let body = web_entry_json(&call, &ctx, &topic, entry_id, me, has_mentions)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let mut r = call.json(body);
        *r.status_mut() = axum::http::StatusCode::CREATED;
        r
    } else {
        crate::redirect::found(&topic_url(&call, &ctx, topic_id))
    };
    crate::routes::accounts::reports_misc::add_flash_cookie(&call, &parts.headers, &mut res, "notice", "Entry was successfully created.");
    Ok(crate::routes::auth::login_redirect::cache_buster(is_xhr(&parts), res))
}

fn is_xhr(parts: &Parts) -> bool {
    parts.headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest"))
}

/// `row_to_json` returns ISO timestamps in database UTC. Restrict the
/// conversion to timestamp columns, leaving date-like message text intact.
async fn entry_attributes(pool: &canvas_db::PgPool, id: i64) -> Result<Option<serde_json::Map<String, Value>>, Fallback> {
    let Some(raw) = ddb::entry_row_json(pool, id).await? else { return Ok(None) };
    let mut row: serde_json::Map<String, Value> = serde_json::from_str(&raw).expect("row_to_json is an object");
    for (name, value) in &mut row {
        if name.ends_with("_at") && let Value::String(t) = value {
            let time = chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f")
                .map_err(Fallback::after_write)?;
            *value = json!(crate::api::json::time(time.and_utc()));
        }
    }
    Ok(Some(row))
}

/// `@entry.as_json(include: :attachment, methods: [:user_name, :read_state],
/// permissions: ...)`: the row's columns, then the methods and every right of
/// the entry's policy in its declared order. A new entry has no attachment.
async fn web_entry_json(call: &Call, ctx: &super::ResolvedContext, topic: &ddb::TopicRow, entry_id: i64, me: i64, has_mentions: bool) -> Result<Value, Fallback> {
    use canvas_policy::coursework_facts::DiscussionEntry as PolicyEntry;
    let pool = call.ctx.app.db.default_pool();
    let mut row = entry_attributes(pool, entry_id).await?.ok_or(Fallback::AFTER_WRITE)?;
    let (user_name, read_state) = canvas_db::fuc_tail3_rows::entry_user_name_and_read_state(pool, entry_id, me).await?;
    row.insert("user_name".into(), json!(user_name));
    row.insert("read_state".into(), if has_mentions { json!("unread") } else { json!(read_state) });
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
