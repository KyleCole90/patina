//! `ContentSharesController` reads and owner writes:
//! - `GET /api/v1/users/:user_id/content_shares/{received,sent}` (`index`)
//! - `GET /api/v1/users/:user_id/content_shares/:id` (`show`)
//! - `PUT /api/v1/users/:user_id/content_shares/:id` (`update`, `read_state`)
//! - `DELETE /api/v1/users/:user_id/content_shares/:id` (`destroy`)
//!
//! `create` and `add_users` start a content export and stay with Rails.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::migrations_rows::{self as db, ContentShareRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use canvas_serializers::{Need, Rows, Unported, View};
use serde_json::{Map, Value, json};

use super::content_exports::serialize_content_exports;
use super::{
    Outcome, Perm, iso8601, load_context, not_found, page_bounds, parse_id, parse_yaml_doc,
    unauthorized, with_links,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::ported;
use axum::routing::get;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/users/{user_id}/content_shares/received",
            ported(get(received)),
        )
        .route("/api/v1/users/{user_id}/content_shares/sent", ported(get(sent)))
        .route("/api/v1/users/{user_id}/content_shares", ported(axum::routing::post(create)))
        .route(
            "/api/v1/users/{user_id}/content_shares/{id}",
            ported(get(show).put(update).delete(destroy)),
        )
}

async fn create(State(app): State<AppState>, Path(uid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, |call| create_action(call, uid)).await
}

async fn received(State(app): State<AppState>, Path(uid): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| index_action(call, uid, "ReceivedContentShare")).await
}
async fn sent(State(app): State<AppState>, Path(uid): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| index_action(call, uid, "SentContentShare")).await
}
async fn show(State(app): State<AppState>, Path((uid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, |call| show_action(call, uid, id)).await
}
async fn update(State(app): State<AppState>, Path((uid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, |call| write_action(call, uid, id, false)).await
}
async fn destroy(State(app): State<AppState>, Path((uid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, |call| write_action(call, uid, id, true)).await
}

/// `get_user_param`, then `authorized_action(@user, @current_user, :read)`.
async fn readable_user(call: &Call, uid: &str) -> Result<Result<i64, Response>, Fallback> {
    let Some(ctx) = load_context(call, "User", uid).await? else {
        return Ok(Err(not_found(call)));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope { users: me.into_iter().collect(), ..Default::default() };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(call, &scope).await?;
    if !perm.ask(|p| ctx.grants_any(p, me, &["read"])).await? {
        return Ok(Err(unauthorized(call)));
    }
    Ok(Ok(ctx.id()))
}

async fn index_action(call: Call, uid: String, share_type: &'static str) -> Outcome {
    let user = match readable_user(&call, &uid).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let (limit, offset) = match page_bounds(&call) {
        Ok(b) => b,
        Err(r) => return Ok(r),
    };
    let pool = call.ctx.app.db.default_pool();
    let (rows, total) = db::content_shares_page(pool, user, share_type, limit, offset).await?;
    let items = shares_json(&call, &rows).await?;
    let list = if share_type == "SentContentShare" { "sent" } else { "received" };
    let url = format!("{}/api/v1/users/{uid}/content_shares/{list}", call.origin);
    Ok(with_links(&call, call.json(Value::Array(items)), &url, total))
}

async fn show_action(call: Call, uid: String, id: String) -> Outcome {
    let user = match readable_user(&call, &uid).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let id = parse_id(&id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(share) = db::content_share_for_user(pool, user, id).await? else {
        return Ok(not_found(&call));
    };
    let mut list = shares_json(&call, &[share]).await?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

/// `require_current_user`, then `@current_user.content_shares.find(id)`.
async fn write_action(call: Call, uid: String, id: String, delete: bool) -> Outcome {
    let Some(ctx) = load_context(&call, "User", &uid).await? else {
        return Ok(not_found(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if me.is_none() {
        return Ok(unauthorized(&call));
    }
    if me != Some(ctx.id()) {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({"message": "You cannot create or modify other users' content shares"}),
        )));
    }
    let me = me.expect("checked");
    let id = parse_id(&id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(share) = db::content_share_for_user(pool, me, id).await? else {
        return Ok(not_found(&call));
    };
    if delete {
        db::delete_content_share(pool, share.id).await?;
        return Ok(call.json(json!({"message": "content share deleted"})));
    }
    let mut share = share;
    // write-safety-reset: the delete branch above returns
    if let Some(p) = call.params.value("read_state") {
        let Some(state) = super::param_as_str(p) else {
            return Err(Fallback("content_share read_state not a string"));
        };
        if state != "read" && state != "unread" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": {"read_state": [{
                    "attribute": "read_state",
                    "message": "is not included in the list",
                    "type": "inclusion",
                }]}}),
            )));
        }
        if state != share.read_state {
            let now = call.ctx.clock.now_naive();
            db::update_content_share_read_state(pool, share.id, &state, now).await?;
            share.read_state = state;
            share.updated_at = now;
        }
    }
    let mut list = shares_json(&call, &[share])
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

