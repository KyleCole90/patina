//! The Respondus SOAP endpoint (`gems/plugins/respondus_soap_endpoint`):
//! `RespondusSoapEndpoint::Middleware` answers `POST /api/respondus/soap`
//! before any controller runs, with soap4r's rpc/encoded envelopes and the
//! servant `RespondusAPIPort`.
//!
//! Rails' `make_call` loads the user (writes: the login registry, a failed
//! login count, the user's time zone, the token's `last_used_at`), then the
//! session, then runs the method. Here every read and every reason to fall
//! back comes first; the login writes come last, so a fallback never
//! follows a write. A QTI import (`do_import` past its checks) is decided
//! with the reads and written after the login holds.

mod context;
mod soap;

use std::collections::HashSet;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use canvas_core::yaml::Value as Yaml;
use canvas_db::assignment_versions::RowAttrs;
use canvas_db::auth_rows::{self as adb, AuthAccountRow, AuthPseudonymRow};
use canvas_db::respondus_rows as rdb;
use chrono::NaiveDateTime;

use self::context::{Loaded, SStr, SVal, Session};
use self::soap::{Arg, Call, Out, RStr};
use super::ported;
use crate::AppState;
use crate::api::Fallback;
use crate::api::raised::db_err;
use crate::routes::auth::crypto::verify_pseudonym_password;
use crate::routes::auth::{LoginError, audit_login_registry};

/// Rack hands the whole upload to soap4r; past this, Rails takes it.
const MAX_BODY: usize = 64 << 20;
const OAUTH_TOKEN_USERNAME: &str = "oauth_access_token";
const IDENTIFICATION: &str = "\nRespondus Generic Server API\nContract version: 1\nImplemented for: Canvas LMS";

/// `@user` on the process's one `RespondusAPIPort` servant: `load_user`
/// returns early for `identifyServer` without clearing it, so that call
/// sees the last user this process loaded.
static LAST_USER: Mutex<Option<i64>> = Mutex::new(None);

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/respondus/soap",
        ported(post(soap_endpoint).get(soap_endpoint).put(soap_endpoint).patch(soap_endpoint).delete(soap_endpoint)),
    )
}

pub(crate) async fn soap_endpoint(State(app): State<AppState>, req: Request) -> Response {
    // `Middleware#call`: with the plugin off the request goes on to Rails'
    // router, which has no route for it
    match plugin_enabled(app.db.default_pool()).await {
        Ok(true) => {}
        Ok(false) if crate::page::error_pages::is_xhr(req.headers()) => {
            let mut response = super::chrome::api_session_not_found(State(app), req).await;
            response.headers_mut().remove(axum::http::header::CACHE_CONTROL);
            response.extensions_mut().insert(crate::conditional::OutsideEtag);
            return response;
        }
        Ok(false) => return super::chrome::routing_not_found_route(State(app), req).await,
        Err(f) => {
            let (parts, body) = req.into_parts();
            return crate::proxy::forward_parts(&app, parts, body, f.0).await;
        }
    }
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "respondus body too large").await;
    };
    match serve(&app, &parts, &bytes).await {
        Ok(res) => res,
        Err(f) => crate::proxy::forward_parts(&app, parts, Body::from(bytes), f.0).await,
    }
}

/// `Middleware.plugin_enabled?`: `Canvas::Plugin.find(:respondus_soap_endpoint)
/// .settings[:enabled] == "true"`.
async fn plugin_enabled(pool: &canvas_db::PgPool) -> Result<bool, Fallback> {
    let row = canvas_db::settings::plugin_setting(pool, "respondus_soap_endpoint").await.map_err(db_err)?;
    let Some((Some(raw), disabled)) = row else { return Ok(false) };
    if disabled.unwrap_or(false) {
        return Ok(false);
    }
    let entries = match crate::api::raised::yaml(&raw)? {
        Yaml::Hash(e) => e.into_iter().filter(|(k, _)| matches!(k, Yaml::Symbol(s) if s == "enabled")).collect::<Vec<_>>(),
        Yaml::HashWithIndifferentAccess(e) => e
            .into_iter()
            .filter(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "enabled"))
            .collect(),
        _ => return Ok(false),
    };
    Ok(matches!(entries.last(), Some((_, Yaml::Str(v))) if v == "true"))
}

async fn soap_exception(
    app: &AppState,
    parts: &axum::http::request::Parts,
    body: &[u8],
    error: soap::Fault,
) -> Response {
    // ActionDispatch::ShowExceptions dispatches a GET outside the
    // session middleware. The request path survives in the error report.
    let mut dispatch = parts.clone();
    dispatch.extensions.insert(crate::api::error_report::OriginalRequestPath(parts.uri.path().into()));
    dispatch.method = Method::GET;
    dispatch.uri = parts.uri.query().and_then(|q| format!("/500?{q}").parse().ok())
        .unwrap_or_else(|| axum::http::Uri::from_static("/500"));
    let mut response = crate::page::error_pages::exception_page(
        app.clone(), dispatch, axum::body::Bytes::copy_from_slice(body),
        error.0, error.1, "", &[],
    ).await;
    response.headers_mut().remove(header::SET_COOKIE);
    response.extensions_mut().insert(crate::proxy::RoutingError);
    response
}

async fn serve(app: &AppState, parts: &axum::http::request::Parts, body: &[u8]) -> Result<Response, Fallback> {
    let (clock, root) = crate::ctx::middleware_root(app, &parts.headers).await?;
    let pool = app.db.default_pool();
    // `Soap4r::Middleware#handle`
    if parts.method != Method::POST {
        let mut res = StatusCode::METHOD_NOT_ALLOWED.into_response();
        let h = res.headers_mut();
        h.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
        h.insert(header::ALLOW, HeaderValue::from_static("POST"));
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        return Ok(res);
    }
    let ct = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let (charset, call) = match soap::request(ct, body) {
        Ok(request) => request,
        Err(error) => return Ok(soap_exception(app, parts, body, error).await),
    };
    if call.args.len() < 3 {
        // The wrapper has three required arguments before make_call's rescue.
        let msg = format!("wrong number of arguments (given {}, expected 3+)", call.args.len());
        return Ok(soap_exception(app, parts, body, soap::server_fault(&msg)).await);
    }
    let root_row = adb::find_account(pool, root.id).await.map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
    let api = Api { app, clock, remote_ip, root: root_row, now: clock.now_naive(), key: app.encryption_keys.current().as_str() };
    let result = match api.make_call(&call).await? {
        Reply::Values(result) => result,
        Reply::NotImplemented => {
            return Ok(soap_exception(app, parts, body, soap::server_fault("NotImplementedError")).await);
        }
    };
    let xml = soap::response(call.op, &result);
    let mut res = (StatusCode::OK, xml).into_response();
    let ctype = format!("text/xml; charset=\"{}\"", charset.unwrap_or_default());
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(&ctype).expect("validated XML charset"));
    Ok(res)
}

