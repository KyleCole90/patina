//! The `ErrorReport` row Rails writes when a request raises
//! (`ApplicationController#rescue_action_in_public` → `Canvas::Errors.capture`
//! with `Canvas::Errors::Info#to_h`): the same columns and the same `data`
//! hash, in the same key order.
//!
//! Only process facts differ from Rails: `backtrace` (Ruby frames),
//! `hostname`, `pid` and the `Mime::Type`'s Ruby object `hash`.

use axum::http::request::Parts;
use canvas_core::yaml::{self, Value as Y};

use crate::api::Fallback;
use crate::ctx::Ctx;

/// ShowExceptions rewrites PATH_INFO and REQUEST_METHOD to dispatch the
/// error page, preserving the original REQUEST_PATH in the Rack environment.
#[derive(Clone)]
pub(crate) struct OriginalRequestPath(pub String);

#[derive(Clone)]
pub(crate) struct OriginalRoute(pub Vec<(String, String)>);

/// What the handler knows about the exception and the route.
pub struct Raised<'a> {
    /// `exception.class.name` (the `category` column).
    pub class: &'a str,
    /// `exception.to_s`.
    pub message: &'a str,
    pub response_code: u16,
    /// `RequestContext::Generator`'s meta headers at the raise (`""` before
    /// any were added; `"at=…;dk=…;o=…;n=…;"` later).
    pub meta_headers: &'a str,
    /// `request.path_parameters` in order, values as Ruby strings
    /// (`[("format","json"),("controller","files"),…]`); [`NIL`] for `nil`.
    pub path_parameters: &'a [(&'a str, &'a str)],
    /// `request.request_parameters`, already Ruby-`inspect`ed (`"{}"` for none).
    pub request_parameters: &'a str,
    /// The request's format: `json` or `html`.
    pub json: bool,
}

/// `"unknown-#{HostUrl.outgoing_email_domain.gsub(/[^a-zA-Z0-9]/, "-")}@instructure.example.com"`.
pub fn unknown_email() -> String {
    let domain = &crate::api::outgoing_mail::config().domain;
    let slug: String = domain.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    format!("unknown-{slug}@instructure.example.com")
}

/// A `nil` path parameter value in [`Raised::path_parameters`]
/// (`render_unauthorized_action` sets `path_parameters[:format] = nil`).
pub const NIL: &str = "\0nil";

/// An explicit `defaults: { format: :csv }` is a Symbol in path_parameters.
const CSV_DEFAULT: &str = "\0:csv";

