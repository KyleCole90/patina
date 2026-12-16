//! Rails' answer to an exception raised after the action already wrote
//! ([`crate::api::Fallback::AFTER_WRITE`]): the rows stay (a controller
//! action isn't one transaction), `Canvas::Errors.capture` writes an
//! `ErrorReport`, and `rescue_action_in_api` renders the 500 with its id.
//! Proxying instead would make Rails redo the writes.
//!
//! [`scope`] wraps each request. `Ctx::build` notes who is asking
//! ([`note_who`]) and `Fallback::after_write` notes the error ([`note_error`]),
//! so [`respond`] can write the report from the request parts alone.

use std::any::Any;
use std::cell::RefCell;

use axum::body::{Body, to_bytes};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::error_report::{self, Raised, Who};

#[derive(Default)]
struct State {
    /// `@current_user`, `@domain_root_account` and the session's id.
    who: Option<(Option<i64>, i64)>,
    /// `exception.class.name` and the report's message.
    raised: Option<(String, String)>,
    /// A second exception, raised while the 500 page rendered.
    nested: Option<(String, String)>,
    /// Api.paginate may have set Link before serialization raised.
    link: Option<String>,
    /// `stale?(etag:)` ran before the raise: the 500 keeps its
    /// `max-age=0, private, must-revalidate`.
    after_stale: bool,
    /// A web exception with a rescue page, after a committed write.
    rescue: Option<crate::api::Fallback>,
    page: Option<Box<crate::page::Page>>,
    committed_page_ctx: Option<Box<crate::ctx::Ctx>>,
    /// Where a [`crate::api::Fallback::NOT_FOUND`] or `UNAUTHORIZED` was raised.
    error_at: Option<crate::page::error_pages::ErrorAt>,
    /// `@context` when the action doesn't take it from the route: `""`
    /// when the controller never runs `get_context`, else its `t=…;i=…;`.
    context: Option<String>,
    /// Backtrace owning team when it differs from the controller's team
    /// (e.g. a GraphQL mutation file owned by `vice`).
    team: Option<&'static str>,
}

tokio::task_local! {
    static STATE: RefCell<State>;
}

/// Runs a request with room for [`note_who`] and [`note_error`].
pub async fn scope<F: std::future::Future>(f: F) -> F::Output {
    STATE.scope(RefCell::new(State::default()), f).await
}

pub fn note_who(user_id: Option<i64>, account_id: i64) {
    let _ = STATE.try_with(|s| s.borrow_mut().who = Some((user_id, account_id)));
}

/// `@current_user`'s id as `Ctx::build` noted it; `None` before any `Ctx`.
pub fn who_user() -> Option<Option<i64>> {
    STATE.try_with(|s| s.borrow().who.as_ref().map(|w| w.0)).ok().flatten()
}

/// Page state set by the action before it raised. The HTML rescue keeps
/// its js_env, bundles and tab while replacing the content and crumbs.
pub fn note_page(page: crate::page::Page) {
    let _ = STATE.try_with(|s| s.borrow_mut().page = Some(Box::new(page)));
}

pub fn take_page() -> Option<Box<crate::page::Page>> {
    STATE.try_with(|s| s.borrow_mut().page.take()).ok().flatten()
}

/// Render a Rails exception page after a write. If the exception page
/// cannot be built, the proxy boundary answers the plain error here.
pub fn rescue(error: crate::api::Fallback, at: crate::page::error_pages::ErrorAt) -> crate::api::Fallback {
    note_error_at(at);
    let _ = STATE.try_with(|s| s.borrow_mut().rescue = Some(error));
    crate::api::Fallback::AFTER_WRITE
}

pub fn page_exception(error: RubyError, at: crate::page::error_pages::ErrorAt) -> crate::api::Fallback {
    note_error(&error, &error);
    rescue(crate::api::Fallback::RAISED, at)
}

pub fn take_rescue() -> Option<crate::api::Fallback> {
    STATE.try_with(|s| s.borrow_mut().rescue.take()).ok().flatten()
}

pub fn note_error_at(at: crate::page::error_pages::ErrorAt) {
    let _ = STATE.try_with(|s| s.borrow_mut().error_at = Some(at));
}

