//! `ExternalContentController#cancel` and `#success` in every context Rails
//! routes them (none, course, group, account, user; with and without `:id`).
//!
//! `success` skips `require_user` and the authenticity token. It renders
//! `success.html.erb` without headers; `retrieved_data` depends on the
//! service: `external_tool_dialog` converts the resource-selection params
//! into one content item, `external_tool_redirect` hands back `params`.

use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::api::params::cgi_escape;
use crate::page::error_pages::ErrorAt;
use crate::page::{self, Page, Req, Shell};

/// The context segment a route names, as `get_context` reads it.
#[derive(Clone, Copy)]
pub(super) enum Ctx {
    None,
    Course,
    Group,
    Account,
    User,
}

impl Ctx {
    fn key(self) -> Option<&'static str> {
        match self {
            Ctx::None => None,
            Ctx::Course => Some("course_id"),
            Ctx::Group => Some("group_id"),
            Ctx::Account => Some("account_id"),
            Ctx::User => Some("user_id"),
        }
    }
}

/// `GET /external_content/cancel/:service`.
pub async fn cancel(State(app): State<AppState>, Path(service): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |r| cancel_page(r, service)).await
}

async fn cancel_page(r: Req, service: String) -> Result<Response, Fallback> {
    if !r.html_format {
        // `cancel.html.erb` only: `ActionController::MissingExactTemplate`
        return Err(Fallback::unknown_format_at(ErrorAt { no_context: true, login_no_store: true, ..ErrorAt::default() }));
    }
    let shell = if r.ctx.login.is_some() { Shell::load(&r).await? } else { Shell::load_anonymous(&r).await? };
    let mut env = Map::new();
    env.insert("service".into(), json!(service));
    let p = Page {
        js_bundles: vec!["external_content_cancel"],
        env,
        no_headers: true,
        content: "\n<h2 id=\"dialog_message\">Canceling...</h2>\n".into(),
        ..Page::default()
    };
    page::render(&r, &shell, p).await
}

macro_rules! success_routes {
    ($($name:ident, $name_id:ident, $ctx:expr);* $(;)?) => {$(
        pub async fn $name(State(app): State<AppState>, Path((cid, service)): Path<(String, String)>, req: Request) -> Response {
            serve(app, req, $ctx, Some(cid), service, None).await
        }
        pub async fn $name_id(
            State(app): State<AppState>,
            Path((cid, service, id)): Path<(String, String, String)>,
            req: Request,
        ) -> Response {
            serve(app, req, $ctx, Some(cid), service, Some(id)).await
        }
    )*};
}

success_routes! {
    course_success, course_success_id, Ctx::Course;
    group_success, group_success_id, Ctx::Group;
    account_success, account_success_id, Ctx::Account;
    user_success, user_success_id, Ctx::User;
}

/// `/external_content/success/:service`: no context segment.
pub async fn success(State(app): State<AppState>, Path(service): Path<String>, req: Request) -> Response {
    serve(app, req, Ctx::None, None, service, None).await
}

