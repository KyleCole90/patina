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

use std::sync::Mutex;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as adb, AuthAccountRow, AuthPseudonymRow};
use canvas_db::respondus_rows as rdb;
use chrono::NaiveDateTime;

use self::context::{Loaded, SStr, SVal, Session};
use self::soap::{Arg, Call, Out, RStr};
use super::ported;
use crate::AppState;
use crate::api::Fallback;
use crate::api::raised::db_err;
use crate::routes::auth::crypto::{normalize_unique_id_ascii, verify_pseudonym_password};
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

async fn soap_endpoint(State(app): State<AppState>, req: Request) -> Response {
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
    let entries = match yaml::decode(&raw).map_err(|_| Fallback("respondus plugin settings YAML"))? {
        Yaml::Hash(e) => e.into_iter().filter(|(k, _)| matches!(k, Yaml::Symbol(s) if s == "enabled")).collect::<Vec<_>>(),
        Yaml::HashWithIndifferentAccess(e) => e
            .into_iter()
            .filter(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "enabled"))
            .collect(),
        Yaml::Nil => return Ok(false),
        _ => return Err(Fallback("respondus plugin settings shape")),
    };
    Ok(matches!(entries.last(), Some((_, Yaml::Str(v))) if v == "true"))
}

async fn serve(app: &AppState, parts: &axum::http::request::Parts, body: &[u8]) -> Result<Response, Fallback> {
    let (clock, root) = crate::ctx::middleware_root(app, &parts.headers).await?;
    let pool = app.db.default_pool();
    if !plugin_enabled(pool).await? {
        return Err(Fallback("respondus plugin disabled"));
    }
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
    let charset = soap::charset(ct)?;
    let call = soap::parse(body)?;
    let root_row = adb::find_account(pool, root.id).await.map_err(db_err)?.ok_or(Fallback("respondus root account row"))?;
    let api = Api { app, root: root_row, now: clock.now_naive(), key: app.encryption_keys.current().as_str() };
    let result = api.make_call(&call).await?;
    let xml = soap::response(call.op, &result);
    let mut res = (StatusCode::OK, xml).into_response();
    let ctype = format!("text/xml; charset=\"{}\"", charset.unwrap_or_default());
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(&ctype).map_err(|_| Fallback("respondus charset header"))?);
    Ok(res)
}

struct Api<'a> {
    app: &'a AppState,
    root: AuthAccountRow,
    now: NaiveDateTime,
    key: &'a str,
}

/// How `load_user` ends, decided before anything is written.
enum Auth {
    /// `identifyServer`: the servant's stale `@user`.
    Skipped,
    /// `token.used!`, then this user.
    Token { token: rdb::SoapToken, user_id: i64 },
    /// `PseudonymSession#valid?` with an attempted record: the login
    /// registry decides, after the password check.
    Password { ps: AuthPseudonymRow, pw_ok: bool, user_tz_unset: bool },
    /// Blank fields or no such login: no writes; delegated accounts ask
    /// for a token.
    Refused,
    /// `load_user_with_oauth` raises `BadAuthError`.
    TokenRefused,
    /// `AccessToken.authenticate(nil)` raises (`Server failure`).
    Raised,
}

type Result_ = Vec<Option<Out>>;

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
    Done(Result_),
    /// A QTI import whose writes wait for the login's.
    Import(Box<PendingImport>),
}

/// `make_call`'s outcome before the login writes.
enum Outcome {
    Done(Result_),
    Import(Box<PendingImport>, Session),
}

/// `do_import` before or past its checks.
enum Imported {
    Done(Done),
    Pending(Box<PendingImport>),
}

/// A QTI import past every check: what its writes need.
struct PendingImport {
    course: i64,
    root: i64,
    qdb: bool,
    item_type: SStr,
    data: Vec<u8>,
    content_type: &'static str,
    md5: String,
    namespace: String,
    store: crate::file_store::LocalStore,
    qti: super::migrations::MigrationPluginDef,
    root_settings: Option<String>,
}