struct Api<'a> {
    app: &'a AppState,
    clock: crate::ctx::Clock,
    root: AuthAccountRow,
    remote_ip: Option<String>,
    now: NaiveDateTime,
    key: &'a str,
}

struct EnrollmentRefresh {
    enrollment: i64,
    user: i64,
    root: i64,
    state: String,
    start: Option<NaiveDateTime>,
    until: Option<NaiveDateTime>,
    restricted: bool,
    touch: bool,
    missing: bool,
}

/// How `load_user` ends, decided before anything is written.
enum Auth {
    /// `identifyServer`: the servant's stale `@user`.
    Skipped,
    /// `token.used!`, then this user.
    Token { token: rdb::SoapToken, user_id: i64, rehash_to: Option<String> },
    /// `PseudonymSession#valid?` with an attempted record: the login
    /// registry decides, after the password check.
    Password {
        ps: AuthPseudonymRow,
        pw_ok: bool,
        user_tz_unset: bool,
        register_user: bool,
        user_unavailable: bool,
        user_missing: bool,
        needs_persistence_token: bool,
        rehash: Option<(String, String)>,
        provider: Option<i64>,
        ldap: Option<super::auth::ldap_login::LdapLogin>,
    },
    /// Blank fields or no such login: no writes; delegated accounts ask
    /// for a token.
    Refused,
    /// `load_user_with_oauth` raises `BadAuthError`.
    TokenRefused { rehash: Option<(i64, String)> },
    /// `AccessToken.authenticate(nil)` raises (`Server failure`).
    Raised,
}

type Result_ = Vec<Option<Out>>;

enum Reply {
    Values(Result_),
    NotImplemented,
}

fn status(s: &str) -> Result_ {
    vec![Some(Out::Str(s.into()))]
}

/// `OtherError#errorStatus`: the status and a blank `serverStatus`.
fn other(s: &str) -> Result_ {
    vec![Some(Out::Str(s.into())), Some(Out::Str(String::new()))]
}

/// `do_import`'s folder name (`ATTACHMENT_FOLDER_NAME`).
const ATTACHMENT_FOLDER_NAME: &str = "imported qti files";

/// What `with_session` decided.
enum Step {
    NotImplemented,
    Done(Result_),
    /// A QTI import whose writes wait for the login's.
    Import(Box<PendingImport>),
}

/// `make_call`'s outcome before the login writes.
enum Outcome {
    NotImplemented,
    Done(Result_),
    Import(Box<PendingImport>, Session),
}

/// `do_import` before or past its checks.
enum Imported {
    Done(Done),
    Pending(Box<PendingImport>),
}

/// Upload bytes and precomputed attachment metadata for `do_import`.
struct ImportData {
    bytes: Vec<u8>,
    content_type: String,
    md5: String,
    namespace: String,
    root_attachment: Option<(i64, String)>,
    store: crate::file_store::LocalStore,
}

/// A QTI import past every check: what its writes need.
struct PendingImport {
    course: i64,
    root: i64,
    qdb: bool,
    item_type: SStr,
    replace_item: Option<i64>,
    quiz_has_subs: bool,
    quiz_before: Option<RowAttrs>,
    assignment: Option<(canvas_db::quizzes_store::QuizRow, super::assignments::NewAssignmentSave)>,
    data: Option<ImportData>,
    qti: super::migrations::MigrationPluginDef,
    root_settings: Option<String>,
}

/// Valid MIME types from `gems/canvas_mimetype_fu/lib/canvas_mimetype_fu/mime_types.yml`.
fn known_mimetype_fu_mimes() -> &'static HashSet<&'static str> {
    static MIMES: OnceLock<HashSet<&'static str>> = OnceLock::new();
    MIMES.get_or_init(|| {
        const YML: &str = include_str!("../../../../../gems/canvas_mimetype_fu/lib/canvas_mimetype_fu/mime_types.yml");
        let mut set = HashSet::new();
        for line in YML.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((_, rhs)) = trimmed.split_once(':') {
                let rhs = rhs.trim().trim_matches(|c| c == '\'' || c == '"');
                for mime in rhs.split(';') {
                    let mime = mime.trim();
                    if mime.contains('/') {
                        set.insert(mime);
                    }
                }
            }
        }
        set
    })
}

/// Fast-path `File.mime_type(StringIO)` for plain zip or short ASCII text.
fn sniff_mime_fast(data: &[u8]) -> Option<&'static str> {
    if let Some(rest) = data.strip_prefix(b"PK\x03\x04") {
        // libmagic names OOXML, ODF, EPUB and JAR zips by their first entry
        let name_len = u16::from_le_bytes([*rest.get(22)?, *rest.get(23)?]) as usize;
        let name = rest.get(26..26 + name_len)?;
        let special = [&b"mimetype"[..], b"[Content_Types].xml", b"META-INF/", b"_rels/", b"word/", b"xl/", b"ppt/"];
        return (!special.iter().any(|p| name.starts_with(p))).then_some("application/zip");
    }
    let prose = |b: &u8| b.is_ascii_alphanumeric() || b" .,!?'-".contains(b);
    (!data.is_empty() && data[0].is_ascii_alphabetic() && data.iter().all(prose)).then_some("text/plain")
}

/// `File.mime_type(StringIO)`: fast pure-Rust sniff, then `file --mime --brief --raw -- -`
/// filtered through `MimetypeFu::EXTENSIONS`, defaulting to `"unknown/unknown"`.
async fn sniff_mime(data: &[u8]) -> String {
    if let Some(m) = sniff_mime_fast(data) {
        return m.to_string();
    }
    let bytes = data.to_vec();
    let raw = tokio::task::spawn_blocking(move || {
        let mut child = Command::new("file")
            .args(["--mime", "--brief", "--raw", "--", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&bytes);
        }
        let out = child.wait_with_output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    })
    .await
    .ok()
    .flatten();
    let Some(raw) = raw else {
        return "unknown/unknown".into();
    };
    let mut mime = raw.trim();
    if let Some((_, after)) = mime.rsplit_once(": ") {
        mime = after.trim_start();
    } else if let Some((_, after)) = mime.rsplit_once(':') {
        mime = after.trim_start();
    }
    if let Some((before, _)) = mime.split_once(';') {
        mime = before;
    }
    if let Some((before, _)) = mime.split_once(',') {
        mime = before;
    }
    if known_mimetype_fu_mimes().contains(mime) {
        mime.to_string()
    } else {
        "unknown/unknown".into()
    }
}

/// `CanvasSlug.generate("pseudo", 15)`: `"pseudo_"` + 15 base36/alnum chars.
fn generate_persistence_token() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut buf = [0u8; 15];
    let _ = getrandom::fill(&mut buf);
    let mut out = String::with_capacity(22);
    out.push_str("pseudo_");
    for b in buf {
        out.push(CHARS[(b as usize) % CHARS.len()] as char);
    }
    out
}