pub async fn success_id(State(app): State<AppState>, Path((service, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, Ctx::None, None, service, Some(id)).await
}

async fn serve(app: AppState, req: Request, ctx: Ctx, cid: Option<String>, service: String, id: Option<String>) -> Response {
    // `protect_from_forgery except: [:selection_test, :success]`
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let parts = super::authorize::capture_parts(&req);
    page::serve_csrf_exempt(app, req, move |r| success_page(r, ctx, cid, service, id, activity, parts)).await
}

/// `params[key].present? && params[key].to_s`: the value, or `false`.
fn param_if_set(r: &Req, key: &str) -> Value {
    match r.params.value(key) {
        Some(v) if !v.blank() => Value::String(v.ruby_to_s()),
        _ => Value::Bool(false),
    }
}

async fn success_page(
    r: Req,
    ctx: Ctx,
    cid: Option<String>,
    service: String,
    id: Option<String>,
    activity: Option<crate::activity::ActivitySlot>,
    parts: axum::http::request::Parts,
) -> Result<Response, Fallback> {
    // `params`: the request's, then the path's; keys the action sets later
    // come after both
    let mut params = r.params.tree_json();
    add_path_params(&mut params, ctx, cid.as_deref(), &service, id.as_deref());
    // `normalize_deprecated_data!`
    if !params.contains_key("return_type") {
        if let Some(e) = params.get("embed_type").cloned() {
            params.insert("return_type".into(), e);
        }
    }
    let mapped = match params.get("return_type").and_then(Value::as_str) {
        Some("basic_lti") => Some("lti_launch_url"),
        Some("link") => Some("url"),
        Some("image") => Some("image_url"),
        _ => None,
    };
    if let Some(m) = mapped {
        params.insert("return_type".into(), json!(m));
    }
    let return_type = params.get("return_type").and_then(Value::as_str).map(str::to_string);
    let get = |k: &str| params.get(k).and_then(Value::as_str).map(str::to_string);

    let mut env = Map::new();
    let mut oembed_token = None;
    let mut hide_message = false;
    let mut layout: Option<ContextLayout> = None;
    let shell = if r.ctx.login.is_some() { Shell::load(&r).await? } else { Shell::load_anonymous(&r).await? };
    // only the dialog branch calls `get_context`; without it no
    // `@context_enrollment` gets its activity recorded
    let dialog = return_type.as_deref() != Some("oembed") && service == "external_tool_dialog";
    if !dialog {
        if let Some(a) = &activity {
            a.clear();
        }
    }
    let retrieved: Value;
    if return_type.as_deref() == Some("oembed") {
        env.insert("oembed".into(), json!({ "endpoint": params.get("endpoint"), "url": params.get("url") }));
        oembed_token = get("oembed_token");
        retrieved = json!({});
    } else if service == "external_tool_dialog" {
        // `get_context`, which sets `@context_enrollment`
        layout = context_layout(&r, &shell, ctx, cid.as_deref()).await?;
        if let Some(l) = &layout {
            crate::after_write::note_context(l.kind, l.id);
        }
        retrieved = if params.contains_key("lti_message_type") {
            message_items(&r, ctx, layout.as_ref())?
        } else {
            Value::Array(vec![resource_selection_item(&r, &params, ctx, layout.as_ref())?])
        };
    } else if service == "external_tool_redirect" {
        hide_message = true;
        let ok = matches!(return_type.as_deref(), Some("oembed" | "lti_launch_url" | "url" | "image_url" | "iframe" | "file"));
        if !ok {
            params.insert("return_type".into(), Value::Null);
        }
        let mut data = params.clone();
        if matches!(data.get("return_type").and_then(Value::as_str), Some("lti_launch_url")) {
            if let Some(url) = data.get("url").and_then(Value::as_str) {
                let normalized = normalize_url(url);
                data.insert("url".into(), normalized.map_or(Value::Null, Value::String));
            }
        }
        retrieved = Value::Object(data);
    } else {
        retrieved = json!({});
    }

    let denied = match layout.as_ref() {
        Some(l) => l.error_at(),
        None => ErrorAt { no_context: true, login_no_store: true, ..ErrorAt::default() },
    };
    // Rails authenticates params[:id] whether supplied in the path, query or form.
    let id = id.or_else(|| r.params.value("id").map(|v| v.ruby_to_s()));
    let mut pending_nonce = None;
    if let Some(id) = id.as_deref() {
        if let Some(raw) = r.params.get("jwt") {
            // Message.generate parses the two extension maps before
            // MessageAuthenticator verifies the signature.
            let Ok((_, claims)) = super::crypto::decode_jwt_unverified(raw) else {
                let mut res = axum::http::StatusCode::BAD_REQUEST.into_response();
                res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("text/html"));
                return Ok(res);
            };
            let message = claims.get("org.imsglobal.lti.message");
            for key in ["custom", "ext"] {
                let value = message.and_then(|m| m.get(key)).unwrap_or(&Value::Null);
                if !value.is_object() && !value.is_array() {
                    return Err(Fallback::raised("NoMethodError",
                        format!("undefined method 'each' for {}", super::schema::receiver(value))));
                }
            }
        }
        pending_nonce = signed_message(&r).await?;
        if pending_nonce.is_none() {
            if !env.is_empty() && r.ctx.login.is_some() && r.html_format {
                let wrap = Box::new(move |mut page: Page| {
                    page.env.extend(env);
                    page.js_env_from_view = false;
                    page
                });
                return crate::routes::groups_collab::pages::render_unauthorized_no_context_wrap(&r, &shell, &parts.headers, wrap).await;
            }
            return Err(Fallback::unauthorized_at(denied));
        }
        let data = r.params.get("data").and_then(|v| super::crypto::decode_canvas_jwt(v, r.ctx.clock.now(), false).ok());
        if !data.as_ref().is_some_and(|d| {
            d.get("content_item_id").and_then(Value::as_str) == Some(id)
                && d.get("oauth_consumer_key").and_then(Value::as_str) == r.params.get("oauth_consumer_key")
        }) {
            if let Some(nonce) = pending_nonce {
                nonce.consume()?;
            }
            return Err(Fallback::unauthorized_at(denied));
        }
    }
    let mut frame = super::authorize::ParentFrame::default();
    let parent_origin = super::authorize::resolve_parent_frame_origin(&mut frame, &r.ctx, r.params.get("parent_frame_context")).await?;
    let mut messages = Map::new();
    if let Some(ref o) = parent_origin {
        env.insert("DEEP_LINKING_POST_MESSAGE_ORIGIN".into(), json!(o));
    }
    for k in ["lti_msg", "lti_log", "lti_errormsg", "lti_errorlog"] {
        let v = param_if_set(&r, k);
        if v != Value::Bool(false) {
            messages.insert(k.into(), v);
        }
    }
    env.insert("retrieved_data".into(), retrieved);
    env.insert("lti_response_messages".into(), Value::Object(messages));
    env.insert("service".into(), json!(service));
    env.insert("service_id".into(), id.map_or(Value::Null, |i| json!(i)));
    for (k, p) in [("message", "lti_msg"), ("log", "lti_log"), ("error_message", "lti_errormsg"), ("error_log", "lti_errorlog")] {
        env.insert(k.into(), param_if_set(&r, p));
    }

    if !r.html_format {
        // `success.html.erb` only: `ActionController::MissingExactTemplate`
        let at = match layout.as_ref() {
            Some(l) => l.error_at(),
            None => ErrorAt { no_context: true, login_no_store: true, ..ErrorAt::default() },
        };
        return Err(Fallback::unknown_format_at(at));
    }
    let base = &shell.base_url;
    // `external_content_oembed_retrieve_url(url:, endpoint:, oembed_token:)`: keys sorted, nil dropped
    let mut q = format!("endpoint={}", cgi_escape("{{ endpoint }}"));
    if let Some(t) = &oembed_token {
        q.push_str(&format!("&amp;oembed_token={}", crate::redirect::html_escape(&cgi_escape(t))));
    }
    q.push_str(&format!("&amp;url={}", cgi_escape("{{ url }}")));
    let message = if hide_message {
        String::new()
    } else {
        " <h2 id=\"dialog_message\" style=\"color: #666; font-size: 24px;\">Retrieving Content...</h2>\n".to_string()
    };
    let content = format!(
        "{message}<a href=\"{base}/external_content/retrieve/oembed?{q}\"\n  id=\"oembed_retrieve_url\"\n  style=\"display: none;\">\n    &nbsp;\n</a>\n"
    );
    let mut p = Page { js_bundles: vec!["external_content_success"], env, no_headers: true, content, ..Page::default() };
    if let Some(ref o) = parent_origin {
        if super::authorize::valid_csp_frame_ancestor(o) {
            p.extra_frame_ancestors.push(o.clone());
        }
    }
    let signed = pending_nonce.is_some();
    if let Some(nonce) = pending_nonce && !nonce.consume()? {
        return Err(Fallback::unauthorized_at(denied));
    }
    let p = match layout {
        Some(l) => l.wrap(p),
        None => p,
    };
    let response = page::render(&r, &shell, p).await;
    let response = if signed { response.map_err(Fallback::after_write)? } else { response? };
    frame.finish(&r.ctx, &parts).await?;
    Ok(response)
}