/// Ruby 3.4 `String#inspect` for the plain strings request params hold.
pub fn ruby_str(s: &str) -> String {
    let mut out = String::from("\"");
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\x1b' => out.push_str("\\e"),
            // `"#{"`, `"#$"` and `"#@"` would interpolate
            '#' if matches!(chars.peek(), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const FILTERED: &[&str] = &[
    "password", "old_password", "password_confirmation", "auth_password", "access_token", "api_key",
    "client_secret", "fb_sig_friends", "refresh_token", "session_token",
];

/// `LoggingFilter.filter_params(params).inspect` for a form body: Rack's
/// nested hash with string keys, `"key" => "value"`.
pub fn inspect_form(body: &[u8]) -> String {
    inspect_fields(form_urlencoded::parse(body).map(|(k, v)| (k.into_owned(), v.into_owned())))
}

fn inspect_fields(fields: impl IntoIterator<Item = (String, String)>) -> String {
    #[derive(Default)]
    struct Node(Vec<(String, Entry)>);
    enum Entry {
        Leaf(String),
        List(Vec<String>),
        Hash(Node),
        Hashes(Vec<Node>),
    }
    fn has_path(node: &Node, keys: &[String]) -> bool {
        match node.0.iter().find(|(k, _)| *k == keys[0]) {
            None => false,
            Some(_) if keys.len() == 1 => true,
            Some((_, Entry::Hash(child))) => has_path(child, &keys[1..]),
            Some(_) => false,
        }
    }
    fn insert(node: &mut Node, keys: &[String], value: String) {
        let (first, rest) = (&keys[0], &keys[1..]);
        // `name[][key]=v`: Rack fills the last hash until it has `key`,
        // then starts a new one
        if rest.len() > 1 && rest[0].is_empty() {
            let path = &rest[1..];
            if !node.0.iter().any(|(k, e)| k == first && matches!(e, Entry::Hashes(_))) {
                node.0.retain(|(k, _)| k != first);
                node.0.push((first.clone(), Entry::Hashes(Vec::new())));
            }
            if let Some((_, Entry::Hashes(list))) = node.0.iter_mut().find(|(k, _)| k == first) {
                if list.last().is_none_or(|last| !path.iter().any(String::is_empty) && has_path(last, path)) {
                    list.push(Node::default());
                }
                insert(list.last_mut().expect("pushed"), path, value);
            }
            return;
        }
        // `name[]=v`: Rack appends to an array
        if rest.len() == 1 && rest[0].is_empty() {
            match node.0.iter_mut().find(|(k, _)| k == first) {
                Some((_, Entry::List(l))) => l.push(value),
                Some((_, e)) => *e = Entry::List(vec![value]),
                None => node.0.push((first.clone(), Entry::List(vec![value]))),
            }
            return;
        }
        if rest.is_empty() {
            match node.0.iter_mut().find(|(k, _)| k == first) {
                Some((_, e)) => *e = Entry::Leaf(value),
                None => node.0.push((first.clone(), Entry::Leaf(value))),
            }
            return;
        }
        if !node.0.iter().any(|(k, e)| k == first && matches!(e, Entry::Hash(_))) {
            node.0.retain(|(k, _)| k != first);
            node.0.push((first.clone(), Entry::Hash(Node::default())));
        }
        if let Some((_, Entry::Hash(child))) = node.0.iter_mut().find(|(k, _)| k == first) {
            insert(child, rest, value);
        }
    }
    fn render(node: &Node) -> String {
        if node.0.is_empty() {
            return "{}".into();
        }
        let items: Vec<String> = node
            .0
            .iter()
            .map(|(k, e)| {
                let v = if FILTERED.contains(&k.to_ascii_lowercase().as_str()) {
                    ruby_str("[FILTERED]")
                } else {
                    match e {
                        Entry::Leaf(s) => ruby_str(s),
                        Entry::List(l) => format!("[{}]", l.iter().map(|s| ruby_str(s)).collect::<Vec<_>>().join(", ")),
                        Entry::Hash(h) => render(h),
                        Entry::Hashes(l) => format!("[{}]", l.iter().map(render).collect::<Vec<_>>().join(", ")),
                    }
                };
                format!("{} => {v}", ruby_str(k))
            })
            .collect();
        format!("{{{}}}", items.join(", "))
    }
    let mut root = Node::default();
    for (k, v) in fields {
        let mut keys = Vec::new();
        let (head, mut rest) = match k.find('[') {
            Some(i) => (&k[..i], &k[i..]),
            None => (&k[..], ""),
        };
        keys.push(head.to_string());
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else { break };
            keys.push(stripped[..end].to_string());
            rest = &stripped[end + 1..];
        }
        let list = keys.len() > 1 && keys.last().is_some_and(String::is_empty);
        let named = if list { &keys[..keys.len() - 1] } else { &keys[..] };
        if named[0].is_empty() || named.iter().skip(2).any(String::is_empty) || (named.len() > 1 && named[1].is_empty() && named.len() < 3) {
            continue;
        }
        insert(&mut root, &keys, v);
    }
    render(&root)
}

/// Rack text form fields and Rails' JSON MIME aliases share the same
/// filtered Ruby inspection. File parts still require the upload parser.
pub fn inspect_body(content_type: Option<&str>, body: &[u8]) -> Option<String> {
    let ct = content_type.unwrap_or("");
    let media = ct.split(';').next().unwrap_or("").trim();
    match media {
        "" | "application/x-www-form-urlencoded" => Some(inspect_form(body)),
        "multipart/related" => super::params::multipart_fields(ct, body).map(inspect_fields),
        "multipart/form-data" => {
            let fields = super::Params::from_query("").with_multipart(ct, body)?;
            Some(inspect_json(&serde_json::to_vec(&fields.tree_json()).ok()?))
        }
        "text/x-json" | "application/jsonrequest" | "application/problem+json" => Some(inspect_json(body)),
        _ if media.starts_with("application/json") => Some(inspect_json(body)),
        _ => None,
    }
}

/// `LoggingFilter.filter_params(params).inspect` for a JSON body: Rails'
/// JSON params parser, which puts a non-object body under `_json`.
pub fn inspect_json(body: &[u8]) -> String {
    use super::Param;
    fn render(v: &Param) -> String {
        match v {
            Param::Null => "nil".into(),
            Param::Bool(b) => b.to_string(),
            Param::Num(n) => super::params::ruby_num_to_s(n),
            Param::Str(s) => ruby_str(s),
            Param::List(a) => format!("[{}]", a.iter().filter(|v| !matches!(v, Param::Null)).map(render).collect::<Vec<_>>().join(", ")),
            Param::Hash(o) => {
                let items: Vec<String> = o.iter().map(|(k, v)| {
                    let v = if FILTERED.contains(&k.to_ascii_lowercase().as_str()) { ruby_str("[FILTERED]") } else { render(v) };
                    format!("{} => {v}", ruby_str(k))
                }).collect();
                format!("{{{}}}", items.join(", "))
            }
        }
    }
    match super::oj::parse(body) {
        Ok(p) if matches!(p.value, Param::Hash(_)) => render(&p.value),
        Ok(p) => format!("{{\"_json\" => {}}}", render(&p.value)),
        Err(_) => "{}".into(),
    }
}

pub(crate) fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
}