/// `ContentShare::EXPORT_TYPES` and `get_content_type_from_export_settings`.
/// A plain `Hash` matches only string keys; a `HashWithIndifferentAccess`
/// (what `create_content_export_from_api` writes) matches symbols too.
fn content_type(settings: Option<&str>) -> Value {
    use canvas_core::yaml::Value as Y;
    fn entries(v: &Y) -> Option<(&[(Y, Y)], bool)> {
        match v {
            Y::Hash(h) => Some((h, false)),
            Y::HashWithIndifferentAccess(h) => Some((h, true)),
            _ => None,
        }
    }
    fn key(k: &Y, indifferent: bool) -> Option<&str> {
        match k {
            Y::Str(s) => Some(s),
            Y::Symbol(s) if indifferent => Some(s),
            _ => None,
        }
    }
    let Some(top) = parse_yaml_doc(settings) else {
        return Value::Null;
    };
    let Some((top, ind)) = entries(&top) else {
        return Value::Null;
    };
    let Some((_, selected)) = top.iter().find(|(k, _)| key(k, ind) == Some("selected_content")) else {
        return Value::Null;
    };
    let Some((sel, sind)) = entries(selected) else {
        return Value::Null;
    };
    let types: Vec<&str> = sel
        .iter()
        .filter_map(|(k, _)| match key(k, sind)? {
            "assignments" => Some("assignment"),
            "attachments" => Some("attachment"),
            "discussion_topics" => Some("discussion_topic"),
            "wiki_pages" => Some("page"),
            "quizzes" => Some("quiz"),
            "context_modules" => Some("module"),
            "content_tags" => Some("module_item"),
            _ => None,
        })
        .collect();
    for k in ["module", "module_item"] {
        if types.contains(&k) {
            return json!(k);
        }
    }
    types.first().map_or(Value::Null, |t| json!(t))
}