/// `params.merge(path_parameters)`: Rails adds the route's parameters last.
fn add_path_params(data: &mut Map<String, Value>, ctx: Ctx, cid: Option<&str>, service: &str, id: Option<&str>) {
    data.insert("controller".into(), json!("external_content"));
    data.insert("action".into(), json!("success"));
    if let (Some(k), Some(c)) = (ctx.key(), cid) {
        data.insert(k.into(), json!(c));
    }
    data.insert("service".into(), json!(service));
    if let Some(i) = id {
        data.insert("id".into(), json!(i));
    }
}

/// `URI.parse(url).to_s`, for a URL that parses to itself. A URL with no
/// scheme becomes `"http://"` (the action prefixes a nil `value`); a byte
/// RFC 3986 allows nowhere raises `URI::InvalidURIError`, rescued to nil.
fn normalize_url(url: &str) -> Option<String> {
    let plain = url.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b));
    if !plain {
        return None;
    }
    let scheme_end = url.find(':');
    let has_scheme = scheme_end.is_some_and(|i| {
        i > 0
            && url.as_bytes()[0].is_ascii_alphabetic()
            && url[..i].bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    });
    if has_scheme {
        // `URI::MailTo` checks its parts; any other opaque URL prints as given
        if !url.contains("://") && url[..url.find(':').unwrap_or(0)].eq_ignore_ascii_case("mailto") {
            let addresses = url[7..].split('?').next().unwrap_or_default();
            if !addresses.is_empty() && addresses.split(',').any(|address| {
                !address.split_once('@').is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty() && !domain.contains('@'))
            }) {
                return None;
            }
        }
        return Some(url.to_string());
    }
    Some("http://".into())
}