fn mime(path: &str, json: bool, accept: Option<&str>) -> Y {
    // a registered path extension decides the format before Accept
    request_mime(if path.ends_with(".atom") {
        "atom"
    } else if path.ends_with(".txt") || accept.is_some_and(|a| a.starts_with("text/plain")) {
        "text"
    } else if !json && accept.map(str::trim) == Some("*/*") {
        "*/*"
    } else if json {
        "json"
    } else {
        "html"
    })
}

/// A route's `format` default or path extension, which wins over the
/// negotiated format.
fn path_format(path_parameters: &[(&str, &str)]) -> Option<&'static str> {
    path_parameters.iter().find(|(k, _)| *k == "format").and_then(|&(_, v)| match v {
        "mp4" => Some("mp4"),
        "zip" => Some("zip"),
        CSV_DEFAULT => Some("csv"),
        "atom" => Some("atom"),
        "rss" => Some("rss"),
        "csv" => Some("csv"),
        _ => None,
    })
}

fn request_mime(symbol: &str) -> Y {
    let s = |v: &str| Y::Str(v.into());
    let (sym, string, synonyms) = match super::format::MIME_SET.iter().find(|(name, ..)| *name == symbol) {
        Some(&(sym, string, synonyms)) => (Y::Symbol(sym.into()), string, synonyms),
        None if symbol == "*/*" => (Y::Nil, "*/*", &[][..]),
        None => return Y::Object { class: "Mime::NullType".into(), ivars: vec![] },
    };
    Y::Object {
        class: "Mime::Type".into(),
        ivars: vec![
            (s("symbol"), sym),
            (s("synonyms"), Y::Array(synonyms.iter().copied().map(s).collect())),
            (s("string"), s(string)),
            (s("hash"), Y::Int(0)),
        ],
    }
}

/// Who raised: `Canvas::Errors::Info`'s tags.
pub struct Who {
    pub user_id: Option<i64>,
    pub account_id: i64,
}

/// Writes the row and answers its id (`error_report_id` in the JSON body).
pub async fn log(ctx: &Ctx, parts: &Parts, raised: &Raised<'_>, request_context_id: &str) -> Result<i64, Fallback> {
    log_team(ctx, parts, raised, request_context_id, "unknown").await
}

/// A rescued action has the negotiated request format, including any
/// format change made by fix_xhr_requests.
pub(crate) async fn log_with_format(
    ctx: &Ctx, parts: &Parts, raised: &Raised<'_>, request_context_id: &str, format: &str, team: &str,
) -> Result<i64, Fallback> {
    let who = Who {
        user_id: ctx.login.as_ref().map(|l| l.user.id),
        account_id: ctx.domain_root_account.id,
    };
    Ok(log_for_team_fmt(ctx.app.db.default_pool(), ctx.clock.now_naive(), &who, parts, raised, request_context_id, team, Some(format)).await?)
}

/// [`log`] for an exception raised in a file `config/teams/*.yml` owns
/// (`CodeOwnership.for_backtrace`): `inst.team` is that team's name.
pub async fn log_team(ctx: &Ctx, parts: &Parts, raised: &Raised<'_>, request_context_id: &str, team: &str) -> Result<i64, Fallback> {
    let who = Who {
        user_id: ctx.login.as_ref().map(|l| l.user.id),
        account_id: ctx.domain_root_account.id,
    };
    Ok(log_for_team_fmt(ctx.app.db.default_pool(), ctx.clock.now_naive(), &who, parts, raised, request_context_id, team, None).await?)
}