/// A method's outcome before the session is dumped.
enum Done {
    Ok(Vec<Option<Out>>),
    Err(Result_),
}

fn arg_str(args: &[Arg], i: usize) -> Option<&RStr> {
    args.get(i).and_then(Option::as_ref)
}

fn arg_is(args: &[Arg], i: usize, s: &str) -> bool {
    arg_str(args, i).is_some_and(|a| a.is(s))
}

impl Api<'_> {
    fn pool(&self) -> &canvas_db::PgPool {
        self.app.db.default_pool()
    }

    /// `RespondusAPIPort#make_call`.
    async fn make_call(&self, call: &Call) -> Result<Reply, Fallback> {
        let (user_name, password, ctx_arg) = (arg_str(&call.args, 0), arg_str(&call.args, 1), arg_str(&call.args, 2));
        // `load_session`'s verify, read up front (it raises only after `load_user`)
        let loaded = match ctx_arg {
            Some(c) if !c.blank() => context::verify(c, self.key, self.now),
            _ => Loaded::Session(Session::default()),
        };
        let auth = self.authenticate(call.op.name, user_name, password).await?;
        let user = match &auth {
            Auth::Skipped => *LAST_USER.lock().unwrap_or_else(|e| e.into_inner()),
            Auth::Token { user_id, .. } => Some(*user_id),
            Auth::Password { ps, pw_ok: true, user_unavailable: false, user_missing: false, .. } => Some(ps.user_id),
            Auth::Password { .. } | Auth::Refused | Auth::TokenRefused { .. } | Auth::Raised => None,
        };
        // the method itself, as if the login holds; only reads
        let mut refreshes = Vec::new();
        let outcome = match (&auth, loaded) {
            (Auth::Raised, _) => None,
            (Auth::Password { pw_ok: false, .. } | Auth::Password { user_missing: true, .. } | Auth::Refused | Auth::TokenRefused { .. }, _) => None,
            (_, Loaded::BadData) => Some(Outcome::Done(status("Server failure"))),
            (_, Loaded::Invalid) => Some(Outcome::Done(status("Invalid context"))),
            (_, Loaded::Session(mut session)) => match self.with_session(call, user, &mut session, &mut refreshes).await {
                Ok(Step::NotImplemented) => Some(Outcome::NotImplemented),
                Ok(Step::Done(r)) => Some(Outcome::Done(r)),
                Ok(Step::Import(p)) => Some(Outcome::Import(p, session)),
                Err(f) => {
                    // Rails loads the user before it gets this far; the next
                    // IdentifyServer here must see that load too
                    if !matches!(auth, Auth::Skipped) && user.is_some() {
                        remember(user);
                    }
                    return Err(f);
                }
            },
        };
        // `load_user`'s writes, and whether the login held
        let held = match auth {
            Auth::Skipped => true,
            Auth::Raised => return Ok(Reply::Values(status("Server failure"))),
            Auth::TokenRefused { rehash } => {
                if let Some((tid, hash)) = rehash {
                    rdb::rehash_access_token(self.pool(), tid, &hash, self.now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
                return Ok(Reply::Values(status("Invalid credentials")));
            }
            Auth::Token { token, user_id, rehash_to } => {
                if let Some(hash) = rehash_to {
                    rdb::rehash_access_token(self.pool(), token.id, &hash, self.now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
                let t = canvas_db::access_tokens::AccessToken {
                    id: token.id,
                    developer_key_id: 0,
                    user_id: Some(user_id),
                    real_user_id: None,
                    workflow_state: token.workflow_state.clone(),
                    expires_at: token.expires_at,
                    permanent_expires_at: token.permanent_expires_at,
                    last_used_at: token.last_used_at,
                    scopes: None,
                };
                // write-safety: the answer below is computed; nothing falls back after this
                canvas_db::access_tokens::touch(self.pool(), &t, self.now).await.map_err(Fallback::after_write)?;
                remember(Some(user_id));
                true
            }
            Auth::Password {
                ps,
                pw_ok,
                user_tz_unset,
                register_user,
                user_unavailable,
                user_missing,
                needs_persistence_token,
                rehash,
                provider,
                ldap,
            } => {
                // Authlogic's password migration saves the pseudonym
                // through its successful login callbacks, rotating tokens.
                if let Some((hash, salt)) = &rehash {
                    let token = crate::routes::auth::crypto::authlogic_hex_token();
                    adb::record_pseudonym_successful_login(
                        self.pool(), &ps, self.remote_ip.as_deref(), Some(&token), Some((hash, salt)), self.now,
                    ).await.map_err(Fallback::after_write)?;
                }
                if rehash.is_some() || provider.is_some() {
                    let perishable = rehash.as_ref().map(|_| crate::routes::auth::crypto::friendly_token(20));
                    rdb::save_validated_credentials(
                        self.pool(), ps.id, provider, perishable.as_deref(), self.now,
                    ).await.map_err(Fallback::after_write)?;
                }
                let error: Option<LoginError> =
                    audit_login_registry(self.pool(), self.app.test_mode, &ps, Some(&self.root), pw_ok, self.now).await;
                if !pw_ok {
                    adb::increment_pseudonym_failed_login(self.pool(), ps.id, self.now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
                let held = pw_ok && error.is_none();
                if held {
                    if needs_persistence_token && rehash.is_none() {
                        let tok = generate_persistence_token();
                        rdb::set_pseudonym_persistence_token(self.pool(), ps.id, &tok, self.now)
                            .await
                            .map_err(Fallback::after_write)?;
                    }
                    if user_missing {
                        return Ok(Reply::Values(status("Server failure")));
                    }
                    if user_unavailable {
                        remember(None);
                    } else {
                        if let Some(login) = ldap {
                            super::auth::ldap_login::add_ldap_channel_at(self.pool(), self.now, &ps, &login.entry)
                                .await.map_err(Fallback::after_write)?;
                        }
                        // `login_assertions_for_user`: register and/or set time zone
                        if register_user || user_tz_unset {
                            let new_state = register_user.then_some("registered");
                            let tz = user_tz_unset.then(|| self.root.default_time_zone.as_deref().unwrap_or("UTC"));
                            adb::register_user_and_set_tz(self.pool(), ps.user_id, new_state, tz, self.now)
                                .await
                                .map_err(Fallback::after_write)?;
                            if register_user {
                                rdb::ensure_user_account_association_with_root(
                                    self.pool(),
                                    ps.user_id,
                                    ps.account_id,
                                    self.root.id,
                                    self.now,
                                )
                                .await
                                .map_err(Fallback::after_write)?;
                                let shard = canvas_db::default_shard_id(self.pool())
                                    .await
                                    .map_err(Fallback::after_write)?;
                                let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                                    canvas_jobs::ruby::PerformableMethod::on_record("User", ps.user_id, "update_root_account_ids")
                                        .sender(canvas_jobs::ruby::Sender::SelfObject),
                                );
                                let opts = canvas_jobs::ruby::RubyOptions {
                                    shard_id: canvas_jobs::ruby::shard_id_from_default(shard),
                                    max_attempts: 5,
                                    ..canvas_jobs::ruby::RubyOptions::default()
                                };
                                let mut conn = self.pool().acquire().await.map_err(Fallback::after_write)?;
                                canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, self.now)
                                    .await
                                    .map_err(Fallback::after_write)?;
                            }
                        }
                        remember(Some(ps.user_id));
                    }
                }
                held
            }
            Auth::Refused => false,
        };
        if !held {
            return Ok(Reply::Values(status(if self.delegated().await.map_err(Fallback::after_write)? {
                "Access token required"
            } else {
                "Invalid credentials"
            })));
        }
        if !refreshes.is_empty() {
            let mut tx = self.pool().begin().await.map_err(Fallback::after_write)?;
            for r in refreshes {
                use canvas_db::enrollments_store as es;
                if r.missing {
                    // Enrollment#enrollment_state first creates the empty cache
                    // row. The subsequent ensure_current_state increments its lock.
                    es::upsert_enrollment_state(&mut tx, r.enrollment, r.root, &r.state, r.start, r.until,
                                                r.restricted, self.now).await.map_err(Fallback::after_write)?;
                }
                canvas_db::courses_rows::save_recalculated_enrollment_state(
                    &mut tx, r.enrollment, &r.state, r.start, r.until, r.restricted, true, self.now,
                ).await.map_err(Fallback::after_write)?;
                if r.touch {
                    es::touch_user(&mut tx, r.user, self.now).await.map_err(Fallback::after_write)?;
                }
            }
            tx.commit().await.map_err(Fallback::after_write)?;
        }
        match outcome.ok_or(Fallback::AFTER_WRITE)? {
            Outcome::NotImplemented => Ok(Reply::NotImplemented),
            Outcome::Done(r) => Ok(Reply::Values(r)),
            Outcome::Import(p, mut session) => {
                let done = self.write_import(user, p, &mut session).await.map_err(Fallback::after_write)?;
                Ok(Reply::Values(self.finish(done, &session)))
            }
        }
    }

    /// `load_user`, minus its writes.
    async fn authenticate(&self, method: &str, user_name: Option<&RStr>, password: Option<&RStr>) -> Result<Auth, Fallback> {
        if method == "IdentifyServer" {
            return Ok(Auth::Skipped);
        }
        let pool = self.pool();
        if user_name.is_some_and(|u| u.is(OAUTH_TOKEN_USERNAME)) {
            let Some(password) = password else { return Ok(Auth::Raised) };
            return self.token_auth(password).await;
        }
        // `validate_by_password__blank_fields`
        let (Some(user_name), Some(password)) = (user_name.filter(|u| !u.blank()), password.filter(|p| !p.blank())) else {
            return Ok(Auth::Refused);
        };
        let Some(login) = user_name.text() else {
            return Ok(Auth::Raised);
        };
        // Base64Binary allows invalid UTF-8. It cannot match a Canvas
        // password, but is still a failed attempt for this pseudonym.
        let plain = password.text().unwrap_or_default();
        // `by_unique_id`'s `Pseudonym.normalize`; a prohibited codepoint raises
        let Ok(normalized) = crate::routes::auth::crypto::normalize_unique_id(login) else {
            return Ok(Auth::Raised);
        };
        let Some(ps) = adb::find_pseudonym_for_canvas_login(pool, self.root.id, &normalized).await.map_err(db_err)? else {
            return Ok(Auth::Refused);
        };
        // `valid_arbitrary_credentials?`: LDAP binds first
        let ldap = super::auth::ldap_login::pseudonym_ldap_bind_at(
            self.app, self.clock, self.root.id, &ps, plain,
        ).await?;
        let canvas_ap = adb::find_active_auth_provider_by_type(pool, ps.account_id, "canvas").await.map_err(db_err)?;
        let passwordable = match ps.authentication_provider_type.as_deref() {
            Some("canvas") => true,
            None => canvas_ap.is_some(),
            _ => false,
        };
        let (matched, needs_rehash) = if ldap.is_some() {
            (true, false)
        } else if passwordable {
            verify_pseudonym_password(
                &ps.crypted_password,
                &ps.password_salt,
                ps.sis_ssha.as_deref(),
                ps.password_auto_generated.unwrap_or(false),
                plain,
            )
        } else {
            (false, false)
        };
        if !matched {
            return Ok(Auth::Password {
                ps,
                pw_ok: false,
                user_tz_unset: false,
                register_user: false,
                user_unavailable: false,
                user_missing: false,
                needs_persistence_token: false,
                provider: None,
                ldap: None,
                rehash: None,
            });
        }
        let rehash = needs_rehash.then(|| {
            use crate::routes::auth::crypto::{friendly_token, scrypt_encrypt};
            let salt = friendly_token(20);
            (scrypt_encrypt(plain, &salt), salt)
        });
        let mut provider = None;
        let inferred = ldap.as_ref().map(|login| &login.provider).or(canvas_ap.as_ref());
        if ps.authentication_provider_id.is_none() && let Some(ap) = inferred {
            let env = canvas_flags::Env {
                pool, registry: &self.app.flags,
                site_admin_id: Some(crate::site_admin::id_at(self.app, self.now).await?),
                domain_root_account_id: Some(self.root.id), local: self.app.test_mode,
            };
            let account = canvas_db::feature_flags::ContextRef::Account(ps.account_id);
            if let Some(target) = canvas_flags::Target::load(&env, account).await?
                && env.feature_enabled(&target, "persist_inferred_authentication_providers").await?
            {
                provider = Some(ap.id);
            }
        }
        // `login_assertions_for_user`
        let needs_persistence_token = ps.persistence_token.is_empty();
        let Some((state, tz)) = rdb::user_state(pool, ps.user_id).await.map_err(db_err)? else {
            return Ok(Auth::Password {
                ps,
                pw_ok: true,
                user_tz_unset: false,
                register_user: false,
                user_unavailable: false,
                user_missing: true,
                rehash,
                provider,
                ldap,
                needs_persistence_token,
            });
        };
        let user_unavailable = state == "deleted";
        let register_user = !user_unavailable && state != "registered";
        let user_tz_unset = !user_unavailable && tz.is_none();
        Ok(Auth::Password {
            ps,
            pw_ok: true,
            user_tz_unset,
            register_user,
            user_unavailable,
            user_missing: false,
            rehash,
            provider,
            ldap,
            needs_persistence_token,
        })
    }

    /// `AccessToken.authenticate(token)` and `token.try(:user)`.
    async fn token_auth(&self, token: &RStr) -> Result<Auth, Fallback> {
        let hashes: Vec<String> = self.app.encryption_keys.iter()
            .map(|k| canvas_core::token::hashed_bytes(&token.bytes, k)).collect();
        let Some(t) = rdb::token_by_crypted(self.pool(), &hashes).await.map_err(db_err)? else {
            return Ok(Auth::TokenRefused { rehash: None });
        };
        let rehash_to = (t.crypted_token.as_deref() != Some(hashes[0].as_str())).then(|| hashes[0].clone());
        let now = self.now;
        let test_cluster_blocked = if t.key_test_cluster_only.unwrap_or(false) {
            canvas_db::settings::get(self.pool(), "dev_key_test_cluster_checks_enabled")
                .await
                .map_err(db_err)?
                .is_some_and(|v| !v.trim().is_empty())
        } else {
            false
        };
        // `AccessToken#usable?`
        let usable = !test_cluster_blocked
            && !t.permanent_expires_at.is_some_and(|x| x < now)
            && t.workflow_state != "pending"
            && t.key_workflow_state.as_deref() == Some("active")
            && !(t.key_auto_expire_tokens.unwrap_or(false) && t.expires_at.is_some_and(|x| x < now));
        let Some(user_id) = t.user_id.filter(|_| usable) else {
            return Ok(Auth::TokenRefused { rehash: rehash_to.map(|h| (t.id, h)) });
        };
        if rdb::user_state(self.pool(), user_id).await.map_err(db_err)?.is_none() {
            return Ok(Auth::TokenRefused { rehash: rehash_to.map(|h| (t.id, h)) });
        }
        Ok(Auth::Token { token: t, user_id, rehash_to })
    }

    /// `Account#delegated_authentication?`.
    async fn delegated(&self) -> Result<bool, canvas_db::Error> {
        Ok(matches!(
            rdb::first_active_auth_type(self.pool(), self.root.id).await?.as_deref(),
            Some(
                "apple" | "cas" | "clever" | "facebook" | "github" | "google" | "linkedin" | "microsoft"
                    | "openid_connect" | "saml" | "saml_idp_discovery" | "oauth" | "oauth2"
            )
        ))
    }

    /// `load_session`'s user check, the method, and `dump_session`.
    async fn with_session(&self, call: &Call, user: Option<i64>, session: &mut Session, refreshes: &mut Vec<EnrollmentRefresh>) -> Result<Step, Fallback> {
        if let Some(uid) = user {
            match session.get("user_id") {
                Some(v) if v.truthy() => {
                    if *v != SVal::Int(uid) {
                        return Ok(Step::Done(status("Invalid context")));
                    }
                }
                _ => session.set("user_id", SVal::Int(uid)),
            }
        }
        let args = &call.args;
        if args.len() != call.op.arity {
            // `send(:"_#{method}", ...)` raises ArgumentError
            return Ok(Step::Done(status("Server failure")));
        }
        let done = match call.op.name {
            "IdentifyServer" => Done::Ok(vec![Some(Out::Str(IDENTIFICATION.into()))]),
            "ValidateAuth" => Done::Ok(vec![]),
            "GetServerItems" => match self.server_items(user, session, arg_str(args, 3), refreshes).await? {
                Ok(list) => Done::Ok(vec![Some(Out::List(list))]),
                Err(e) => Done::Err(e),
            },
            "SelectServerItem" => self.select(user, session, args, refreshes).await?,
            "PublishServerItem" => match self.import(session, None, args, 5).await? {
                Imported::Done(d) => d,
                Imported::Pending(p) => return Ok(Step::Import(p)),
            },
            "ReplaceServerItem" => {
                let ty = arg_str(args, 3);
                match self.scope(session, ty).await? {
                    Err(e) => Done::Err(e),
                    Ok(None) => Done::Err(status("Server failure")),
                    Ok(Some(items)) => {
                        let id = arg_str(args, 4).and_then(|a| a.text()).and_then(cast_id);
                        if !id.is_some_and(|id| items.iter().any(|(i, _)| *i == id)) {
                            Done::Err(status("Item cannot be replaced"))
                        } else {
                            match self.import(session, id, args, 5).await? {
                                Imported::Done(d) => d,
                                Imported::Pending(p) => return Ok(Step::Import(p)),
                            }
                        }
                    }
                }
            }
            // `raise NotImplementedError` is a ScriptError: soap4r answers a fault
            _ => return Ok(Step::NotImplemented),
        };
        Ok(Step::Done(self.finish(done, session)))
    }

    /// The method's answer, with the session dumped into a new context.
    fn finish(&self, done: Done, session: &Session) -> Result_ {
        match done {
            Done::Err(e) => e,
            Done::Ok(rest) => {
                let mut out = vec![
                    Some(Out::Str("Success".into())),
                    Some(Out::Str(String::new())),
                    Some(Out::Str(context::generate(session, self.key))),
                ];
                out.extend(rest);
                out
            }
        }
    }

    /// `getServerItems`: the list, or the error it raises.
    async fn server_items(
        &self,
        user: Option<i64>,
        session: &Session,
        item_type: Option<&RStr>,
        refreshes: &mut Vec<EnrollmentRefresh>,
    ) -> Result<Result<Vec<(Option<String>, String)>, Result_>, Fallback> {
        let selection = match selection_state(session) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        let ty = item_type.and_then(|t| t.text()).unwrap_or("\u{1}none");
        let list: Vec<(Option<String>, String)> = match ty {
            "discovery" => DISCOVERY.iter().map(|(n, v)| (Some((*n).to_string()), (*v).to_string())).collect(),
            "course" => {
                if !selection.is_empty() {
                    return Ok(Err(other("Item type incompatible with selection state")));
                }
                let Some(uid) = user else {
                    return Ok(Err(status("Server failure")));
                };
                self.admin_courses(uid, refreshes).await?
            }
            "quiz" | "qdb" => match self.scope(session, item_type).await? {
                Err(e) => return Ok(Err(e)),
                Ok(items) => items.unwrap_or_default().into_iter().map(|(id, t)| (t, id.to_string())).collect(),
            },
            _ => return Ok(Err(other("Invalid item type"))),
        };
        if list.is_empty() && !matches!(ty, "quiz" | "qdb") {
            return Ok(Err(other("No items found")));
        }
        Ok(Ok(list))
    }

    /// `@user.cached_currentish_enrollments(preload_courses: true)
    /// .select(&:participating_admin?).map(&:course).uniq`.
    async fn admin_courses(&self, user_id: i64, refreshes: &mut Vec<EnrollmentRefresh>) -> Result<Vec<(Option<String>, String)>, Fallback> {
        let pool = self.pool();
        let mut enrollments = rdb::currentish_enrollments(pool, user_id).await.map_err(db_err)?;
        enrollments.extend(rdb::temporary_invitations(pool, user_id).await.map_err(db_err)?);
        let admin: Vec<&rdb::CurrentishEnrollment> = enrollments
            .iter()
            .filter(|e| matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"))
            .collect();
        let ids: Vec<i64> = admin.iter().map(|e| e.id).collect();
        let states = rdb::enrollment_states(pool, &ids).await.map_err(db_err)?;
        let mut course_ids: Vec<i64> = Vec::new();
        for e in admin {
            // `state_based_on_date`: workflow states outside these are themselves
            if !matches!(e.workflow_state.as_str(), "invited" | "active" | "completed") {
                continue;
            }
            let cached = states.iter().find(|s| s.enrollment_id == e.id);
            let stale = cached.is_none_or(|s| !s.state_is_current || s.state_valid_until.is_some_and(|t| t < self.now));
            let active = if stale || cached.is_none_or(|s| !s.access_is_current) {
                use canvas_db::enrollments_store as es;
                let course = es::course_by_id(pool, e.course_id).await.map_err(db_err)?.ok_or(Fallback::NOT_FOUND)?;
                let (state, start, until) = if let Some(s) = cached.filter(|_| !stale) {
                    (s.state.clone().unwrap_or_default(), s.state_started_at, s.state_valid_until)
                } else {
                    let sec = es::section_by_id(pool, e.course_section_id).await.map_err(db_err)?.ok_or(Fallback::NOT_FOUND)?;
                    let term = es::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await.map_err(db_err)?;
                    let overrides = es::term_overrides(pool, &[course.enrollment_term_id]).await.map_err(db_err)?;
                    crate::routes::enrollments::compute_enrollment_state(
                        &e.workflow_state, &e.kind, e.start_at, e.end_at, &course, &sec, term.as_ref(), &overrides, self.now,
                    )
                };
                // Only Student and Observer enrollments are view-restrictable.
                let restricted = cached.is_some_and(|s| s.access_is_current && s.restricted_access);
                let active = !restricted && state == "active";
                let touch = cached.and_then(|s| s.state.as_deref()) != Some(state.as_str());
                refreshes.push(EnrollmentRefresh {
                    enrollment: e.id, user: e.user_id, root: course.root_account_id, state, start, until,
                    restricted, touch, missing: cached.is_none(),
                });
                active
            } else {
                cached.is_some_and(|s| !s.restricted_access && s.state.as_deref() == Some("active"))
            };
            if active && !course_ids.contains(&e.course_id) {
                course_ids.push(e.course_id);
            }
        }
        let names = rdb::course_names(pool, &course_ids).await.map_err(db_err)?;
        Ok(course_ids
            .into_iter()
            .map(|id| (names.iter().find(|(i, _)| *i == id).and_then(|(_, n)| n.clone()), id.to_string()))
            .collect())
    }

    /// `get_scope`: the selected course's active quizzes or banks; `None`
    /// for another item type (Rails then calls a method on nil).
    #[allow(clippy::type_complexity)]
    async fn scope(&self, session: &Session, item_type: Option<&RStr>) -> Result<Result<Option<Vec<(i64, Option<String>)>>, Result_>, Fallback> {
        let selection = match selection_state(session) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        let incompatible = || other("Item type incompatible with selection state");
        if selection.len() != 1 {
            return Ok(Err(incompatible()));
        }
        let Some((course_id, _)) = self.selected_course(&selection[0]).await? else { return Ok(Err(incompatible())) };
        let pool = self.pool();
        Ok(Ok(match item_type.and_then(|t| t.text()) {
            Some("quiz") => Some(rdb::active_quizzes(pool, course_id).await.map_err(db_err)?),
            Some("qdb") => Some(rdb::active_banks(pool, course_id).await.map_err(db_err)?),
            _ => None,
        }))
    }

    /// `Course.where(id: selection_state.first).first` -> `(course_id, root_account_id)`.
    async fn selected_course(&self, id: &SVal) -> Result<Option<(i64, i64)>, Fallback> {
        let id = match id {
            SVal::Str(s) => std::str::from_utf8(&s.bytes).ok().and_then(cast_id),
            SVal::Int(n) => Some(*n),
            SVal::Bool(b) => Some(i64::from(*b)),
            SVal::Nil | SVal::Array(_) => None,
        };
        let Some(id) = id else { return Ok(None) };
        rdb::course_id_and_root(self.pool(), id).await.map_err(db_err)
    }

    /// `selectServerItem`.
    async fn select(&self, user: Option<i64>, session: &mut Session, args: &[Arg], refreshes: &mut Vec<EnrollmentRefresh>) -> Result<Done, Fallback> {
        // `session["selection_state"] ||= []`, then `clear` when asked
        let clear = arg_is(args, 5, "true");
        match session.get_mut("selection_state") {
            Some(SVal::Array(items)) => {
                if clear {
                    items.clear();
                }
            }
            Some(SVal::Str(s)) => {
                if clear {
                    s.bytes.clear();
                }
                if arg_is(args, 3, "none") {
                    return Ok(Done::Ok(vec![]));
                }
                return Ok(Done::Err(status("Server failure")));
            }
            Some(v) if v.truthy() => {
                if clear {
                    return Ok(Done::Err(status("Server failure")));
                }
                if arg_is(args, 3, "none") {
                    return Ok(Done::Ok(vec![]));
                }
                return Ok(Done::Err(status("Server failure")));
            }
            _ => session.set("selection_state", SVal::Array(vec![])),
        }
        if arg_is(args, 3, "none") {
            return Ok(Done::Ok(vec![]));
        }
        let list = match self.server_items(user, session, arg_str(args, 3), refreshes).await? {
            Ok(list) => list,
            Err(e) => return Ok(Done::Err(e)),
        };
        if !(arg_is(args, 3, "course") || arg_is(args, 3, "content")) {
            return Ok(Done::Err(other("Invalid item type")));
        }
        let Some(item_id) = arg_str(args, 4).filter(|id| list.iter().any(|(_, v)| id.bytes == v.as_bytes())) else {
            return Ok(Done::Err(other("Invalid item identifier")));
        };
        if let Some(SVal::Array(items)) = session.get_mut("selection_state") {
            items.push(SVal::Str(SStr::of(item_id)));
        }
        Ok(Done::Ok(vec![]))
    }

    /// `do_import`'s checks and `poll_for_completion`. An import past the
    /// checks comes back as [`Imported::Pending`], every reason to fall back
    /// already decided, for [`Api::write_import`].
    async fn import(&self, session: &Session, item: Option<i64>, args: &[Arg], upload_at: usize) -> Result<Imported, Fallback> {
        let file_data = arg_str(args, upload_at + 2);
        let pending = session.get("pending_migration_id").filter(|v| v.truthy());
        if file_data.is_some_and(|d| d.bytes == b"\0") && let Some(pending) = pending {
            return Ok(Imported::Done(self.poll(session, pending).await?));
        }
        if !(arg_is(args, 3, "quiz") || arg_is(args, 3, "qdb")) {
            return Ok(Imported::Done(Done::Err(other("Invalid item type"))));
        }
        if !arg_is(args, upload_at, "zipPackage") {
            return Ok(Imported::Done(Done::Err(other("Invalid upload type"))));
        }
        let selection = match selection_state(session) {
            Ok(s) => s,
            Err(e) => return Ok(Imported::Done(Done::Err(e))),
        };
        let course_info = match selection.first() {
            Some(id) => self.selected_course(id).await?,
            None => None,
        };
        let Some((course, root)) = course_info else {
            return Ok(Imported::Done(Done::Err(other("Item type incompatible with selection state"))));
        };
        let pool = self.pool();
        let qdb = arg_is(args, 3, "qdb");
        let mut assignment = None;
        let (quiz_has_subs, quiz_before) = match (item, qdb) {
            (Some(qid), false) => {
                let has_subs = rdb::quiz_has_student_submissions(pool, qid).await.map_err(db_err)?;
                let before = if has_subs {
                    None
                } else {
                    if let Some(quiz) = canvas_db::quizzes_store::find_quiz_by_id(pool, qid).await.map_err(db_err)?
                        && quiz.assignment_id.is_none() && quiz.is_graded() && !quiz.is_deleted()
                    {
                        // Quiz#build_assignment runs before saving the cleared quiz.
                        let save = super::assignments::NewAssignmentSave::plan_for(
                            self.app, course, "respondus assignment late policy", async {
                                let site = crate::site_admin::id_at(self.app, self.now).await?;
                                let env = canvas_flags::Env {
                                    pool, registry: &self.app.flags, site_admin_id: Some(site),
                                    domain_root_account_id: Some(self.root.id), local: self.app.test_mode,
                                };
                                let account = canvas_db::feature_flags::ContextRef::Account(site);
                                let Some(target) = canvas_flags::Target::load(&env, account).await? else {
                                    return Ok(false);
                                };
                                Ok(env.feature_enabled(&target, "deprioritize_section_overrides_for_nonactive_enrollments").await?)
                            },
                        ).await?;
                        assignment = Some((quiz, save));
                    }
                    Some(canvas_db::quiz_versions::snapshot(pool, qid).await.map_err(db_err)?)
                };
                (has_subs, before)
            }
            _ => (false, None),
        };
        let qti = super::migrations::find_migration_plugin("qti_converter").expect("qti_converter migration plugin is built-in");
        let root_settings = canvas_db::migrations_rows::account_by_id(pool, root).await.map_err(db_err)?.and_then(|a| a.settings);
        let item_type = arg_str(args, 3).map(SStr::of).expect("checked quiz or qdb above");
        let data = if let Some(d) = file_data.filter(|d| !d.bytes.is_empty()) {
            let content_type = sniff_mime(&d.bytes).await;
            let namespace = format!("account_{root}");
            let md5 = crate::file_store::md5_hex(&d.bytes);
            let store = crate::file_store::LocalStore::from_env(self.app.test_mode)?;
            let mut root_attachment = None;
            for (id, filename) in canvas_db::discussions_uploads::md5_root_candidates(pool, &md5, &namespace, &content_type)
                .await
                .map_err(db_err)?
            {
                if store.exists(id, &filename) {
                    root_attachment = Some((id, filename));
                    break;
                }
            }
            Some(ImportData {
                bytes: d.bytes.clone(),
                content_type,
                md5,
                namespace,
                root_attachment,
                store,
            })
        } else {
            None
        };
        Ok(Imported::Pending(Box::new(PendingImport {
            course,
            root,
            qdb,
            item_type,
            replace_item: item,
            quiz_has_subs,
            quiz_before,
            assignment,
            data,
            qti,
            root_settings,
        })))
    }

    /// The rest of `do_import`, after `load_user`'s writes: the hidden
    /// folder, optional `clear_for_replacement`, the migration and its upload,
    /// `export_content`, then `poll_for_completion`. Every error here is past a write.
    async fn write_import(&self, user: Option<i64>, p: Box<PendingImport>, session: &mut Session) -> Result<Done, Fallback> {
        use canvas_core::yaml::RubyValue as R;
        let pool = self.pool();
        let now = self.now;
        let s = |k: &str| R::Str(k.into());
        // `Folder.assert_path(ATTACHMENT_FOLDER_NAME, course) { |f| f.hidden = true }`
        canvas_db::files_store::assert_folder_path_hidden(pool, "Course", p.course, p.root, ATTACHMENT_FOLDER_NAME, true, now)
            .await
            .map_err(db_err)?;
        let mut settings = vec![
            (s("migration_type"), s("qti_converter")),
            (s("apply_respondus_settings_file"), R::Bool(!p.qdb)),
            (s("skip_import_notification"), R::Bool(true)),
            (s("files_import_allow_rename"), R::Bool(true)),
            (s("files_import_root_path"), s(ATTACHMENT_FOLDER_NAME)),
            (s("flavor"), s("respondus")),
        ];
        if let Some(item_id) = p.replace_item {
            if p.qdb {
                rdb::clear_bank_for_replacement(pool, item_id, now).await.map_err(db_err)?;
            } else {
                if p.quiz_has_subs {
                    return Ok(Done::Err(status("Item cannot be replaced")));
                }
                let before = p.quiz_before.as_ref().expect("quiz snapshot taken for replacement");
                if let Some((quiz, save)) = &p.assignment {
                    use canvas_db::quizzes_store as db;
                    let group = match quiz.assignment_group_id {
                        Some(id) => id,
                        None => db::ensure_default_assignment_group_id(pool, p.course, p.root).await.map_err(db_err)?,
                    };
                    let aid = db::insert_quiz_linked_assignment(
                        pool, p.course, p.root, group, quiz.title.as_deref().unwrap_or_default(),
                        quiz.description.as_deref(), quiz.due_at, quiz.lock_at, quiz.unlock_at, quiz.points_possible,
                        if quiz.is_published() { "published" } else { "unpublished" },
                        quiz.only_visible_to_overrides, None, now,
                    ).await.map_err(db_err)?;
                    db::set_quiz_assignment(pool, quiz.id, aid, group).await.map_err(db_err)?;
                    super::quizzes::common::finish_assignment_link(pool, p.course, quiz.id, Some(aid), now)
                        .await.map_err(Fallback::after_write)?;
                    save.after_create_for(self.app, p.course, p.root, aid, None, "rust:respondus#replace", now)
                        .await.map_err(Fallback::after_write)?;
                }
                rdb::clear_quiz_for_replacement(pool, item_id, before, now, self.app.test_mode)
                    .await
                    .map_err(db_err)?;
                settings.push((s("quiz_id_to_update"), R::Int(item_id)));
            }
        }
        if p.qdb {
            // `migration_ids_to_import=`: HWIA converts the nested hashes
            let copy = R::HashWithIndifferentAccess(vec![
                (s("all_quizzes"), R::Bool(false)),
                (s("all_assessment_question_banks"), R::Bool(true)),
            ]);
            settings.push((s("migration_ids_to_import"), R::HashWithIndifferentAccess(vec![(s("copy"), copy)])));
        }
        let yaml = super::migrations::encode_hwia(settings);
        let cm_id = rdb::insert_import_migration(pool, p.course, user, &yaml, p.root, now).await.map_err(db_err)?;
        let Some(d) = p.data else {
            // `StringIO.new(nil)` raises TypeError after the folder and migration were saved
            return Ok(Done::Err(status("Server failure")));
        };
        let uuid = crate::file_store::generate_uuid();
        let filename = d.root_attachment.as_ref().map_or("qti_import.zip", |(_, f)| f.as_str());
        let att = rdb::insert_import_attachment(
            pool,
            &rdb::ImportAttachment {
                migration_id: cm_id,
                size: d.bytes.len() as i64,
                content_type: &d.content_type,
                filename,
                uuid: &uuid,
                namespace: &d.namespace,
                md5: &d.md5,
                root_attachment_id: d.root_attachment.as_ref().map(|(id, _)| *id),
                root_account_id: p.root,
                now,
            },
        )
        .await
        .map_err(db_err)?;
        if d.root_attachment.is_none() {
            d.store.write(att, "qti_import.zip", &d.bytes).map_err(Fallback::after_write)?;
            if d.content_type.contains("text") {
                let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
                let mut conn = pool.acquire().await.map_err(db_err)?;
                crate::file_store::enqueue_infer_encoding(&mut conn, att, shard, now).await?;
            }
        }
        rdb::set_migration_attachment(pool, cm_id, att, now).await.map_err(db_err)?;
        let mut cm = canvas_db::migrations_rows::find_content_migration(pool, "Course", p.course, cm_id)
            .await
            .map_err(db_err)?
            .ok_or_else(|| Fallback::after_write("respondus QTI import migration row"))?;
        // `migration_type` reads the settings when the column is NULL
        cm.migration_type = Some("qti_converter".into());
        super::migrations::queue_content_migration_at(pool, now, &mut cm, p.qti, p.root_settings.as_deref()).await?;
        session.set("pending_migration_id", SVal::Int(cm_id));
        session.set("pending_migration_itemType", SVal::Str(p.item_type));
        self.poll(session, &SVal::Int(cm_id)).await
    }

    /// `poll_for_completion`.
    async fn poll(&self, session: &Session, pending: &SVal) -> Result<Done, Fallback> {
        let id = match pending {
            SVal::Int(id) => Some(*id),
            SVal::Str(s) => std::str::from_utf8(&s.bytes).ok().and_then(cast_id),
            _ => None,
        };
        let Some(id) = id else {
            return Ok(Done::Err(status("Server failure")));
        };
        let Some((state, settings)) = rdb::content_migration(self.pool(), id).await.map_err(db_err)? else {
            // `ContentMigration.find` raises RecordNotFound
            return Ok(Done::Err(status("Server failure")));
        };
        if !matches!(state.as_str(), "imported" | "failed" | "pre_process_error") {
            return Ok(Done::Ok(vec![Some(Out::Str("pending".into()))]));
        }
        let asset_type = match session.get("pending_migration_itemType") {
            Some(SVal::Str(s)) if s.bytes == b"quiz" => Some("Quizzes::Quiz"),
            Some(SVal::Str(s)) if s.bytes == b"qdb" => Some("AssessmentQuestionBank"),
            _ => None,
        };
        let item = match (asset_type, settings) {
            (Some(ty), Some(raw)) => match imported_asset(&raw, ty) {
                Ok(value) => value,
                Err(()) => return Ok(Done::Err(status("Server failure"))),
            },
            _ => None,
        };
        Ok(match item {
            Some(out) => Done::Ok(vec![Some(out)]),
            None => Done::Err(other("Invalid file data")),
        })
    }
}

fn remember(user: Option<i64>) {
    *LAST_USER.lock().unwrap_or_else(|e| e.into_inner()) = user;
}

/// `session["selection_state"] || []`.
fn selection_state(session: &Session) -> Result<Vec<SVal>, Result_> {
    match session.get("selection_state") {
        Some(SVal::Array(items)) => Ok(items.clone()),
        Some(v) if v.truthy() => Err(status("Server failure")),
        _ => Ok(vec![]),
    }
}

/// ActiveModel's integer cast of an id string: leading digits, else nil.
fn cast_id(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    let n: i64 = digits[..end].parse().ok()?;
    Some(if neg { -n } else { n })
}

/// `migration_settings[:imported_assets].fetch(asset_type, nil)`.
fn imported_asset(raw: &str, asset_type: &str) -> Result<Option<Out>, ()> {
    // `[:imported_assets]`: a plain Hash matches the symbol only
    let (entries, indifferent) = match crate::api::raised::yaml(raw).map_err(|_| ())? {
        Yaml::Hash(e) => (e, false),
        Yaml::HashWithIndifferentAccess(e) => (e, true),
        Yaml::Nil => return Ok(None),
        _ => return Err(()),
    };
    let assets = entries.into_iter().rev().find_map(|(k, v)| match k {
        Yaml::Symbol(s) if s == "imported_assets" => Some(v),
        Yaml::Str(s) if indifferent && s == "imported_assets" => Some(v),
        _ => None,
    });
    let assets = match assets {
        None | Some(Yaml::Nil | Yaml::Bool(false)) => return Ok(None),
        Some(Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)) => e,
        Some(_) => return Err(()),
    };
    // `fetch(asset_type, nil)` with a String key
    let found = assets.into_iter().rev().find_map(|(k, v)| match k {
        Yaml::Str(s) if s == asset_type => Some(v),
        _ => None,
    });
    Ok(match found {
        None | Some(Yaml::Nil | Yaml::Bool(false)) => None,
        Some(Yaml::Str(s)) => Some(Out::Str(s)),
        Some(Yaml::Int(n)) => Some(Out::Int(n)),
        Some(_) => return Err(()),
    })
}

const DISCOVERY: &[(&str, &str)] = &[
    ("contractVersion", "1.0"),
    ("quizAreas", "course"),
    ("quizSupport", "publish,replace,randomBlocks"),
    ("quizQuestions", "multipleChoice,multipleResponse,trueFalse,essay,matchingSimple,matchingComplex,fillInBlank"),
    ("quizSettings", "publish"),
    ("qdbAreas", "course"),
    ("qdbSupport", "publish,replace"),
    ("qdbQuestions", "multipleChoice,multipleResponse,trueFalse,essay,matchingSimple,matchingComplex,fillInBlank"),
    ("qdbSettings", ""),
    ("attachmentLinking", "resolve"),
    ("uploadTypes", "zipPackage"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casts_ids_like_active_model() {
        assert_eq!(cast_id("12"), Some(12));
        assert_eq!(cast_id(" 12abc"), Some(12));
        assert_eq!(cast_id("abc"), None);
        assert_eq!(cast_id(""), None);
    }
}