/// `@context` and its layout for `external_tool_dialog` (`get_context`).
struct ContextLayout {
    kind: &'static str,
    id: i64,
    wrap_fn: Box<dyn FnOnce(Page) -> Page + Send>,
}

impl ContextLayout {
    fn wrap(self, p: Page) -> Page {
        let mut page = (self.wrap_fn)(p);
        // the layout shows no left side without headers
        page.tabs = None;
        page
    }

    fn error_at(&self) -> ErrorAt {
        // the 401 page renders before `js_env` (no cookie consent script)
        ErrorAt { ctx: Some((self.kind, self.id)), js_env_from_view: true, login_no_store: true, ..ErrorAt::default() }
    }
}

/// `get_context` for the dialog: `None` without a context segment.
async fn context_layout(r: &Req, shell: &Shell, ctx: Ctx, cid: Option<&str>) -> Result<Option<ContextLayout>, Fallback> {
    let Some(raw) = cid else {
        return Ok(None);
    };
    let pool = r.ctx.app.db.default_pool();
    let not_found = || Fallback::not_found_at(ErrorAt::default());
    // `get_context`'s `api_find`, then the context's own scope
    let layout = match ctx {
        Ctx::Course => {
            let id = crate::api::find::course_id_in(&r.ctx, raw).await?.ok_or_else(not_found)?;
            // `Course.active`
            let state = canvas_db::lti_rows::find_course(pool, id).await?.map(|c| c.workflow_state);
            if state.is_none_or(|s| s == "deleted") {
                return Err(not_found());
            }
            let c = page::CourseShell::load_any_root(r, shell, id, &[]).await?;
            ContextLayout { kind: "Course", id, wrap_fn: Box::new(move |p| c.page(p)) }
        }
        Ctx::Group => {
            let id = crate::api::find::group_id(&r.ctx, raw).await?.ok_or_else(not_found)?;
            let state = canvas_db::lti_rows::find_group(pool, id).await?.map(|g| g.workflow_state);
            if state.is_none_or(|s| s == "deleted") {
                return Err(not_found());
            }
            let g = page::GroupShell::load_any_root(r, shell, id, &[]).await?;
            ContextLayout { kind: "Group", id, wrap_fn: Box::new(move |p| g.page(p)) }
        }
        Ctx::Account => {
            let id = crate::api::find::account_id(&r.ctx, raw).await?.ok_or_else(not_found)?;
            let state = canvas_db::lti_rows::find_account(pool, id).await?.map(|a| a.workflow_state);
            if state.is_none_or(|s| s == "deleted") {
                return Err(not_found());
            }
            let a = page::AccountShell::load_any_root(r, shell, id, &[]).await?;
            ContextLayout { kind: "Account", id, wrap_fn: Box::new(move |p| a.page(p)) }
        }
        Ctx::User => {
            let me = r.ctx.login.as_ref().map(|l| l.user.id);
            let id = crate::api::find::user_id(pool, r.ctx.domain_root_account.id, me, raw).await?.ok_or_else(not_found)?;
            let user = canvas_db::lti_rows::find_active_user_by_id(pool, id).await?.ok_or_else(not_found)?;
            let name = user.short_name.filter(|s| !s.is_empty()).or(user.name).unwrap_or_default();
            let current = super::launches::user_context(r, shell, id);
            let about = format!("{}/about/{id}", shell.base_url);
            ContextLayout {
                kind: "User", id,
                wrap_fn: Box::new(move |p| Page {
                    crumbs: vec![page::nav::Crumb::link(name, about)],
                    user_current_context: current,
                    context_asset: Some(format!("user_{id}")),
                    context_features: Some([false, false]),
                    context_in_env: true,
                    ..p
                }),
            }
        }
        Ctx::None => return Ok(None),
    };
    Ok(Some(layout))
}

