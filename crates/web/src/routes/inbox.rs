//! Route group `inbox` (`rust/docs/route-groups.md`):
//! `ConversationsController` (all actions except `unread_count`, which `chrome` owns)
//! and `SearchController` (`recipients` and `all_courses`).

pub(crate) mod address_book;
pub(crate) mod conversations;
mod page;
pub(crate) mod serialize;
mod stream_items;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_core::id::GlobalId;
use canvas_db::inbox_store;
use canvas_policy::facts::Settings;
use serde_json::{Value, json};

use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Params};
use crate::auth::Login;

pub type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        // HTML + non-API conversation routes
        .route("/conversations", ported(get(conversations_web_index).post(conversations_create)))
        .route("/conversations.json", ported(get(conversations_index).post(conversations_create)))
        // web (non-API) copies of the conversation actions
        .route("/inbox", ported(get(context_inbox)))
        .route("/conversations/unread", ported(get(|a, r| scope_redirect(a, r, "unread"))))
        .route("/conversations/starred", ported(get(|a, r| scope_redirect(a, r, "starred"))))
        .route("/conversations/sent", ported(get(|a, r| scope_redirect(a, r, "sent"))))
        .route("/conversations/archived", ported(get(|a, r| scope_redirect(a, r, "archived"))))
        .route("/conversations/batches", ported(get(web_batches)))
        .route("/conversations/mark_all_as_read", ported(post(web_mark_all_as_read)))
        .route(
            "/conversations/{id}",
            ported(get(web_show).put(web_update).patch(web_update).delete(web_destroy)),
        )
        .route("/conversations/{id}/add_message", ported(post(web_add_message)))
        .route("/conversations/{id}/add_recipients", ported(post(web_add_recipients)))
        .route("/conversations/{id}/remove_messages", ported(post(web_remove_messages)))
        // API v1 conversations collection + static sub-routes
        .route(
            "/api/v1/conversations",
            ported(get(conversations_index).post(conversations_create).put(conversations_batch_update)),
        )
        .route(
            "/api/v1/conversations.json",
            ported(get(conversations_index).post(conversations_create).put(conversations_batch_update)),
        )
        .route("/api/v1/conversations/deleted", ported(get(conversations_deleted_index)))
        .route("/api/v1/conversations/deleted.json", ported(get(conversations_deleted_index)))
        .route("/api/v1/conversations/restore", ported(put(conversations_restore_message)))
        .route("/api/v1/conversations/restore.json", ported(put(conversations_restore_message)))
        .route("/api/v1/conversations/mark_all_as_read", ported(post(conversations_mark_all_as_read)))
        .route("/api/v1/conversations/mark_all_as_read.json", ported(post(conversations_mark_all_as_read)))
        .route("/api/v1/conversations/batches", ported(get(conversations_batches)))
        .route("/api/v1/conversations/batches.json", ported(get(conversations_batches)))
        .route("/conversations/find_recipients", ported(get(web_find_recipients)))
        .route("/api/v1/conversations/find_recipients", ported(get(search_recipients)))
        .route("/api/v1/conversations/find_recipients.json", ported(get(search_recipients)))
        // API v1 single-conversation routes
        .route(
            "/api/v1/conversations/{id}",
            ported(get(conversations_show).put(conversations_update).delete(conversations_destroy)),
        )
        .route("/api/v1/conversations/{id}/add_message", ported(post(conversations_add_message)))
        .route("/api/v1/conversations/{id}/add_message.json", ported(post(conversations_add_message)))
        .route("/api/v1/conversations/{id}/add_recipients", ported(post(conversations_add_recipients)))
        .route("/api/v1/conversations/{id}/add_recipients.json", ported(post(conversations_add_recipients)))
        .route("/api/v1/conversations/{id}/remove_messages", ported(post(conversations_remove_messages)))
        .route("/api/v1/conversations/{id}/remove_messages.json", ported(post(conversations_remove_messages)))
        .route("/api/v1/conversations/{id}/delete_for_all", ported(delete(conversations_delete_for_all)))
        .route("/api/v1/conversations/{id}/delete_for_all.json", ported(delete(conversations_delete_for_all)))
        // Search routes
        .route("/api/v1/search/recipients", ported(get(search_recipients)))
        .route("/api/v1/search/recipients.json", ported(get(search_recipients)))
        .route("/search/recipients", ported(get(search_recipients)))
        .route("/search/recipients.json", ported(get(search_recipients)))
        .route("/search/all_courses", ported(get(page::all_courses)))
        .route("/api/v1/search/all_courses", ported(get(search_all_courses_api)))
        .route("/api/v1/search/rubrics", ported(get(search_rubrics)))
        .route("/search/rubrics", ported(get(search_rubrics_web)))
}

