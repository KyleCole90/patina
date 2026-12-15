//! The part of `routes::inbox` other areas use; the rest is in
//! rust/crates/web-users/src/routes/inbox.rs.

pub mod address_book;
pub mod conversations;
pub mod serialize;
pub mod stream_items;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_policy::facts::Settings;
use serde_json::{Value, json};
use crate::api::{self, ApiError, Call, Fallback, Params};
use crate::auth::Login;

pub type Outcome = Result<Response, Fallback>;

/// `reject_student_view_student`: the 401 page with the Student View message.
pub async fn reject_fake_student(r: &crate::page::Req, headers: &axum::http::HeaderMap) -> Result<Option<Response>, Fallback> {
    let me = r.ctx.login.as_ref().expect("serve_user requires a login").user.id;
    let pool = r.ctx.app.db.default_pool();
    let (prefs, student_view) = canvas_db::chrome_counts::fake_student_facts(pool, me).await?;
    if student_view && Settings::parse(prefs.as_deref()).truthy("fake_student") {
        let shell = crate::page::Shell::load(r).await?;
        return crate::routes::users::reject_student_view_page(r, &shell, headers).await.map(Some);
    }
    Ok(None)
}

pub fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

pub fn wants_json(req: &Request) -> bool {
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

pub fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// Parse a local (shard 0) positive/non-negative numeric ID. Cross-shard IDs fall back.
pub fn parse_local_id(raw: &str) -> Result<Option<i64>, Fallback> {
    let s = strip_json(raw);
    let Some(gid) = GlobalId::parse(s) else {
        return Ok(None);
    };
    Ok(Some(gid.0))
}

/// Common pre-checks for `ConversationsController` and `SearchController#recipients`:
/// English locale check, `require_user`,
/// no masquerading, and optional `reject_student_view_student`.
pub async fn require_inbox_user<'a>(
    call: &'a Call,
    _lang: Option<&str>,
    reject_fake_student: bool,
) -> Result<Result<&'a Login, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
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
pub fn render_error(call: &Call, attribute: &str, message: &str, status: StatusCode) -> Response {
    call.enc.render(
        status,
        json!([{ "attribute": attribute, "message": message }]),
    )
}

/// `ConversationsController#param_array(key)`: `Array(params[key].presence || []).compact`.
pub fn param_array(params: &Params, key: &str) -> Vec<String> {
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
pub fn include_list(params: &Params) -> Vec<String> {
    match params.value("include") {
        None | Some(api::Param::Null) => vec![],
        Some(api::Param::List(items)) => items
            .iter()
            .filter_map(|p| p.text().map(str::to_string))
            .collect(),
        Some(other) => other.text().map(|s| vec![s.to_string()]).unwrap_or_default(),
    }
}

/// Pure-Rust FIPS 180-4 SHA-1 lowercase hex digest, matching `Digest::SHA1.hexdigest`.
pub fn sha1_hex(data: &[u8]) -> String {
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
pub fn private_hash_for(user_ids: &[i64], context_code: Option<&str>) -> String {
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
pub fn format_pronouns(raw: Option<&str>, can_add_pronouns: bool) -> Value {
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