/// `Lti::ContentItemConverter.convert_resource_selection` of
/// `params.permit(url text title return_type content_type height width)`.
fn resource_selection_item(r: &Req, params: &Map<String, Value>, ctx: Ctx, layout: Option<&ContextLayout>) -> Result<Value, Fallback> {
    let s = |k: &str| params.get(k).and_then(Value::as_str);
    let rt = s("return_type");
    let image_mime = |url: Option<&str>| -> &'static str {
        let ext = url
            .and_then(|u| u.split(['?', '#']).next())
            .and_then(|p| p.rsplit_once('.'))
            .map(|(_, e)| e.to_ascii_lowercase());
        match ext.as_deref() {
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            Some("svg") => "image/svg+xml",
            Some("bmp") => "image/bmp",
            Some("ico") => "image/vnd.microsoft.icon",
            Some("tif" | "tiff") => "image/tiff",
            _ => "image",
        }
    };
    let (target, media, ty): (&str, Option<&str>, &str) = match rt {
        Some("lti_launch_url") => ("frame", Some("application/vnd.ims.lti.v1.ltilink"), "LtiLinkItem"),
        Some("image_url") => ("embed", Some(s("content_type").unwrap_or_else(|| image_mime(s("url")))), "ContentItem"),
        Some("file") => ("download", s("content_type"), "FileItem"),
        Some("rich_content") => ("embed", Some("text/html"), "ContentItem"),
        _ => (if rt == Some("iframe") { "iframe" } else { "window" }, Some("text/html"), "ContentItem"),
    };
    let mut item = Map::new();
    for k in ["text", "title", "url"] {
        if let Some(v) = s(k) {
            item.insert(k.into(), json!(v));
        }
    }
    let mut placement_advice = Map::new();
    if let Some(h) = s("height").filter(|v| !v.is_empty()) {
        placement_advice.insert("displayHeight".into(), json!(h));
    }
    if let Some(w) = s("width").filter(|v| !v.is_empty()) {
        placement_advice.insert("displayWidth".into(), json!(w));
    }
    placement_advice.insert("presentationDocumentTarget".into(), json!(target));
    item.insert("placementAdvice".into(), Value::Object(placement_advice));
    if let Some(m) = media {
        item.insert("mediaType".into(), json!(m));
    }
    item.insert("@type".into(), json!(ty));
    if let Some(u) = s("url") {
        item.insert("@id".into(), json!(u));
    }
    if ty == "LtiLinkItem" {
        let url = canvas_url(r, ctx, layout, s("url"), false)?;
        item.insert("canvasURL".into(), json!(url));
    }
    Ok(Value::Object(item))
}

