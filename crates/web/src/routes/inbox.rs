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
use axum::http::{StatusCode, header};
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
use crate::page::english_only;
use crate::proxy;

pub type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        // HTML + non-API conversation routes
        .route("/conversations", ported(get(conversations_web_index).post(conversations_create)))
        .route("/conversations.json", ported(get(conversations_index).post(conversations_create)))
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
    // Do not shadow `conversations#unread_count.json`, owned by `chrome`.
    if id == "unread_count" || id == "unread_count.json" {
        let (parts, body) = req.into_parts();
        return proxy::forward_parts(&app, parts, body, "conversations#unread_count (owned by chrome)").await;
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
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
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
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    Ok(Some(gid.0))
}

/// Common pre-checks for `ConversationsController` and `SearchController#recipients`:
/// single-shard check, English locale check, page views check, `require_user`,
/// no masquerading, and optional `reject_student_view_student`.
pub(crate) async fn require_inbox_user<'a>(
    call: &'a Call,
    lang: Option<&str>,
    reject_fake_student: bool,
) -> Result<Result<&'a Login, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if inbox_store::shard_count(pool).await? > 1 {
        return Err(Fallback("multi-shard environment"));
    }
    if canvas_db::settings::get(pool, "enable_page_views")
        .await?
        .is_some_and(|v| v != "false")
    {
        return Err(Fallback("page views"));
    }
    // English-only locale check (matches `courses.rs`)
    let root = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;
    if root.default_locale.is_some() {
        return Err(Fallback("root account locale"));
    }
    let Some(login) = &call.ctx.login else {
        english_only(lang, None)?;
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    if login.real.is_some() {
        return Err(Fallback("masquerading"));
    }
    if login.pseudonym.is_none() {
        return Err(Fallback("require_user without a pseudonym"));
    }
    let me = login.user.id;
    let user = canvas_db::users::profile(pool, me)
        .await?
        .ok_or(Fallback("user row"))?;
    if user.locale.is_some() {
        return Err(Fallback("user locale"));
    }
    if english_only(lang, user.browser_locale.as_deref())?
        && !canvas_db::users::set_browser_locale(pool, me, "en", call.ctx.clock.now_naive()).await?
    {
        return Err(Fallback("browser_locale save with callbacks"));
    }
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