/// [`log`] before a [`Ctx`] exists (a refusal inside `load_user`).
pub async fn log_for(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    who: &Who,
    parts: &Parts,
    raised: &Raised<'_>,
    request_context_id: &str,
) -> Result<i64, canvas_db::Error> {
    log_for_team_fmt(pool, now, who, parts, raised, request_context_id, "unknown", None).await
}

/// [`log_for`] with the owning team (`inst.team`).
pub async fn log_for_team(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    who: &Who,
    parts: &Parts,
    raised: &Raised<'_>,
    request_context_id: &str,
    team: &str,
) -> Result<i64, canvas_db::Error> {
    log_for_team_fmt(
        pool,
        now,
        who,
        parts,
        raised,
        request_context_id,
        team,
        None,
    )
    .await
}

/// `OAuth::Helper.parse_header`: `None` where it raises (odd pieces).
pub(crate) fn oauth_fields(h: &str) -> Option<indexmap::IndexMap<String, String>> {
    if !h.starts_with("OAuth") {
        return Some(indexmap::IndexMap::new());
    }
    let rest = h.get(6..).unwrap_or("");
    let pieces: Vec<&str> = rest.split([',', '=', '&']).collect();
    if pieces.len() % 2 != 0 {
        return None;
    }
    let un = |v: &str| {
        let v = v.trim();
        let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v);
        crate::routes::lti::crypto::oauth_unescape(v)
    };
    Some(pieces.chunks(2).map(|c| (un(c[0]), un(c[1]))).collect())
}

/// `cookie_jar[:log_session_id]`, unescaped as Rack does.
pub(crate) fn log_session_id(headers: &axum::http::HeaderMap) -> Option<String> {
    let raw = crate::routes::auth::session_cookie::cookie_raw(headers, "log_session_id")?;
    let raw = raw.replace('&', "%26");
    form_urlencoded::parse(format!("v={raw}").as_bytes()).next().map(|(_, v)| v.into_owned())
}

async fn log_for_team_fmt(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    who: &Who,
    parts: &Parts,
    raised: &Raised<'_>,
    request_context_id: &str,
    team: &str,
    format: Option<&str>,
) -> Result<i64, canvas_db::Error> {
    let header = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let s = |v: &str| Y::Str(v.into());
    let mut data: Vec<(Y, Y)> = vec![
        (s("inst.team"), s(team)),
        (s("type"), Y::Nil),
        (s("response_code"), Y::Int(raised.response_code.into())),
        (s("request_id"), s(request_context_id)),
        // `RequestContext::Generator`: the `log_session_id` cookie the
        // request came with, not the session it loads
        (s("session_id"), log_session_id(&parts.headers).map_or(Y::Nil, Y::Str)),
        (s("meta_headers"), s(raised.meta_headers)),
        (s("format"), if let Some(f) = path_format(raised.path_parameters) {
            request_mime(f)
        } else {
            format.map_or_else(|| mime(parts.uri.path(), raised.json, header("accept").as_deref()), request_mime)
        }),
    ];
    push_request_env(&mut data, parts, raised.path_parameters, raised.request_parameters);
    if let Some(auth) = header("authorization")
        && let Some(fields) = oauth_fields(&auth)
    {
        data.extend(fields.into_iter().map(|(k, v)| (Y::Str(k), Y::Str(v))));
    }
    data.push((s("exception_message"), s(&truncate(raised.message))));
    data.push((s("hostname"), Y::Str(hostname())));
    data.push((s("pid"), Y::Int(std::process::id().into())));

    let user_id = who.user_id;
    let email = match user_id {
        Some(id) => canvas_db::chrome_counts::user_email(pool, id).await?.filter(|e| !e.is_empty()),
        None => None,
    }
    .unwrap_or_else(unknown_email);
    let method = parts.method.as_str().to_ascii_lowercase();
    let message = truncate(raised.message);
    let user_agent = header("user-agent");
    let data = yaml::encode(&Y::Hash(data));
    let row = canvas_db::auth_error_reports::ExceptionRow {
        message: &message,
        category: raised.class,
        backtrace: "",
        email: &email,
        user_agent: user_agent.as_deref(),
        request_method: &method,
        request_context_id,
        user_id,
        account_id: Some(who.account_id),
        data: &data,
    };
    Ok(canvas_db::auth_error_reports::insert(pool, &row, now).await?)
}