fn canvas_url(r: &Req, ctx: Ctx, layout: Option<&ContextLayout>, url: Option<&str>, borderless: bool) -> Result<String, Fallback> {
    let mut query = Vec::new();
    if borderless {
        query.push("display=borderless".into());
    }
    let data = match (url, r.params.get("data")) {
        (None, Some(raw)) => super::crypto::decode_canvas_jwt(raw, r.ctx.clock.now(), false).map_err(|e| {
            let (class, message) = e.rails_category_and_message();
            Fallback::raised(class, message.into())
        })?,
        _ => Map::new(),
    };
    if let Some(u) = url.or_else(|| data.get("default_launch_url").and_then(Value::as_str)) {
        query.push(format!("url={}", cgi_escape(u)));
    }
    let Some(l) = layout else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'url_context_class' for class NilClass".into()));
    };
    let segment = match ctx {
        Ctx::Course => "courses",
        Ctx::Group => "groups",
        Ctx::Account => "accounts",
        Ctx::User | Ctx::None => return Err(Fallback::raised("NoMethodError",
            "undefined method 'retrieve_user_external_tools_path' for an instance of ExternalContentController".into())),
    };
    let mut path = format!("/{segment}/{}/external_tools/retrieve", l.id);
    if !query.is_empty() {
        path.push('?');
        path.push_str(&query.join("&"));
    }
    Ok(path)
}

/// Message.generate receives request.POST. ContentItemContainer converts
/// @graph to IMS models, preserving unknown fields ahead of known ones.
fn message_items(r: &Req, ctx: Ctx, layout: Option<&ContextLayout>) -> Result<Value, Fallback> {
    if r.params.get("lti_message_type") != Some("ContentItemSelection") {
        return Err(Fallback::raised("NoMethodError",
            "undefined method 'content_items' for an instance of IMS::LTI::Models::Messages::Message".into()));
    }
    let Some(raw) = r.params.get("content_items") else {
        return Err(Fallback::nil_method("map"));
    };
    let container: Value = serde_json::from_str(raw)
        .or_else(|_| serde_json::from_str(&super::crypto::oauth_unescape(raw)))
        .map_err(|err| Fallback::raised("JSON::ParserError", err.to_string()))?;
    let graph = container.get("@graph").and_then(Value::as_array).ok_or_else(|| Fallback::nil_method("map"))?;
    let mut items = Vec::with_capacity(graph.len());
    for node in graph {
        let mut raw = node.as_object().cloned()
            .ok_or_else(|| Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()))?;
        let mut fields = Map::new();
        let ty = raw.get("@type").and_then(Value::as_str).unwrap_or("ContentItem").to_string();
        for k in ["text", "title", "url", "confirmUrl", "custom", "icon", "placementAdvice", "thumbnail"] {
            if let Some(v) = raw.shift_remove(k).filter(|v| !v.is_null()) {
                fields.insert(k.into(), v);
            } else if k == "placementAdvice" {
                fields.insert(k.into(), json!({"displayHeight":600,"displayWidth":800,"presentationDocumentTarget":"default"}));
            }
        }
        raw.entry("@type").or_insert(json!(ty));
        for k in ["mediaType", "@type", "@id", "copyAdvice", "expiresAt"] {
            if let Some(v) = raw.shift_remove(k).filter(|v| !v.is_null()) {
                fields.insert(k.into(), v);
            }
        }
        if ty == "LtiLinkItem" {
            let target = fields["placementAdvice"].get("presentationDocumentTarget").and_then(Value::as_str);
            let url = canvas_url(r, ctx, layout, fields.get("url").and_then(Value::as_str), matches!(target, Some("iframe" | "window")))?;
            fields.insert("canvasURL".into(), json!(url));
        }
        raw.extend(fields);
        items.push(Value::Object(raw));
    }
    Ok(Value::Array(items))
}