pub fn take_error_at() -> Option<crate::page::error_pages::ErrorAt> {
    STATE.try_with(|s| s.borrow_mut().error_at.take()).ok().flatten()
}

/// For a controller without `get_context`: its report has no `@context`.
pub fn note_no_context() {
    let _ = STATE.try_with(|s| s.borrow_mut().context = Some(String::new()));
}

/// The action loads `@context` itself (a section or enrollment param).
pub fn note_context(class: &str, id: i64) {
    let _ = STATE.try_with(|s| s.borrow_mut().context = Some(format!("t={class};i={id};")));
}

/// `api_attachment_preflight`'s `as` meta header (auto-submitted), added
/// after the action's, then `@context`.
pub fn note_preflight_context(submit_assignment: bool, class: &str, id: i64) {
    let r#as = u8::from(submit_assignment);
    let _ = STATE.try_with(|s| s.borrow_mut().context = Some(format!("as={as};t={class};i={id};")));
}

/// Overrides the report's `inst.team` (e.g. from a GraphQL mutation file).
pub fn note_team(team: &'static str) {
    let _ = STATE.try_with(|s| s.borrow_mut().team = Some(team));
}

pub fn note_link(link: &str) {
    let _ = STATE.try_with(|s| s.borrow_mut().link = Some(link.to_owned()));
}

pub fn note_after_stale() {
    let _ = STATE.try_with(|s| s.borrow_mut().after_stale = true);
}

/// The raise came before `stale?` after all.
pub fn clear_after_stale() {
    let _ = STATE.try_with(|s| s.borrow_mut().after_stale = false);
}

/// The 500's `Cache-Control`: a fresh response's `no-cache`, or what
/// [`note_after_stale`]'s `stale?` left.
pub fn raised_cache_control() -> axum::http::HeaderValue {
    let after_stale = STATE.try_with(|s| s.borrow().after_stale).unwrap_or(false);
    axum::http::HeaderValue::from_static(if after_stale { "max-age=0, private, must-revalidate" } else { "no-cache" })
}

/// A web action failed after committing. Keep its existing authentication
/// for the normal exception template without running request filters again.
pub fn note_committed_page(ctx: &crate::ctx::Ctx) {
    let _ = STATE.try_with(|s| s.borrow_mut().committed_page_ctx = Some(Box::new(ctx.clone())));
}

/// The first error behind a request's `AFTER_WRITE`.
pub fn note_error(e: &dyn Any, debug: &dyn std::fmt::Debug) {
    let _ = STATE.try_with(|s| {
        let mut s = s.borrow_mut();
        if s.raised.is_none() {
            s.raised = Some(describe(e, debug));
        } else if s.nested.is_none() {
            s.nested = Some(describe(e, debug));
        }
    });
}

/// Ruby includes the original exception when raising again in a rescue block.
pub fn note_cause(cause: &str) {
    let _ = STATE.try_with(|s| {
        if let Some((_, message)) = s.borrow_mut().raised.as_mut() {
            message.push_str(" caused by ");
            message.push_str(cause);
        }
    });
}

/// Jobs use the same transport as the request path. Read its exception
/// before the task-local scope exits so retry decisions see the SMTP code.
pub fn raised_exception() -> Option<(String, String)> {
    STATE.try_with(|s| s.borrow().raised.clone()).ok().flatten()
}

/// The exception the 500 page raised after the action's own.
pub fn take_nested() -> Option<(String, String)> {
    STATE.try_with(|s| s.borrow_mut().nested.take()).ok().flatten()
}

/// A Ruby exception Rails raises on the same input, by class and message,
/// for `Fallback::after_write(RubyError { .. })`.
#[derive(Debug)]
pub struct RubyError {
    pub class: &'static str,
    pub message: String,
}

/// A Ruby exception with a runtime-constructed class name (e.g. `Aws::SNS::Errors::<code>`).
#[derive(Debug)]
pub struct DynamicRubyError {
    pub class: String,
    pub message: String,
}