/// `Canvas::Errors::Info.useful_http_env_stuff_from_request`: the env keys
/// a request has, `REMOTE_ADDR` and the filtered parameters.
fn push_request_env(data: &mut Vec<(Y, Y)>, parts: &Parts, path_parameters: &[(&str, &str)], request_parameters: &str) {
    let header = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let host = header("host").unwrap_or_else(|| "localhost".into());
    // Puma's `default_server_port`: 443 behind an https proxy
    let https = header("x-forwarded-proto").is_some_and(|p| p.starts_with("https"))
        || header("x-forwarded-scheme").as_deref() == Some("https")
        || header("x-forwarded-ssl").as_deref() == Some("on");
    let (server_name, server_port) = match host.rsplit_once(':') {
        Some((n, p)) => (n.to_string(), p.to_string()),
        None => (host.clone(), if https { "443" } else { "80" }.into()),
    };
    let path = parts.uri.path();
    let query = parts.uri.query().unwrap_or("");
    let scheme = header("x-forwarded-proto").unwrap_or_else(|| "http".into());
    let url = if query.is_empty() { format!("{scheme}://{host}{path}") } else { format!("{scheme}://{host}{path}?{query}") };
    let filter = |s: &str| filter_query_string(s);
    let s = |v: &str| Y::Str(v.into());
    let env: [(&str, Option<String>); 17] = [
        ("HTTP_ACCEPT", header("accept")),
        ("HTTP_ACCEPT_ENCODING", header("accept-encoding")),
        ("HTTP_HOST", header("host")),
        ("HTTP_REFERER", header("referer")),
        ("HTTP_USER_AGENT", header("user-agent")),
        ("PATH_INFO", Some(path.to_string())),
        ("QUERY_STRING", Some(filter(&format!("?{query}")))),
        ("REMOTE_HOST", None),
        ("REQUEST_METHOD", Some(parts.method.as_str().to_string())),
        ("REQUEST_PATH", Some(parts.extensions.get::<OriginalRequestPath>()
            .map_or_else(|| path.to_string(), |original| original.0.clone()))),
        ("REQUEST_URI", Some(filter(&url))),
        ("SERVER_NAME", Some(server_name)),
        ("SERVER_PORT", Some(server_port)),
        ("SERVER_PROTOCOL", Some("HTTP/1.1".into())),
        ("HTTP_X_FORWARDED_HOST", header("x-forwarded-host")),
        ("HTTP_X_FORWARDED_PROTO", header("x-forwarded-proto")),
        ("HTTP_X_FORWARDED_FOR", header("x-forwarded-for")),
    ];
    for (k, v) in env {
        if let Some(v) = v {
            data.push((s(k), Y::Str(v)));
        }
    }
    let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer);
    data.push((s("REMOTE_ADDR"), remote_ip.map_or(Y::Nil, |ip| Y::Str(ip.to_string()))));
    let path_params: Vec<String> =
        path_parameters
            .iter()
            .map(|&(k, v)| match (k, v) {
                (_, NIL) => format!("{k}: nil"),
                ("format", CSV_DEFAULT) => "format: :csv".into(),
                // This route uses a symbol default, unlike ApiRouteSet.
                ("format", "json") if path_parameters.contains(&("controller", "rubric_assessment_imports")) => {
                    "format: :json".into()
                }
                _ => format!("{k}: {}", ruby_str(v)),
            })
            .collect();
    data.push((s("path_parameters"), Y::Str(format!("{{{}}}", path_params.join(", ")))));
    data.push((s("query_parameters"), Y::Str(inspect_form(query.as_bytes()))));
    data.push((s("request_parameters"), Y::Str(request_parameters.chars().take(65_535).collect())));
}

/// `Canvas::Errors.capture("<message>", info)` with a String "exception"
/// inside a request: `ErrorReport.log_error` takes the string as the
/// category, and the tags and extras that name a column (`account_id`,
/// `user_id`, `request_context_id`, `request_method`, `user_agent`,
/// `message`) fill it. No backtrace, no `exception_message`.
pub struct Captured<'a> {
    pub category: &'a str,
    /// `tags[:type]`, a Symbol.
    pub type_symbol: &'a str,
    /// `extra[:message]` (the `message` column).
    pub message: &'a str,
    /// The meta headers when `capture` ran.
    pub meta_headers: &'a str,
    /// `request.request_parameters`, already Ruby-`inspect`ed.
    pub request_parameters: &'a str,
    /// The extras after the request's own (`canvas_error_info` and the
    /// caller's), in order.
    pub extra: Vec<(&'a str, Y)>,
}