// ---------------------------------------------------------------------------
// Top-level axum entrypoints
// ---------------------------------------------------------------------------

async fn conversations_web_index(State(app): State<AppState>, req: Request) -> Response {
    if wants_json(&req) {
        let lang = accept_language(&req);
        api::serve(app, req, move |call| conversations::index(call, lang)).await
    } else {
        page::inbox_index(app, req).await
    }
}

/// `GET /inbox` (`context#inbox`): `redirect_to conversations_url, status: :moved_permanently`.
async fn context_inbox(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, |r| async move {
        if let Some(res) = reject_fake_student(&r, &headers).await? {
            return Ok(res);
        }
        let mut res = crate::redirect::found(&format!("{}/conversations", r.base_url()));
        *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
        Ok(crate::routes::auth::login_redirect::no_cache(res))
    })
    .await
}

/// `reject_student_view_student`: the 401 page with the Student View message.
async fn reject_fake_student(r: &crate::page::Req, headers: &axum::http::HeaderMap) -> Result<Option<Response>, Fallback> {
    let me = r.ctx.login.as_ref().expect("serve_user requires a login").user.id;
    let pool = r.ctx.app.db.default_pool();
    let (prefs, student_view) = canvas_db::chrome_counts::fake_student_facts(pool, me).await?;
    if student_view && Settings::parse(prefs.as_deref()).truthy("fake_student") {
        let shell = crate::page::Shell::load(r).await?;
        return crate::routes::users::reject_student_view_page(r, &shell, headers).await.map(Some);
    }
    Ok(None)
}

/// `GET /conversations/<scope>`: `conversations#index` with `redirect_scope`,
/// after `require_user`, `reject_student_view_student` and `infer_scope`.
async fn scope_redirect(State(app): State<AppState>, req: Request, scope: &'static str) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| async move {
        if let Some(res) = reject_fake_student(&r, &headers).await? {
            return Ok(res);
        }
        if r.params.get("filter_mode").is_some_and(|m| m != "or" && m != "and") {
            // `infer_scope`'s `render_error("filter_mode", "invalid")`, a
            // before_action that halts ahead of `cache_buster`
            let body = json!([{ "attribute": "filter_mode", "message": "invalid" }]);
            return Ok(crate::api::Encoding::default().render(StatusCode::BAD_REQUEST, body));
        }
        // `conversations_path(scope: params[:redirect_scope])`: the route's
        // `redirect_scope` default isn't a query value, so Rails drops it
        let _ = scope;
        Ok(crate::routes::auth::login_redirect::no_cache(crate::redirect::found(&format!("{}/conversations?", r.base_url()))))
    })
    .await
}

/// Web (non-API) paths: nobody logged in gets the login redirect, a 404
/// is rendered by the HTML error path (neither ported here), and a
/// non-XHR answer carries `no-store` like Rails' logged-in HTML responses.
async fn web<F>(logged_in: bool, xhr: bool, run: F) -> Outcome
where
    F: std::future::Future<Output = Outcome>,
{
    if !logged_in && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let res = run.await?;
    if res.status() == StatusCode::NOT_FOUND {
        return Err(Fallback::NOT_FOUND);
    }
    Ok(if xhr { res } else { crate::routes::auth::login_redirect::no_cache(res) })
}