/// `File.mime_type(StringIO)` (libmagic's `file --mime`) for the uploads
/// it is sure of: a plain zip, or short English text. `None` otherwise.
fn sniff_mime(data: &[u8]) -> Option<&'static str> {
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
    async fn make_call(&self, call: &Call) -> Result<Result_, Fallback> {
        if call.args.len() < 3 {
            // the wrapper itself raises ArgumentError: a SOAP fault, a 500
            return Err(Fallback("respondus fewer than three parameters"));
        }
        let (user_name, password, ctx_arg) = (arg_str(&call.args, 0), arg_str(&call.args, 1), arg_str(&call.args, 2));
        // `load_session`'s verify, read up front (it raises only after `load_user`)
        let loaded = match ctx_arg {
            Some(c) if !c.blank() => context::verify(c, self.key)?,
            _ => Loaded::Session(Session::default()),
        };
        let auth = self.authenticate(call.op.name, user_name, password).await?;
        let user = match &auth {
            Auth::Skipped => *LAST_USER.lock().unwrap_or_else(|e| e.into_inner()),
            Auth::Token { user_id, .. } => Some(*user_id),
            Auth::Password { ps, pw_ok: true, .. } => Some(ps.user_id),
            Auth::Password { .. } | Auth::Refused | Auth::TokenRefused | Auth::Raised => None,
        };
        // the method itself, as if the login holds; only reads
        let outcome = match (&auth, loaded) {
            (Auth::Raised, _) => None,
            (Auth::Password { pw_ok: false, .. } | Auth::Refused | Auth::TokenRefused, _) => None,
            (_, Loaded::Invalid) => Some(Outcome::Done(status("Invalid context"))),
            (_, Loaded::Session(mut session)) => match self.with_session(call, user, &mut session).await {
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
            Auth::Raised => return Ok(status("Server failure")),
            Auth::TokenRefused => return Ok(status("Invalid credentials")),
            Auth::Token { token, user_id } => {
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
            Auth::Password { ps, pw_ok, user_tz_unset } => {
                let error: Option<LoginError> =
                    audit_login_registry(self.pool(), self.app.test_mode, &ps, Some(&self.root), pw_ok, self.now).await;
                if !pw_ok {
                    adb::increment_pseudonym_failed_login(self.pool(), ps.id, self.now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
                let held = pw_ok && error.is_none();
                if held {
                    // `login_assertions_for_user`: a time zone for a user without one
                    if user_tz_unset {
                        let tz = self.root.default_time_zone.as_deref().unwrap_or("UTC");
                        adb::register_user_and_set_tz(self.pool(), ps.user_id, None, Some(tz), self.now)
                            .await
                            .map_err(Fallback::after_write)?;
                    }
                    remember(Some(ps.user_id));
                }
                held
            }
            Auth::Refused => false,
        };
        if !held {
            return Ok(status(if self.delegated().await.map_err(Fallback::after_write)? {
                "Access token required"
            } else {
                "Invalid credentials"
            }));
        }
        match outcome.ok_or(Fallback::AFTER_WRITE)? {
            Outcome::Done(r) => Ok(r),
            Outcome::Import(p, mut session) => {
                let done = self.write_import(user, p, &mut session).await.map_err(Fallback::after_write)?;
                Ok(self.finish(done, &session))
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
        let (Some(login), Some(plain)) = (user_name.text(), password.text()) else {
            return Err(Fallback("respondus non-UTF-8 credentials"));
        };
        let normalized = normalize_unique_id_ascii(login).ok_or(Fallback("respondus non-ASCII login"))?;
        let Some(ps) = adb::find_pseudonym_for_canvas_login(pool, self.root.id, &normalized).await.map_err(db_err)? else {
            return Ok(Auth::Refused);
        };
        // `valid_arbitrary_credentials?`: LDAP binds first
        match ps.authentication_provider_type.as_deref() {
            Some("ldap") => return Err(Fallback("respondus LDAP login")),
            None if adb::find_active_auth_provider_by_type(pool, ps.account_id, "ldap").await.map_err(db_err)?.is_some() => {
                return Err(Fallback("respondus LDAP login"));
            }
            _ => {}
        }
        let canvas_ap = adb::find_active_auth_provider_by_type(pool, ps.account_id, "canvas").await.map_err(db_err)?;
        let passwordable = match ps.authentication_provider_type.as_deref() {
            Some("canvas") => true,
            None => canvas_ap.is_some(),
            _ => false,
        };
        let (matched, needs_rehash) = if passwordable {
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
            return Ok(Auth::Password { ps, pw_ok: false, user_tz_unset: false });
        }
        if needs_rehash {
            return Err(Fallback("respondus password rehash"));
        }
        // `infer_auth_provider` persists only behind this flag
        if ps.authentication_provider_id.is_none()
            && canvas_ap.is_some()
            && rdb::inferred_provider_flag_rows(pool).await.map_err(db_err)? > 0
        {
            return Err(Fallback("respondus persist_inferred_authentication_providers"));
        }
        // `login_assertions_for_user`
        if ps.persistence_token.is_empty() {
            return Err(Fallback("respondus pseudonym without persistence token"));
        }
        let (state, tz) = rdb::user_state(pool, ps.user_id).await.map_err(db_err)?.ok_or(Fallback("respondus user row"))?;
        if state != "registered" {
            return Err(Fallback("respondus unregistered or unavailable user"));
        }
        let user_tz_unset = tz.is_none();
        Ok(Auth::Password { ps, pw_ok: true, user_tz_unset })
    }

    /// `AccessToken.authenticate(token)` and `token.try(:user)`.
    async fn token_auth(&self, token: &RStr) -> Result<Auth, Fallback> {
        let plain = token.text().ok_or(Fallback("respondus non-UTF-8 token"))?;
        let hashes: Vec<String> = self.app.encryption_keys.iter().map(|k| canvas_core::token::hashed(plain, k)).collect();
        let Some(t) = rdb::token_by_crypted(self.pool(), &hashes).await.map_err(db_err)? else {
            return Ok(Auth::TokenRefused);
        };
        if t.crypted_token.as_deref() != Some(hashes[0].as_str()) {
            return Err(Fallback("respondus token hashed with an old key"));
        }
        let now = self.now;
        if t.key_test_cluster_only.unwrap_or(false) {
            return Err(Fallback("respondus test cluster key"));
        }
        // `AccessToken#usable?`
        let usable = !t.permanent_expires_at.is_some_and(|x| x < now)
            && t.workflow_state != "pending"
            && t.key_workflow_state.as_deref() == Some("active")
            && !(t.key_auto_expire_tokens.unwrap_or(false) && t.expires_at.is_some_and(|x| x < now));
        let Some(user_id) = t.user_id.filter(|_| usable) else { return Ok(Auth::TokenRefused) };
        if rdb::user_state(self.pool(), user_id).await.map_err(db_err)?.is_none() {
            return Ok(Auth::TokenRefused);
        }
        Ok(Auth::Token { token: t, user_id })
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
    async fn with_session(&self, call: &Call, user: Option<i64>, session: &mut Session) -> Result<Step, Fallback> {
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
            "GetServerItems" => match self.server_items(user, session, arg_str(args, 3)).await? {
                Ok(list) => Done::Ok(vec![Some(Out::List(list))]),
                Err(e) => Done::Err(e),
            },
            "SelectServerItem" => self.select(user, session, args).await?,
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
            _ => return Err(Fallback("respondus method not implemented")),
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
    ) -> Result<Result<Vec<(Option<String>, String)>, Result_>, Fallback> {
        let selection = selection_state(session)?;
        let ty = item_type.and_then(|t| t.text()).unwrap_or("\u{1}none");
        let list: Vec<(Option<String>, String)> = match ty {
            "discovery" => DISCOVERY.iter().map(|(n, v)| (Some((*n).to_string()), (*v).to_string())).collect(),
            "course" => {
                if !selection.is_empty() {
                    return Ok(Err(other("Item type incompatible with selection state")));
                }
                let uid = user.ok_or(Fallback("respondus course list without a user"))?;
                self.admin_courses(uid).await?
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
    async fn admin_courses(&self, user_id: i64) -> Result<Vec<(Option<String>, String)>, Fallback> {
        let pool = self.pool();
        if rdb::has_temporary_invitations(pool, user_id).await.map_err(db_err)? {
            return Err(Fallback("respondus temporary invitations"));
        }
        let enrollments = rdb::currentish_enrollments(pool, user_id).await.map_err(db_err)?;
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
            let s = states.iter().find(|s| s.enrollment_id == e.id).ok_or(Fallback("respondus enrollment without a state row"))?;
            // `ensure_current_state` would recalculate and save
            if !s.state_is_current || !s.access_is_current || s.state_valid_until.is_some_and(|t| t < self.now) {
                return Err(Fallback("respondus enrollment state recalculation"));
            }
            if !s.restricted_access && s.state.as_deref() == Some("active") && !course_ids.contains(&e.course_id) {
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
        let selection = selection_state(session)?;
        let incompatible = || other("Item type incompatible with selection state");
        if selection.len() != 1 {
            return Ok(Err(incompatible()));
        }
        let Some(course_id) = self.selected_course(&selection[0]).await? else { return Ok(Err(incompatible())) };
        let pool = self.pool();
        Ok(Ok(match item_type.and_then(|t| t.text()) {
            Some("quiz") => Some(rdb::active_quizzes(pool, course_id).await.map_err(db_err)?),
            Some("qdb") => Some(rdb::active_banks(pool, course_id).await.map_err(db_err)?),
            _ => None,
        }))
    }

    /// `Course.where(id: selection_state.first).first`.
    async fn selected_course(&self, id: &SVal) -> Result<Option<i64>, Fallback> {
        let id = match id {
            SVal::Str(s) => std::str::from_utf8(&s.bytes).ok().and_then(cast_id),
            SVal::Int(n) => Some(*n),
            SVal::Nil => None,
            _ => return Err(Fallback("respondus selection state value")),
        };
        let Some(id) = id else { return Ok(None) };
        Ok(rdb::course_exists(self.pool(), id).await.map_err(db_err)?.then_some(id))
    }

    /// `selectServerItem`.
    async fn select(&self, user: Option<i64>, session: &mut Session, args: &[Arg]) -> Result<Done, Fallback> {
        // `session["selection_state"] ||= []`, then `clear` when asked
        let clear = arg_is(args, 5, "true");
        match session.get_mut("selection_state") {
            Some(SVal::Array(items)) => {
                if clear {
                    items.clear();
                }
            }
            Some(v) if v.truthy() => return Err(Fallback("respondus selection state value")),
            _ => session.set("selection_state", SVal::Array(vec![])),
        }
        if arg_is(args, 3, "none") {
            return Ok(Done::Ok(vec![]));
        }
        let list = match self.server_items(user, session, arg_str(args, 3)).await? {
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
        let selection = selection_state(session)?;
        let course = match selection.first() {
            Some(id) => self.selected_course(id).await?,
            None => None,
        };
        let Some(course) = course else {
            return Ok(Imported::Done(Done::Err(other("Item type incompatible with selection state"))));
        };
        if item.is_some() {
            // `item.clear_for_replacement` rewrites the quiz or bank first
            return Err(Fallback("respondus QTI replace"));
        }
        // `StringIO.new(fileData)` raises on nil, after the folder is made
        let Some(data) = file_data else { return Err(Fallback("respondus QTI import without data")) };
        let Some(content_type) = sniff_mime(&data.bytes) else {
            return Err(Fallback("respondus QTI import content type"));
        };
        let qti = super::migrations::find_migration_plugin("qti_converter").ok_or(Fallback("respondus qti_converter plugin"))?;
        let pool = self.pool();
        let root = rdb::course_root_account_id(pool, course)
            .await
            .map_err(db_err)?
            .ok_or(Fallback("respondus QTI import course row"))?;
        let namespace = format!("account_{root}");
        let md5 = crate::file_store::md5_hex(&data.bytes);
        // `find_existing_attachment_for_md5` would make it a child of a stored twin
        if !canvas_db::discussions_uploads::md5_root_candidates(pool, &md5, &namespace, content_type)
            .await
            .map_err(db_err)?
            .is_empty()
        {
            return Err(Fallback("respondus QTI import duplicate file"));
        }
        let store = crate::file_store::LocalStore::from_env(self.app.test_mode)?;
        let root_settings = canvas_db::migrations_rows::account_by_id(pool, root).await.map_err(db_err)?.and_then(|a| a.settings);
        let item_type = arg_str(args, 3).map(SStr::of).ok_or(Fallback("respondus item type"))?;
        Ok(Imported::Pending(Box::new(PendingImport {
            course,
            root,
            qdb: arg_is(args, 3, "qdb"),
            item_type,
            data: data.bytes.clone(),
            content_type,
            md5,
            namespace,
            store,
            qti,
            root_settings,
        })))
    }

    /// The rest of `do_import`, after `load_user`'s writes: the hidden
    /// folder, the migration and its upload, `export_content`, then
    /// `poll_for_completion`. Every error here is past a write.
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
        let uuid = crate::file_store::generate_uuid();
        let att = rdb::insert_import_attachment(
            pool,
            &rdb::ImportAttachment {
                migration_id: cm_id,
                size: p.data.len() as i64,
                content_type: p.content_type,
                uuid: &uuid,
                namespace: &p.namespace,
                md5: &p.md5,
                root_account_id: p.root,
                now,
            },
        )
        .await
        .map_err(db_err)?;
        p.store.write(att, "qti_import.zip", &p.data).map_err(Fallback::after_write)?;
        if p.content_type.contains("text") {
            // `delay.infer_encoding`
            let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record("Attachment", att, "infer_encoding")
                    .sender(canvas_jobs::ruby::Sender::SelfObject),
            );
            let opts = canvas_jobs::ruby::RubyOptions {
                shard_id: canvas_jobs::ruby::shard_id_from_default(shard),
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            let mut conn = pool.acquire().await.map_err(db_err)?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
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
        let SVal::Int(id) = pending else { return Err(Fallback("respondus pending migration id value")) };
        let Some((state, settings)) = rdb::content_migration(self.pool(), *id).await.map_err(db_err)? else {
            // `ContentMigration.find` raises RecordNotFound
            return Ok(Done::Err(status("Server failure")));
        };
        if !matches!(state.as_str(), "imported" | "failed" | "pre_process_error") {
            return Ok(Done::Ok(vec![Some(Out::Str("pending".into()))]));
        }
        let asset_type = match session.get("pending_migration_itemType") {
            Some(SVal::Str(s)) if s.bytes == b"quiz" => Some("Quizzes::Quiz"),
            Some(SVal::Str(s)) if s.bytes == b"qdb" => Some("AssessmentQuestionBank"),
            Some(SVal::Str(_) | SVal::Nil) | None => None,
            _ => return Err(Fallback("respondus pending item type value")),
        };
        let item = match (asset_type, settings) {
            (Some(ty), Some(raw)) => imported_asset(&raw, ty)?,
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
fn selection_state(session: &Session) -> Result<Vec<SVal>, Fallback> {
    match session.get("selection_state") {
        Some(SVal::Array(items)) => Ok(items.clone()),
        Some(v) if v.truthy() => Err(Fallback("respondus selection state value")),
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
fn imported_asset(raw: &str, asset_type: &str) -> Result<Option<Out>, Fallback> {
    let shape = || Fallback("respondus migration settings shape");
    // `[:imported_assets]`: a plain Hash matches the symbol only
    let (entries, indifferent) = match yaml::decode(raw).map_err(|_| shape())? {
        Yaml::Hash(e) => (e, false),
        Yaml::HashWithIndifferentAccess(e) => (e, true),
        Yaml::Nil => return Ok(None),
        _ => return Err(shape()),
    };
    let assets = entries.into_iter().rev().find_map(|(k, v)| match k {
        Yaml::Symbol(s) if s == "imported_assets" => Some(v),
        Yaml::Str(s) if indifferent && s == "imported_assets" => Some(v),
        _ => None,
    });
    let assets = match assets {
        None | Some(Yaml::Nil) => return Ok(None),
        Some(Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)) => e,
        Some(_) => return Err(shape()),
    };
    // `fetch(asset_type, nil)` with a String key
    let found = assets.into_iter().rev().find_map(|(k, v)| match k {
        Yaml::Str(s) if s == asset_type => Some(v),
        _ => None,
    });
    Ok(match found {
        None | Some(Yaml::Nil) => None,
        Some(Yaml::Str(s)) => Some(Out::Str(s)),
        Some(Yaml::Int(n)) => Some(Out::Int(n)),
        Some(_) => return Err(shape()),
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