pub async fn log_captured(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    who: &Who,
    parts: &Parts,
    c: &Captured<'_>,
    request_context_id: &str,
) -> Result<i64, canvas_db::Error> {
    let header = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let s = |v: &str| Y::Str(v.into());
    let mut data: Vec<(Y, Y)> = vec![
        (s("inst.team"), s("unknown")),
        (s("type"), Y::Symbol(c.type_symbol.into())),
        (s("request_id"), s(request_context_id)),
        (s("session_id"), log_session_id(&parts.headers).map_or(Y::Nil, Y::Str)),
        (s("meta_headers"), s(c.meta_headers)),
        (s("format"), mime(parts.uri.path(), parts.uri.path().starts_with("/api/"), header("accept").as_deref())),
    ];
    let path_parameters = route_path_parameters(parts);
    let path_parameters: Vec<(&str, &str)> = path_parameters.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    push_request_env(&mut data, parts, &path_parameters, c.request_parameters);
    for (k, v) in &c.extra {
        data.push((s(k), v.clone()));
    }
    data.push((s("hostname"), Y::Str(hostname())));
    data.push((s("pid"), Y::Int(std::process::id().into())));
    let email = match who.user_id {
        Some(id) => canvas_db::chrome_counts::user_email(pool, id).await?.filter(|e| !e.is_empty()),
        None => None,
    }
    .unwrap_or_else(unknown_email);
    let user_agent = header("user-agent");
    let row = canvas_db::auth_error_reports::CapturedRow {
        message: c.message,
        category: c.category,
        email: &email,
        user_agent: user_agent.as_deref(),
        request_method: &parts.method.as_str().to_ascii_lowercase(),
        request_context_id,
        user_id: who.user_id,
        account_id: Some(who.account_id),
        data: &yaml::encode(&Y::Hash(data)),
    };
    Ok(canvas_db::auth_error_reports::insert_captured_request(pool, &row, now).await?)
}

/// `Canvas::Errors.capture(e, { type:, account_id:, ... })` from inside an
/// action: `data` is the request context (`RequestContext::Generator`'s id,
/// the `log_session_id` cookie, the meta headers so far), then `extra` in
/// order, then the exception facts. `account_id` goes to its column, and no
/// request column is set. `inst.team` is `unknown` (a backtrace through gems).
pub async fn capture(
    ctx: &Ctx,
    parts: &Parts,
    class: &str,
    message: &str,
    extra: Vec<(Y, Y)>,
    account_id: Option<i64>,
) -> Result<i64, Fallback> {
    let meta = parts.extensions.get::<crate::request_context::RequestContext>().map(|rc| rc.meta());
    capture_at(ctx.app.db.default_pool(), ctx.clock.now_naive(), parts, class, message, extra, account_id, meta).await
}

/// The same capture before controller dispatch can have a request id but
/// no controller or action in its meta headers.
pub(crate) async fn capture_at(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    parts: &Parts,
    class: &str,
    message: &str,
    extra: Vec<(Y, Y)>,
    account_id: Option<i64>,
    meta: Option<String>,
) -> Result<i64, Fallback> {
    capture_in(pool, now, parts, class, message, vec![], extra, account_id, meta).await
}

/// CanvasErrors merges controller-provided metadata before request facts.
pub(crate) async fn capture_with_context(
    ctx: &Ctx,
    parts: &Parts,
    class: &str,
    message: &str,
    context: Vec<(Y, Y)>,
    extra: Vec<(Y, Y)>,
    account_id: Option<i64>,
) -> Result<i64, Fallback> {
    let meta = parts.extensions.get::<crate::request_context::RequestContext>().map(|rc| rc.meta());
    capture_in(ctx.app.db.default_pool(), ctx.clock.now_naive(), parts, class, message, context, extra, account_id, meta).await
}

async fn capture_in(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    parts: &Parts,
    class: &str,
    message: &str,
    context: Vec<(Y, Y)>,
    extra: Vec<(Y, Y)>,
    account_id: Option<i64>,
    meta: Option<String>,
) -> Result<i64, Fallback> {
    let message = truncate(message);
    let data = capture_data(parts, context, extra, Some(&message), meta);
    canvas_db::auth_error_reports::insert_captured(pool, class, &message, &unknown_email(), account_id, &data, now)
        .await
        .map_err(crate::api::raised::db_err)
}

/// Captures without an exception omit exception_message.
pub(crate) fn capture_message_data(parts: &Parts, extra: Vec<(Y, Y)>) -> String {
    let meta = parts.extensions.get::<crate::request_context::RequestContext>().map(|rc| rc.meta());
    capture_data(parts, vec![], extra, None, meta)
}