async fn web_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    let has_json_ext = id.ends_with(".json");
    api::serve(app, req, move |call| async move {
        let logged_in = call.ctx.login.is_some();
        web(logged_in, xhr, conversations::show(call, id, xhr, has_json_ext, lang)).await
    })
    .await
}

async fn web_batches(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        let logged_in = call.ctx.login.is_some();
        web(logged_in, xhr, conversations::batches(call, lang)).await
    })
    .await
}

async fn web_mark_all_as_read(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        let logged_in = call.ctx.login.is_some();
        web(logged_in, xhr, conversations::mark_all_as_read(call, lang)).await
    })
    .await
}

macro_rules! web_write {
    ($name:ident, $action:path) => {
        async fn $name(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
            let xhr = is_xhr(&req);
            let lang = accept_language(&req);
            api::serve_json(app, req, move |call| async move {
                let logged_in = call.ctx.login.is_some();
                web(logged_in, xhr, $action(call, id, lang)).await
            })
            .await
        }
    };
}
web_write!(web_update, conversations::update);
web_write!(web_destroy, conversations::destroy);
web_write!(web_add_message, conversations::add_message);
web_write!(web_add_recipients, conversations::add_recipients);
web_write!(web_remove_messages, conversations::remove_messages);

async fn conversations_index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| conversations::index(call, lang)).await
}

async fn conversations_create(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::create(call, lang)).await
}

async fn conversations_batch_update(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::batch_update(call, lang)).await
}

async fn conversations_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    // `conversations#unread_count` with a format: `chrome` owns the action
    if id == "unread_count" || id == "unread_count.json" {
        return super::chrome::conversations_unread_count(State(app), req).await;
    }
    let xhr = is_xhr(&req);
    let lang = accept_language(&req);
    let has_json_ext = id.ends_with(".json");
    api::serve(app, req, move |call| conversations::show(call, id, xhr, has_json_ext, lang)).await
}

async fn conversations_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::update(call, id, lang)).await
}

async fn conversations_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::destroy(call, id, lang)).await
}

async fn conversations_add_message(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::add_message(call, id, lang)).await
}

async fn conversations_add_recipients(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::add_recipients(call, id, lang)).await
}

async fn conversations_remove_messages(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::remove_messages(call, id, lang)).await
}

async fn conversations_delete_for_all(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::delete_for_all(call, id, lang)).await
}

async fn conversations_deleted_index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| conversations::deleted_index(call, lang)).await
}

async fn conversations_restore_message(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::restore_message(call, lang)).await
}

async fn conversations_mark_all_as_read(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| conversations::mark_all_as_read(call, lang)).await
}

async fn conversations_batches(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| conversations::batches(call, lang)).await
}

async fn search_recipients(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| address_book::recipients_action(call, lang, xhr)).await
}

/// `GET /conversations/find_recipients`: the same `search#recipients`
/// outside `/api`. Its errors differ there (a login redirect, the HTML 404
/// page), so those requests go to Rails.
async fn web_find_recipients(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        if call.params.get("user_id").is_some_and(|s| !s.is_empty()) {
            return Err(Fallback("find_recipients outside /api user_id lookup"));
        }
        let res = address_book::recipients_action(call, lang, xhr).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

// ---------------------------------------------------------------------------
// Shared request helpers
// ---------------------------------------------------------------------------

pub(crate) fn accept_language(req: &Request) -> Option<String> {
    req.headers()
        .get("accept-language")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

pub(crate) fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

pub(crate) fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("");
    let json_pos = accept.match_indices("application/json").find_map(|(i, m)| {
        let next = accept.as_bytes().get(i + m.len()).copied();
        (next != Some(b'+')).then_some(i)
    });
    match json_pos {
        Some(jp) => match accept.find("text/html") {
            Some(hp) => jp < hp,
            None => true,
        },
        None => false,
    }
}

pub(crate) fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// Parse a local (shard 0) positive/non-negative numeric ID. Cross-shard IDs fall back.
pub(crate) fn parse_local_id(raw: &str) -> Result<Option<i64>, Fallback> {
    let s = strip_json(raw);
    let Some(gid) = GlobalId::parse(s) else {
        return Ok(None);
    };
    Ok(Some(gid.0))
}

/// Common pre-checks for `ConversationsController` and `SearchController#recipients`:
/// single-shard check, English locale check, `require_user`,
/// no masquerading, and optional `reject_student_view_student`.
pub(crate) async fn require_inbox_user<'a>(
    call: &'a Call,
    _lang: Option<&str>,
    reject_fake_student: bool,
) -> Result<Result<&'a Login, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if inbox_store::shard_count(pool).await? > 1 {
        return Err(Fallback("multi-shard environment"));
    }
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::None).await?;
    let Some(login) = &call.ctx.login else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    if login.pseudonym.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let me = login.user.id;
    if reject_fake_student {
        let (prefs, student_view) = canvas_db::chrome_counts::fake_student_facts(pool, me).await?;
        if student_view && Settings::parse(prefs.as_deref()).truthy("fake_student") {
            return Ok(Err(call.error(ApiError::Unauthorized)));
        }
    }
    Ok(Ok(login))
}