async fn shares_json(call: &Call, shares: &[ContentShareRow]) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut receivers = Vec::with_capacity(shares.len());
    let mut users: Vec<i64> = Vec::new();
    for s in shares {
        let r = if s.r#type == "SentContentShare" {
            let ids = db::content_share_receiver_ids(pool, s.content_export_id).await?;
            if ids.len() > 1 {
                // `has_many through` with no ORDER BY
                return Err(Fallback("content_share receivers order"));
            }
            ids
        } else {
            vec![]
        };
        users.extend(s.sender_id);
        users.extend(&r);
        receivers.push(r);
    }
    let need = Need { users: users.clone(), ..Need::default() };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(call, &rows.policy_scope(me, call.ctx.domain_root_account.id)).await?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = call.origin.as_str();
    let people: Vec<(Option<Value>, Vec<Value>)> = perm
        .ask(|p| {
            let v = View { p, rows: &rows, viewer: me, domain_root, origin };
            let show = |u: i64| v.user_display_json(u, None, &[]).map(Value::Object).map_err(|Unported(w)| Fallback(w));
            shares
                .iter()
                .zip(&receivers)
                .map(|(s, r)| {
                    let sender = match s.sender_id {
                        Some(u) if rows.users.contains_key(&u) => Some(show(u)?),
                        _ => None,
                    };
                    let rec = r.iter().map(|&u| show(u)).collect::<Result<Vec<_>, _>>()?;
                    Ok((sender, rec))
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;
    let mut out = Vec::with_capacity(shares.len());
    for (s, (sender, rec)) in shares.iter().zip(people) {
        let mut o = Map::new();
        o.insert("id".into(), json!(s.id));
        o.insert("name".into(), json!(s.name));
        o.insert("created_at".into(), json!(iso8601(s.created_at)));
        o.insert("updated_at".into(), json!(iso8601(s.updated_at)));
        o.insert("user_id".into(), json!(s.user_id));
        o.insert("read_state".into(), json!(s.read_state));
        o.insert("sender".into(), sender.unwrap_or(Value::Null));
        o.insert("receivers".into(), Value::Array(rec));
        if let Some(export) = db::find_content_export_by_id(pool, s.content_export_id).await? {
            o.insert("content_type".into(), content_type(export.settings.as_deref()));
            let mut ej = serialize_content_exports(call, std::slice::from_ref(&export), &[]).await?;
            o.insert("content_export".into(), ej.pop().unwrap_or(Value::Null));
            if export.context_type.as_deref() == Some("Course") {
                let cid = export.context_id.ok_or(Fallback("content_export without context"))?;
                let course = db::course_by_id(pool, cid).await?.ok_or(Fallback("content_export course missing"))?;
                let nick = match me {
                    Some(u) => canvas_db::courses_rows::course_nickname_for_user(pool, u, cid).await?,
                    None => None,
                };
                if nick.is_some() {
                    return Err(Fallback("content_share course nickname"));
                }
                o.insert("source_course".into(), json!({"id": cid, "name": course.name}));
            }
        }
        out.push(Value::Object(o));
    }
    Ok(out)
}

/// `content_shares#create`: exports the content as a common cartridge and
/// shares it with the receivers.
async fn create_action(mut call: Call, uid: String) -> Outcome {
    let Some(ctx) = load_context(&call, "User", &uid).await? else {
        return Ok(not_found(&call));
    };
    // `require_current_user`
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(unauthorized(&call));
    };
    if me != ctx.id() {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({"message": "You cannot create or modify other users' content shares"}),
        )));
    }
    // `get_receivers`: `params.require(:receiver_ids)`, then `api_find_all(User, ...)`
    let raw_ids: Vec<String> = match call.params.value("receiver_ids") {
        Some(Param::List(items)) => items.iter().filter_map(|p| super::param_as_str(p)).collect(),
        Some(p) => super::param_as_str(p).into_iter().collect(),
        None => vec![],
    };
    if raw_ids.iter().all(|s| s.is_empty()) {
        return Err(Fallback("content_share create without receiver_ids"));
    }
    let mut ids = Vec::new();
    for r in &raw_ids {
        let r = if r == "self" { me.to_string() } else { r.clone() };
        match r.parse::<i64>() {
            Ok(i) => ids.push(i),
            Err(_) => return Err(Fallback("content_share create receiver lookup")),
        }
    }
    let pool = call.ctx.app.db.default_pool();
    let receivers = db::existing_user_ids(pool, &ids).await?;
    if receivers.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "No valid receiving users found"}),
        )));
    }
    if receivers.len() > 1 {
        // the sent share's `receivers` come back in no fixed order
        return Err(Fallback("content_share receivers order"));
    }
    let content_type = call.params.get("content_type").map(str::to_string);
    let content_id = call.params.get("content_id").map(str::to_string);
    let (Some(content_type), Some(content_id)) = (content_type.filter(|s| !s.is_empty()), content_id.filter(|s| !s.is_empty())) else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"message": "Content type and id required"}))));
    };
    const ALLOWED: [&str; 7] = ["assignment", "attachment", "discussion_topic", "page", "quiz", "module", "module_item"];
    if !ALLOWED.contains(&content_type.as_str()) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": format!("Content type not allowed. Allowed types: {}", ALLOWED.join(","))}),
        )));
    }
    let id: i64 = content_id.parse().map_err(|_| Fallback("content_share create content id"))?;
    let Some((Some(cctx), Some(cid), name)) = db::share_content(pool, &content_type, id).await? else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"message": "Requested share content not found"}))));
    };
    if content_type == "module_item" && super::param_to_boolean(call.params.value("include_module")) {
        return Err(Fallback("content_share module item with its module (horizon)"));
    }
    if !matches!(cctx.as_str(), "Course" | "Group" | "Account" | "User") {
        return Err(Fallback("content_share content context"));
    }
    // `shares_json` falls back on a course nickname; check it before any write
    if cctx == "Course" && canvas_db::courses_rows::course_nickname_for_user(pool, me, cid).await?.is_some() {
        return Err(Fallback("content_share course nickname"));
    }
    let plural = match content_type.as_str() {
        "quiz" => "quizzes".to_string(),
        t => format!("{t}s"),
    };
    // `create_content_export_from_api(export_params, content.context, @current_user)`
    let mut export_params = serde_json::Map::new();
    export_params.insert("skip_notifications".into(), json!(true));
    let mut select = serde_json::Map::new();
    select.insert(plural, json!([content_id]));
    export_params.insert("select".into(), Value::Object(select));
    export_params.insert("export_type".into(), json!("common_cartridge"));
    export_params.insert("selective_content_tag_export".into(), json!(false));
    call.params = crate::api::Params::from_query("").with_json(export_params);
    let export = match super::content_exports::create_export(&call, &cctx, &cid.to_string()).await? {
        Ok(e) => e,
        Err(res) => return Ok(res),
    };
    let root = db::context_root_account_id(pool, &cctx, cid).await?;
    let now = call.ctx.clock.now_naive();
    let sent = db::create_content_shares(pool, me, export.id, &name, root, &receivers, now).await?;
    let share = db::content_share_for_user(pool, me, sent).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut list = shares_json(&call, &[share]).await.map_err(crate::api::Fallback::after_write)?;
    Ok(call.enc.render(StatusCode::CREATED, list.pop().unwrap_or(Value::Null)))
}