fn capture_data(parts: &Parts, context: Vec<(Y, Y)>, extra: Vec<(Y, Y)>, exception: Option<&str>, meta: Option<String>) -> String {
    let rc = parts.extensions.get::<crate::request_context::RequestContext>();
    capture_context_data(rc, log_session_id(&parts.headers), context, extra, exception, meta)
}

/// Model callbacks can report a message after the controller consumed the request.
pub(crate) fn capture_message_in_context(ctx: &Ctx, extra: Vec<(Y, Y)>) -> String {
    let rc = ctx.request_context.as_ref();
    capture_context_data(rc, rc.and_then(|rc| rc.log_session_id()), vec![], extra, None, rc.map(|rc| rc.meta()))
}

fn capture_context_data(
    rc: Option<&crate::request_context::RequestContext>,
    session_id: Option<String>,
    context: Vec<(Y, Y)>,
    extra: Vec<(Y, Y)>,
    exception: Option<&str>,
    meta: Option<String>,
) -> String {
    let s = |v: &str| Y::Str(v.into());
    let mut data = vec![(s("inst.team"), s("unknown"))];
    data.extend(context);
    data.extend([
        (s("request_id"), rc.map_or(Y::Nil, |rc| Y::Str(rc.id()))),
        (s("session_id"), session_id.map_or(Y::Nil, Y::Str)),
        (s("meta_headers"), meta.map_or(Y::Nil, Y::Str)),
    ]);
    data.extend(extra);
    if let Some(message) = exception {
        data.push((s("exception_message"), s(message)));
    }
    data.push((s("hostname"), Y::Str(hostname())));
    data.push((s("pid"), Y::Int(std::process::id().into())));
    yaml::encode(&Y::Hash(data))
}

/// `message.truncate(1024, omission: "...<truncated>")`.
fn truncate(s: &str) -> String {
    if s.chars().count() <= 1024 {
        return s.to_string();
    }
    let mut t: String = s.chars().take(1024 - 14).collect();
    t.push_str("...<truncated>");
    t
}