/// `ConversationsController#render_error(attribute, message, status = :bad_request)`.
pub(crate) fn render_error(call: &Call, attribute: &str, message: &str, status: StatusCode) -> Response {
    call.enc.render(
        status,
        json!([{ "attribute": attribute, "message": message }]),
    )
}

/// `ConversationsController#param_array(key)`: `Array(params[key].presence || []).compact`.
pub(crate) fn param_array(params: &Params, key: &str) -> Vec<String> {
    match params.value(key) {
        None | Some(api::Param::Null) => vec![],
        Some(api::Param::List(items)) => items
            .iter()
            .filter_map(|p| p.text().map(str::to_string))
            .collect(),
        Some(other) => match other.text() {
            Some(s) if !s.trim().is_empty() => vec![s.to_string()],
            _ => vec![],
        },
    }
}

/// `Array(params[:include])` (a list, or single non-null scalar).
pub(crate) fn include_list(params: &Params) -> Vec<String> {
    match params.value("include") {
        None | Some(api::Param::Null) => vec![],
        Some(api::Param::List(items)) => items
            .iter()
            .filter_map(|p| p.text().map(str::to_string))
            .collect(),
        Some(other) => other.text().map(|s| vec![s.to_string()]).unwrap_or_default(),
    }
}

/// `value_to_boolean` for a `Param` with explicit default if missing/null.
pub(crate) fn param_bool(params: &Params, key: &str, default: bool) -> bool {
    match params.get(key) {
        None => default,
        Some(s) => str_to_bool(s),
    }
}

pub(crate) fn str_to_bool(s: &str) -> bool {
    match s.to_ascii_lowercase().as_str() {
        "yes" | "y" | "true" | "t" | "on" | "1" => true,
        "no" | "n" | "false" | "f" | "off" | "0" | "" => false,
        other => api::paginate::ruby_to_i(other) != 0,
    }
}

/// Pure-Rust FIPS 180-4 SHA-1 lowercase hex digest, matching `Digest::SHA1.hexdigest`.
pub(crate) fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xefcd_ab89;
    let mut h2: u32 = 0x98ba_dcfe;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xc3d2_e1f0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdcu32),
                _ => (b ^ c ^ d, 0xca62_c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

/// `Conversation.private_hash_for(user_ids, context_code)`.
pub(crate) fn private_hash_for(user_ids: &[i64], context_code: Option<&str>) -> String {
    let mut sorted = user_ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut s = sorted
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    if let Some(code) = context_code {
        s.push('|');
        s.push_str(code);
    }
    sha1_hex(s.as_bytes())
}

/// `User#pronouns` formatted for API output.
pub(crate) fn format_pronouns(raw: Option<&str>, can_add_pronouns: bool) -> Value {
    if !can_add_pronouns {
        return Value::Null;
    }
    match raw {
        None => Value::Null,
        Some("she_her") => json!("She/Her"),
        Some("he_him") => json!("He/Him"),
        Some("they_them") => json!("They/Them"),
        Some(other) => json!(other),
    }
}

// ---------------------------------------------------------------------------
// GET /api/v1/search/all_courses (`SearchController#all_courses`)
// GET /api/v1/search/rubrics & GET /search/rubrics (`SearchController#rubrics`)
// ---------------------------------------------------------------------------

async fn search_all_courses_api(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, search_all_courses_api_inner).await
}