/// The class and `ErrorReport` message Rails would have for `e`.
pub fn describe(e: &dyn Any, debug: &dyn std::fmt::Debug) -> (String, String) {
    let sql = e.downcast_ref::<canvas_db::Error>().or_else(|| match e
        .downcast_ref::<canvas_jobs::queue::EnqueueError>(
    ) {
        Some(canvas_jobs::queue::EnqueueError::Db(e)) => Some(e),
        _ => None,
    });
    if let Some(p) = sql.and_then(canvas_db::pg_error::parts) {
        // libpq's `PQresultErrorMessage`; `ActiveRecord::StatementInvalid`
        // prefixes the `PG::Error` class, and the report adds its cause
        let mut pg = format!("ERROR:  {}\n", p.message);
        for (label, v) in [
            ("DETAIL", &p.detail),
            ("HINT", &p.hint),
            ("CONTEXT", &p.context),
        ] {
            if let Some(v) = v {
                pg.push_str(&format!("{label}:  {v}\n"));
            }
        }
        let (ar, pg_class) = classes(&p.code);
        return (ar.to_string(), format!("{pg_class}: {pg} caused by {pg}"));
    }
    if e.downcast_ref::<canvas_serializers::ProjectionError>() == Some(&canvas_serializers::ProjectionError::SigningKey) {
        return ("RuntimeError".into(), crate::security_yml::assignment_key_error().into());
    }
    if let Some(r) = e.downcast_ref::<RubyError>() {
        return (r.class.to_string(), r.message.clone());
    }
    if let Some(r) = e.downcast_ref::<DynamicRubyError>() {
        return (r.class.clone(), r.message.clone());
    }
    if let Some(e) = e.downcast_ref::<canvas_core::yaml::Error>() {
        return (e.ruby_class().to_string(), e.ruby_message());
    }
    if let Some(crate::time_parse::Invalid::Raised(m)) = e.downcast_ref::<crate::time_parse::Invalid>() {
        return ("ArgumentError".into(), m.clone());
    }
    if let Some(canvas_jobs::queue::EnqueueError::Invalid(m)) =
        e.downcast_ref::<canvas_jobs::queue::EnqueueError>()
    {
        return ("ArgumentError".into(), m.to_string());
    }
    ("RuntimeError".into(), format!("{debug:?}"))
}

/// `ActiveRecord`'s exception class (`PostgreSQLAdapter#translate_exception`)
/// and the pg gem's for a SQLSTATE.
fn classes(code: &str) -> (&'static str, String) {
    let ar = match code {
        "23505" => "ActiveRecord::RecordNotUnique",
        "23503" => "ActiveRecord::InvalidForeignKey",
        "22001" => "ActiveRecord::ValueTooLong",
        "22003" => "ActiveRecord::RangeError",
        "23502" => "ActiveRecord::NotNullViolation",
        "40001" => "ActiveRecord::SerializationFailure",
        "40P01" => "ActiveRecord::Deadlocked",
        "42P04" => "ActiveRecord::DatabaseAlreadyExists",
        "55P03" => "ActiveRecord::LockWaitTimeout",
        "57014" => "ActiveRecord::QueryCanceled",
        _ => "ActiveRecord::StatementInvalid",
    };
    (ar, format!("PG::{}", crate::pg_classes::pg_class(code)))
}

/// `CodeOwnership.for_backtrace`, read as the team owning the action's
/// controller file (`config/teams/*.yml`), else `unknown`.
fn team(controller: &str) -> String {
    const TEAMS: &[&str] = &[
        include_str!("../../../../config/teams/evaluate.yml"),
        include_str!("../../../../config/teams/learning-experience.yml"),
        include_str!("../../../../config/teams/quizzes.yml"),
        include_str!("../../../../config/teams/rich-content-experience.yml"),
        include_str!("../../../../config/teams/vice.yml"),
    ];
    let file = format!("app/controllers/{controller}_controller.rb");
    for t in TEAMS {
        let name = t
            .lines()
            .find_map(|l| l.strip_prefix("name:"))
            .map(str::trim);
        let owns = t
            .lines()
            .filter_map(|l| l.trim().strip_prefix("- "))
            .any(|g| glob(g.trim(), &file));
        if let (Some(name), true) = (name, owns) {
            return name.to_string();
        }
    }
    "unknown".to_string()
}