struct SignedNonce {
    key: String,
    timestamp: i64,
    now: i64,
}

impl SignedNonce {
    fn consume(self) -> Result<bool, Fallback> {
        super::ims_services::check_and_store_nonce_redis(&self.key, self.timestamp, 600, self.now)
    }
}

/// IMS::LTI::Services::MessageAuthenticator signs the original URL and the
/// supplied GET + POST parameters, before normalize_deprecated_data!.
async fn signed_message(r: &Req) -> Result<Option<SignedNonce>, Fallback> {
    use super::crypto;
    let get = |key| r.params.get(key);
    let (Some(key), Some(nonce), Some(ts)) = (get("oauth_consumer_key"), get("oauth_nonce"), get("oauth_timestamp")) else {
        return Ok(None);
    };
    if get("lti_version").map(str::trim) != Some("LTI-1p0") {
        return Ok(None);
    }
    let Some(secret) = canvas_db::lti_gates_rows::message_secret(r.ctx.app.db.default_pool(), key).await? else {
        return Ok(None);
    };
    let original = format!("{}{}", r.base_url(), r.fullpath);
    let Some((url, mut params)) = crypto::split_oauth_url(&original) else {
        return Ok(None);
    };
    let signed_nonce = SignedNonce {
        key: format!("lti_nonce__{key}_{nonce}"),
        timestamp: crate::api::paginate::ruby_to_i(ts),
        now: r.ctx.clock.now().timestamp(),
    };
    // IMS::LTI::Services::MessageAuthenticator#valid_jwt? verifies the
    // signature and compares normalized audiences without the fragment.
    if let Some(token) = get("jwt") {
        let jwt = match crypto::verify_jwt_hmac(token, &secret) {
            Ok(claims) => claims,
            Err(crypto::JwtError::VerificationFailed) => return Ok(None),
            Err(e) => {
                let (class, msg) = e.rails_category_and_message();
                return Err(Fallback::raised(class, msg.into()));
            }
        };
        let audience = jwt.get("aud").and_then(Value::as_str).and_then(crypto::split_oauth_url);
        return Ok((audience == Some((url, params))).then_some(signed_nonce));
    }
    let Some(signature) = get("oauth_signature") else { return Ok(None) };
    if get("oauth_signature_method") != Some("HMAC-SHA1") {
        return Ok(None);
    }
    for (k, value) in r.params.tree_json() {
        let Value::String(v) = value else { return Ok(None) };
        params.push((k, v));
    }
    if !r.params.has("oauth_version") {
        params.push(("oauth_version".into(), "1.0".into()));
    }
    let (_, expected) = crypto::oauth_hmac_sha1_sign("POST", &url, &params, &secret, "");
    if !crypto::constant_time_eq(expected.as_bytes(), signature.as_bytes()) {
        return Ok(None);
    }
    Ok(Some(signed_nonce))
}