async fn search_rubrics(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, search_rubrics_inner).await
}

async fn search_rubrics_web(State(app): State<AppState>, req: Request) -> Response {
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let req_headers = req.headers().clone();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    api::serve(app, req, move |call| async move {
        let mut res = search_rubrics_inner_ref(&call).await?;
        res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        crate::routes::misc::ensure_web_session_cookie(&call.ctx, &req_headers, rc.as_ref(), &mut res).await;
        Ok(res)
    })
    .await
}

fn pg_ts_to_iso_utc(val: &mut Value) {
    if let Value::String(s) = val {
        let base = s.split('.').next().unwrap_or(s);
        let iso = if base.ends_with('Z') {
            base.to_string()
        } else {
            format!("{base}Z")
        };
        *s = iso;
    }
}

fn yaml_to_json_val(y: &yaml_rust2::Yaml) -> Value {
    match y {
        yaml_rust2::Yaml::Real(s) => s
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        yaml_rust2::Yaml::Integer(i) => json!(i),
        yaml_rust2::Yaml::String(s) => Value::String(s.strip_prefix(':').unwrap_or(s).to_string()),
        yaml_rust2::Yaml::Boolean(b) => Value::Bool(*b),
        yaml_rust2::Yaml::Array(a) => Value::Array(a.iter().map(yaml_to_json_val).collect()),
        yaml_rust2::Yaml::Hash(h) => {
            let mut m = serde_json::Map::new();
            for (k, v) in h {
                let ks = match k {
                    yaml_rust2::Yaml::String(s) => s.strip_prefix(':').unwrap_or(s).to_string(),
                    yaml_rust2::Yaml::Integer(i) => i.to_string(),
                    yaml_rust2::Yaml::Boolean(b) => b.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json_val(v));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

fn decode_yaml_field(raw: Option<&str>, default: Value) -> Value {
    let Some(s) = raw else {
        return default;
    };
    let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(s) else {
        return default;
    };
    let Some(doc) = docs.into_iter().next() else {
        return default;
    };
    let v = yaml_to_json_val(&doc);
    if v.is_null() { default } else { v }
}

async fn search_all_courses_api_inner(call: Call) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let root = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let root_settings = Settings::parse(root.settings.as_deref());
    if !root_settings.truthy("enable_course_catalog") {
        return Ok(call.error(ApiError::Unauthorized));
    }
    let search = call.params.get("search").filter(|s| !s.trim().is_empty());
    let public_only = call.params.has("public_only");
    let open_only = call.params.has("open_enrollment_only");
    let raw_rows = canvas_db::misc_rows::catalog_courses_raw_json(
        pool,
        root.id,
        search,
        public_only,
        open_only,
    )
    .await?;

    let page = crate::api::Page::from_params(&call.params, raw_rows.len())
        .ok_or(Fallback::INVALID_PAGE)?;
    let base_url = format!("{}/api/v1/search/all_courses", call.origin);
    let link = page.link_header(&base_url, &call.params);
    let slice = page.slice(&raw_rows);

    let default_quota: i64 = canvas_db::settings::get(pool, "course_default_quota")
        .await?
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(500_000_000);
    let mut out = Vec::with_capacity(slice.len());
    for raw in slice {
        let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        obj.remove("uuid");
        if let Some(v) = obj.shift_remove("career_learning_library_only") {
            obj.insert("career_learning_library_only".into(), v);
        }
        if obj.get("storage_quota").is_some_and(Value::is_null) {
            let aid = obj.get("account_id").and_then(Value::as_i64);
            let acct_quota = match aid {
                Some(id) => canvas_db::accounts_rows::find_account(pool, id)
                    .await?
                    .and_then(|a| a.default_storage_quota),
                None => None,
            };
            obj.insert("storage_quota".into(), json!(acct_quota.unwrap_or(default_quota)));
        }
        for k in ["start_at", "conclude_at", "created_at", "updated_at", "deleted_at", "archived_at"] {
            if let Some(v) = obj.get_mut(k) {
                pg_ts_to_iso_utc(v);
            }
        }
        if let Some(v) = obj.get_mut("tab_configuration") {
            let s = v.as_str().map(str::to_string);
            *v = decode_yaml_field(s.as_deref(), json!([]));
        }
        let mut allow_forum_att = true;
        if let Some(v) = obj.get_mut("settings") {
            let s = v.as_str().map(str::to_string);
            *v = decode_yaml_field(s.as_deref(), json!({}));
            if let Some(b) = v.get("allow_student_forum_attachments").and_then(Value::as_bool) {
                allow_forum_att = b;
            }
        }
        if let Some(v) = obj.get_mut("allow_student_forum_attachments") {
            *v = json!(allow_forum_att);
        }
        if let Some(v) = obj.get_mut("stuck_sis_fields") {
            *v = match v.as_str() {
                Some(s) if !s.is_empty() => json!(s.split(',').filter(|p| !p.is_empty()).collect::<Vec<_>>()),
                _ if v.is_null() || v.as_str() == Some("") => json!([]),
                _ => v.clone(),
            };
        }
        let raw_tz = obj
            .get("time_zone")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| root.default_time_zone.as_deref().filter(|s| !s.trim().is_empty()))
            .unwrap_or("Etc/UTC")
            .to_string();
        let tz = match raw_tz.as_str() {
            "UTC" => "Etc/UTC",
            n if n.contains('/') => n,
            n => canvas_serializers::course::rails_zone_iana(n).unwrap_or(n),
        };
        obj.insert("time_zone".into(), json!(tz));
        out.push(json!({ "course": Value::Object(obj) }));
    }

    let mut res = call.json(json!(out));
    if !link.is_empty() {
        if let Ok(v) = axum::http::HeaderValue::from_str(&link) {
            res.headers_mut().insert(axum::http::header::LINK, v);
        }
    }
    Ok(res)
}

async fn search_rubrics_inner(call: Call) -> Outcome {
    search_rubrics_inner_ref(&call).await
}

async fn search_rubrics_inner_ref(call: &Call) -> Outcome {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let Some(q) = call.params.get("q") else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'downcase' for nil".into()));
    };
    let q_lower = q.to_lowercase();
    let pool = call.ctx.app.db.default_pool();
    let raw_rows = canvas_db::misc_rows::search_rubrics_raw_json(pool, login.user.id, q).await?;

    let mut out = Vec::new();
    for raw in &raw_rows {
        let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let title_lower = obj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if !title_lower.contains(&q_lower) {
            continue;
        }
        for k in ["created_at", "updated_at"] {
            if let Some(v) = obj.get_mut(k) {
                pg_ts_to_iso_utc(v);
            }
        }
        if let Some(v) = obj.get_mut("data") {
            let s = v.as_str().map(str::to_string);
            if s.is_some() {
                *v = decode_yaml_field(s.as_deref(), Value::Null);
            }
        }
        out.push(json!({ "rubric": Value::Object(obj) }));
    }
    Ok(call.json(json!(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_ruby() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha1_hex(b"1,2"), "2219fecb861ae82ba2706e49a065c8d155e9f2a6");
        assert_eq!(
            private_hash_for(&[2, 1, 2], None),
            "2219fecb861ae82ba2706e49a065c8d155e9f2a6"
        );
        assert_eq!(
            private_hash_for(&[2, 1], Some("Course_5")),
            sha1_hex(b"1,2|Course_5")
        );
    }
}