/// A `File.fnmatch` glob: `**/` any directories, `*` within one segment.
fn glob(pat: &str, path: &str) -> bool {
    if let Some(rest) = pat.strip_prefix("**/") {
        return glob(rest, path) || path.split_once('/').is_some_and(|(_, p)| glob(pat, p));
    }
    match pat.find('*') {
        None => pat == path,
        Some(i) => {
            let (pre, tail) = pat.split_at(i);
            let Some(rest) = path.strip_prefix(pre) else {
                return false;
            };
            if tail.starts_with("**/") {
                return glob(tail, rest);
            }
            let post = &tail[1..];
            (0..=rest.len())
                .take_while(|&i| !rest[..i].contains('/'))
                .any(|i| rest.is_char_boundary(i) && glob(post, &rest[i..]))
        }
    }
}

/// The report's `meta_headers` at the raise and the owning team.
fn meta_and_team(parts: &Parts, path_params: &[(String, String)], context: Option<&str>) -> (String, String) {
    let rc = parts
        .extensions
        .get::<crate::request_context::RequestContext>();
    let mut meta = rc.map(|rc| rc.meta()).unwrap_or_default();
    match context {
        Some(c) => meta.push_str(c),
        None => meta.push_str(&context_meta(path_params)),
    }
    let controller = path_params
        .iter()
        .find(|(k, _)| k == "controller")
        .map_or("", |(_, v)| v.as_str());
    (meta, team(controller))
}

/// What [`crate::api::Fallback::raised`] noted, for Rails' 500 page.
pub struct PageRaise {
    pub class: String,
    pub message: String,
    pub meta_headers: String,
    pub team: String,
    /// The route names a context (`get_context`), whose 500 page Rails
    /// renders with that context's `js_env`.
    pub in_context: bool,
}

pub fn page_raise(parts: &Parts) -> Option<PageRaise> {
    let (raised, context, noted_team) = STATE
        .try_with(|s| {
            let s = s.borrow();
            (s.raised.clone(), s.context.clone(), s.team)
        })
        .ok()?;
    let (class, message) = raised?;
    let path_params = error_report::route_path_parameters(parts);
    let (meta_headers, default_team) = meta_and_team(parts, &path_params, context.as_deref());
    let team = noted_team.map(String::from).unwrap_or(default_team);
    // `note_no_context`: the raise came before `get_context` set `@context`
    let in_context = context.as_deref() != Some("") && !context_meta(&path_params).is_empty();
    Some(PageRaise { class, message, meta_headers, team, in_context })
}

/// `@context` from the route (`get_context`'s params): `t=…;i=…;`.
fn context_meta(path_params: &[(String, String)]) -> String {
    for (k, t) in [
        ("course_id", "Course"),
        ("group_id", "Group"),
        ("account_id", "Account"),
        ("user_id", "User"),
    ] {
        if let Some((_, v)) = path_params.iter().find(|(n, _)| n == k) {
            return format!("t={t};i={v};");
        }
    }
    String::new()
}