/// `LoggingFilter.filter_query_string`.
fn filter_query_string(qs: &str) -> String {
    const EXT: &[&str] = &["pseudonym[password]", "pseudonym_session[password]", "login[password]", "login[old_password]"];
    let mut out = String::new();
    let mut rest = qs;
    while let Some(i) = rest.find(['?', '&']) {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 1..];
        let end = rest.find('&').unwrap_or(rest.len());
        let pair = &rest[..end];
        match pair.split_once('=') {
            Some((k, v)) if !v.is_empty() && (FILTERED.contains(&k) || EXT.contains(&k)) => {
                out.push_str(k);
                out.push_str("=[FILTERED]");
            }
            _ => out.push_str(pair),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A random `RequestContext::Generator.request_id` (a UUID v4).
pub fn request_context_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_like_ruby() {
        assert_eq!(
            inspect_form(b"communication_channel[token]=registration_token&communication_channel[type]=push"),
            r#"{"communication_channel" => {"token" => "registration_token", "type" => "push"}}"#
        );
        assert_eq!(inspect_form(b""), "{}");
        assert_eq!(inspect_form(b"role[]=garbage&role[]=x"), r#"{"role" => ["garbage", "x"]}"#);
        assert_eq!(inspect_form(b"password=x&a=1"), r#"{"password" => "[FILTERED]", "a" => "1"}"#);
        assert_eq!(filter_query_string("?access_token=abc&x=1"), "?access_token=[FILTERED]&x=1");
        assert_eq!(
            inspect_json(br#"{"plannable_type":"bogus","plannable_id":1,"x":{"a":[true,null,1.5,100.0,1e20]},"password":"p"}"#),
            r#"{"plannable_type" => "bogus", "plannable_id" => 1, "x" => {"a" => [true, 1.5, 100.0, 1.0e+20]}, "password" => "[FILTERED]"}"#
        );
        assert_eq!(inspect_json(b"[1]"), r#"{"_json" => [1]}"#);
        assert_eq!(inspect_json(b"{}"), "{}");
    }
}

/// `request.path_parameters` from the check suite's route table
/// (`rust/docs/route-actions.tsv`, then `rust/oracle/route-coverage.tsv`): API routes put their `format: "json"`
/// default first; a `.json` suffix elsewhere comes last. Empty when no
/// route matches.
pub fn route_path_parameters(parts: &Parts) -> Vec<(String, String)> {
    if let Some(original) = parts.extensions.get::<OriginalRoute>() {
        return original.0.clone();
    }
    // the suite's routes, then the full list (a tie keeps the first)
    static TABLES: [&str; 2] = [
        include_str!("../../../../docs/route-actions.tsv"),
        include_str!("../../../../oracle/route-coverage.tsv"),
    ];
    let method = parts.method.as_str();
    let raw = parts.uri.path();
    let api = raw.starts_with("/api/");
    let (path, suffix) = match raw.rsplit_once('.') {
        Some((p, ext)) if !ext.contains('/') && !p.is_empty() => (p, Some(ext)),
        _ => (raw, None),
    };
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let mut best: Option<(usize, Vec<(String, String)>, &str, bool)> = None;
    for line in TABLES.iter().flat_map(|t| t.lines().skip(1)) {
        let mut cols = line.split('\t');
        let (Some(m), Some(pat), Some(ca)) = (cols.next(), cols.next(), cols.next()) else { continue };
        let pat = pat.strip_suffix("(.:format)").unwrap_or(pat);
        // Student view has one optional final segment. Both routes
        // establish the course context before looking up the test role.
        let student_view = pat.strip_suffix("(/:redirect_to_referer)");
        let pat = student_view.unwrap_or(pat);
        if m != method || pat.contains('(') {
            continue;
        }
        let mut psegs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
        if student_view.is_some() && psegs.len() + 1 == segs.len() {
            psegs.push(":redirect_to_referer");
        }
        let mut binds = Vec::new();
        let mut literals = 0;
        // a trailing `*glob` takes the rest of the path, extension and all
        let glob = psegs.last().and_then(|p| p.strip_prefix('*'));
        let mut ok = match glob {
            Some(name) => {
                psegs.pop();
                let raw_segs: Vec<&str> = raw.split('/').filter(|s| !s.is_empty()).collect();
                let fits = raw_segs.len() > psegs.len();
                if fits {
                    binds.push((name.to_string(), raw_segs[psegs.len()..].join("/")));
                }
                fits
            }
            None => psegs.len() == segs.len(),
        };
        for (p, s) in psegs.iter().zip(&segs) {
            if !ok {
                break;
            }
            if let Some((prefix, name)) = p.split_once(':') {
                if let Some(val) = s.strip_prefix(prefix) {
                    if !prefix.is_empty() {
                        literals += 1;
                    }
                    binds.push((name.to_string(), val.to_string()));
                } else {
                    ok = false;
                }
            } else if p == s {
                literals += 1;
            } else {
                ok = false;
            }
        }
        if ok && ca == "jobs_v2#list" && !segs.last().is_some_and(|s| crate::route_actions::jobs_list_segment(s)) {
            continue;
        }
        if ok && best.as_ref().is_none_or(|(l, _, _, _)| literals > *l) {
            // the glob's bind goes last, after the segments before it
            if glob.is_some() {
                binds.rotate_left(1);
            }
            best = Some((literals, binds, ca, glob.is_some()));
        }
    }
    let Some((_, binds, ca, globbed)) = best else { return vec![] };
    let (controller, action) = ca.split_once('#').unwrap_or((ca, ""));
    let mut out = Vec::new();
    // `ApiRouteSet`'s `format: :json` default; `/api/graphql` is routed
    // outside it
    if (api && raw != "/api/graphql") || controller == "rubric_assessment_imports" {
        let format = match (controller, action) {
            ("group_categories", "export" | "export_tags") => CSV_DEFAULT,
            _ => "json",
        };
        out.push(("format".to_string(), format.to_string()));
    }
    // the `take` routes' `:take => "1"` default comes first
    if ca == "quizzes/quizzes#show" && segs.get(4) == Some(&"take") {
        out.push(("take".into(), "1".into()));
    }
    // the files concern's `download`/`preview`/`inline` route defaults
    if ca == "files#show" {
        let default = match (method, segs.last().copied()) {
            ("GET", Some("download")) => Some("download"),
            ("GET", Some("preview")) => Some("preview"),
            ("POST", Some("inline_view")) => Some("inline"),
            _ => None,
        };
        if let Some(k) = default {
            out.push((k.into(), "1".into()));
        }
    }
    out.push(("controller".into(), controller.into()));
    out.push(("action".into(), action.into()));
    // Journey splits before decoding. A literal + in a path is not a space.
    out.extend(binds.into_iter().map(|(key, value)| (key, crate::activity::percent_decode(&value))));
    if let (false, false, Some(ext)) = (api, globbed, suffix) {
        out.push(("format".into(), ext.into()));
    }
    out
}