/// Writes the `ErrorReport` and renders Rails' 500 (or 400 for `ActionController::BadRequest`).
pub async fn respond(app: &AppState, parts: &Parts, body: Body) -> Response {
    let bad_request = STATE
        .try_with(|s| s.borrow().raised.as_ref().is_some_and(|(c, _)| c == "ActionController::BadRequest"))
        .unwrap_or(false);
    tracing::error!(method = %parts.method, path = parts.uri.path(), "500 after a write");
    let api = parts.uri.path().starts_with("/api/");
    let ctx = STATE.try_with(|s| s.borrow_mut().committed_page_ctx.take()).ok().flatten();
    let body = if let Some(ctx) = ctx.filter(|_| !api && !bad_request) {
        let bytes = to_bytes(body, usize::MAX).await.unwrap_or_default();
        if let Some(raise) = page_raise(parts) {
            match Box::pin(crate::page::error_pages::committed_error(*ctx, parts, &bytes, raise)).await {
                Ok(res) => return res,
                Err(e) => tracing::error!(error = ?e, "rendering error page after a write"),
            }
        }
        Body::from(bytes)
    } else {
        body
    };
    let id = match report(app, parts, body, if bad_request { 400 } else { 500 }).await {
        Ok(id) => id,
        Err(e) => {
            tracing::error!(error = ?e, "error report after a write");
            None
        }
    };
    let status = if bad_request { StatusCode::BAD_REQUEST } else { StatusCode::INTERNAL_SERVER_ERROR };
    if api {
        let code = if bad_request { "bad_request" } else { "internal_server_error" };
        let mut body = serde_json::json!({
            "errors": [{ "message": "An error occurred.", "error_code": code }],
        });
        if let Some(id) = id {
            body["error_report_id"] = id.into();
        }
        let mut response = (
            status,
            [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
            body.to_string(),
        )
            .into_response();
        if STATE.try_with(|s| s.borrow().after_stale).unwrap_or(false) {
            response.headers_mut().insert(header::CACHE_CONTROL, raised_cache_control());
        }
        if let Ok(Some(link)) = STATE.try_with(|s| s.borrow_mut().link.take()) {
            crate::api::with_link(response, &link)
        } else {
            response
        }
    } else {
        (
            status,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            if bad_request { "Bad Request" } else { "Internal Server Error" },
        )
            .into_response()
    }
}

async fn report(
    app: &AppState,
    parts: &Parts,
    body: Body,
    response_code: u16,
) -> Result<Option<i64>, canvas_db::Error> {
    let Ok((who, raised, context, noted_team)) = STATE.try_with(|s| {
        let s = s.borrow();
        (s.who.clone(), s.raised.clone(), s.context.clone(), s.team)
    }) else {
        return Ok(None);
    };
    let (Some((user_id, account_id)), Some((class, message))) = (who, raised) else {
        return Ok(None);
    };
    let rc = parts
        .extensions
        .get::<crate::request_context::RequestContext>();
    let path_params = error_report::route_path_parameters(parts);
    let (meta, default_team) = meta_and_team(parts, &path_params, context.as_deref());
    let team = noted_team.map(String::from).unwrap_or(default_team);
    let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let bytes = to_bytes(body, usize::MAX).await.unwrap_or_default();
    let request_parameters = error_report::inspect_body(content_type, &bytes).unwrap_or_else(|| "{}".into());
    let pp: Vec<(&str, &str)> = path_params
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let raised = Raised {
        class: &class,
        message: &message,
        response_code,
        meta_headers: &meta,
        path_parameters: &pp,
        request_parameters: &request_parameters,
        json: api_json(parts),
    };
    let who = Who {
        user_id,
        account_id,
    };
    let request_context_id = rc
        .map(|rc| rc.id())
        .unwrap_or_else(error_report::request_context_id);
    let pool = app.db.default_pool();
    let now = crate::ctx::request_clock(app, &parts.headers).now_naive();
    error_report::log_for_team(
        pool,
        now,
        &who,
        parts,
        &raised,
        &request_context_id,
        &team,
    )
    .await
    .map(Some)
}

/// An /api/ route's default `format: :json`. `/api/graphql` is routed
/// outside `ApiRouteSet`, so its format comes from the request's `Accept`.
fn api_json(parts: &Parts) -> bool {
    match parts.uri.path() {
        "/api/graphql" => crate::api::format::request_formats(&parts.headers, crate::api::format::Format::None).first() == Some(&"json"),
        path => path.starts_with("/api/"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_and_teams() {
        assert!(glob(
            "app/controllers/discussion*_controller.rb",
            "app/controllers/discussion_topics_api_controller.rb"
        ));
        assert!(!glob(
            "app/controllers/discussion*_controller.rb",
            "app/controllers/x/discussion_controller.rb"
        ));
        assert!(glob("**/foo.rb", "a/b/foo.rb"));
        assert!(glob("app/c/pacing/**/*", "app/c/pacing/x_controller.rb"));
        assert!(glob("app/c/pacing/**/*", "app/c/pacing/a/x.rb"));
        assert!(!glob("app/c/pacing/**/*", "app/c/x.rb"));
        assert_eq!(team("course_pacing/section_paces_api"), "learning-experience");
        assert_eq!(team("discussion_topics_api"), "vice");
        assert_eq!(team("no_such"), "unknown");
    }
}
