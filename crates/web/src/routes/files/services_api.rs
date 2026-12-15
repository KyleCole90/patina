//! `services_api#rce_config` (`GET /api/v1/services/rce_config`) and
//! `services_api#start_kaltura_session` without a Kaltura plugin (API and
//! `/dashboard/comment_session`).
//!
//! `rce_config` is a projection of the page `js_env` for `@context` (none, or
//! a course from `course_id`). A Kaltura session needs the Kaltura client,
//! which the test setup doesn't have, so a logged-in request goes to Rails.

use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::rce::{RceContext, RceInputs, apply_rcs_test_host, insert_rce_js_env};
use crate::page::{self, CourseShell, Page, Req, Shell};

/// Rights `rce_js_env` reads on a course.
const COURSE_RIGHTS: &[&str] = &["manage_files_add", "manage_files_edit", "read_as_admin"];

/// With no Kaltura plugin settings, `CanvasKaltura::ClientV3.new` raises
/// `NoMethodError` on the nil config: an `ErrorReport` and the API's 500.
pub(super) async fn start_kaltura_session(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    api::serve(app, Request::from_parts(parts, axum::body::Body::from(bytes)), |call| async move {
        if call.ctx.login.is_none() {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        let pool = call.ctx.app.db.default_pool();
        if let Some(cfg) = super::media_objects::kaltura_config(pool).await? {
            return session_json(&call, &cfg).await;
        }
        let act = crate::rescue::Action {
            controller: "services_api",
            action: "start_kaltura_session",
            path_params: &[],
            format_json: true,
            context: None,
        };
        let raised = crate::rescue::Raised {
            class: "NoMethodError",
            message: "undefined method '[]' for nil",
        };
        crate::rescue::api_error(&call, &facts, &act, &raised).await
    })
    .await
}

/// `POST /dashboard/comment_session`: the same action on a page route, so
/// `require_user` sends a visitor to the login page and the `NoMethodError`
/// renders the 500 page (JSON for an XHR).
pub(super) async fn comment_session(State(app): State<AppState>, req: Request) -> Response {
    crate::api::serve(app, req, |call| async move {
        // `require_user`
        if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let pool = call.ctx.app.db.default_pool();
        if let Some(cfg) = super::media_objects::kaltura_config(pool).await? {
            return session_json(&call, &cfg).await;
        }
        // `CanvasKaltura::ClientV3.config` is nil without the plugin
        Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()))
    })
    .await
}

impl super::media_objects::KalturaConfig {
    /// Public settings shared by inst_env and the upload session.
    pub(crate) fn public_settings(&self) -> Result<Map<String, Value>, Fallback> {
        let mut setting = Map::new();
        for k in [
            "domain", "resource_domain", "rtmp_domain", "protocol", "partner_id", "subpartner_id", "player_ui_conf",
            "player_cache_st", "kcw_ui_conf", "upload_ui_conf", "max_file_size_bytes", "do_analytics", "hide_rte_button",
            "js_uploader",
        ] {
            if k == "max_file_size_bytes" {
                // `ClientV3.config` defaults it to 510 MB unless positive
                let v = self.json(k)?;
                let positive = match &v {
                    Value::Number(n) => n.as_f64().is_some_and(|f| f.trunc() > 0.0),
                    Value::String(s) => crate::api::paginate::ruby_to_i(s) > 0,
                    _ => false,
                };
                setting.insert(k.into(), if positive { v } else { json!(510 * 1024 * 1024) });
            } else if self.has_key(k) {
                setting.insert(k.into(), self.json(k)?);
            }
        }
        Ok(setting)
    }
}

/// `start_kaltura_session` with Kaltura configured: a user session for
/// `"#{user.id}_#{root_account.id}"`, and the upload settings on request.
async fn session_json(call: &Call, cfg: &super::media_objects::KalturaConfig) -> Result<Response, Fallback> {
    let login = call.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?;
    let root = &call.ctx.domain_root_account;
    let uid = format!("{}_{}", login.user.id, root.id);
    let mut client = super::kaltura::Client::new(&call.ctx, cfg)?;
    let ks = client.start_session(super::kaltura::SessionType::User, Some(&uid)).await?;
    let Some(ks) = ks.filter(|k| !k.contains("START_SESSION_ERROR")) else {
        return Err(Fallback::raised("RuntimeError", "Kaltura session failed to generate".into()));
    };
    let mut hash = Map::new();
    hash.insert("ks".into(), json!(ks));
    hash.insert("subp_id".into(), cfg.json("subpartner_id")?);
    hash.insert("partner_id".into(), cfg.json("partner_id")?);
    hash.insert("uid".into(), json!(uid));
    hash.insert("serverTime".into(), json!(call.ctx.clock.now().timestamp()));
    if crate::routes::submissions::value_to_boolean(call.params.get("include_upload_config")) {
        let mut setting = cfg.public_settings()?;
        let protocol = match setting.get("protocol") {
            Some(Value::Null | Value::Bool(false)) | None => call.origin.split("://").next().unwrap_or("http").to_string(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => cfg.interp("protocol")?,
        };
        let domain = cfg.interp("domain")?;
        let base = format!("{protocol}://{domain}/index.php/partnerservices2");
        setting.insert("uploadUrl".into(), json!(format!("{base}/upload")));
        setting.insert("entryUrl".into(), json!(format!("{base}/addEntry")));
        setting.insert("uiconfUrl".into(), json!(format!("{base}/getuiconf")));
        let pool = call.ctx.app.db.default_pool();
        let user_uuid = canvas_db::users_rows::user_uuid(pool, login.user.id).await?.unwrap_or_default();
        let root_uuid = canvas_db::accounts::uuid(pool, root.id).await?.unwrap_or_default();
        let enc = |v: &str| form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
        setting.insert("partner_data".into(), json!(format!("root_account_uuid={}&user_uuid={}", enc(&root_uuid), enc(&user_uuid))));
        hash.insert("kaltura_setting".into(), Value::Object(setting));
    }
    Ok(call.json(Value::Object(hash)))
}

pub(super) async fn rce_config(State(app): State<AppState>, req: Request) -> Response {
    let (host, scheme, accept_language, user_agent, cdn, path, fullpath) = {
        let h = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        (
            h("host").unwrap_or_else(|| "localhost".into()),
            h("x-forwarded-proto").unwrap_or_else(|| "http".into()),
            h("accept-language"),
            h("user-agent"),
            h("x-canvas-test-cdn-host"),
            req.uri().path().to_string(),
            req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default(),
        )
    };
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        let Call { mut ctx, params, enc, .. } = call;
        // an access token (checked by `api::serve`) reads the same `js_env`; the
        // shell only refuses tokens because a page needs the session
        if let Some(login) = ctx.login.as_mut() {
            login.source = crate::Source::Session;
        }
        let test_host = ctx.test_host.clone();
        let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host: cdn, html_format: true };
        match build(&req).await? {
            Ok(v) => Ok(enc.render(axum::http::StatusCode::OK, v)),
            Err(e) => Ok(e.render(enc)),
        }
    })
    .await
}

async fn build(req: &Req) -> Result<Result<Value, ApiError>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shell = Shell::load(req).await?;
    let course = match req.params.get("course_id") {
        None => None,
        Some(raw) => {
            // get_context's `api_find`
            let Some(id) = crate::api::find::course_id_in(&req.ctx, raw).await? else {
                return Ok(Err(ApiError::NotFound));
            };
            if canvas_db::page_env_store::course_env(pool, id).await?.is_none() {
                return Ok(Err(ApiError::NotFound));
            }
            // `get_context` from the `course_id` query param: `@context_enrollment`
            req.ctx.note_course_activity(id).await?;
            Some(CourseShell::load(req, &shell, id, COURSE_RIGHTS).await?)
        }
    };
    // `inst_env`'s `kalturaSettings`: only a context that `allow_media_comments?`
    let hide_rte_button = match (&course, super::media_objects::kaltura_config(pool).await?) {
        (Some(_), Some(cfg)) => match cfg.json("hide_rte_button")? {
            Value::Null | Value::Bool(false) => json!(false),
            v => v,
        },
        _ => json!(false),
    };
    let mut user_context = None;
    let (page, rce_context) = if let Some(c) = course {
        let rce = RceContext::Course {
            account_id: c.course.account_id,
            can_upload_files: c.can("manage_files_add"),
            can_edit_files: c.can("manage_files_edit"),
            read_as_admin: c.can("read_as_admin"),
            files_tab_enabled: c.tab_enabled(page::nav::TAB_FILES),
        };
        (c.page(Page::default()), rce)
    } else if let Some(raw) = req.params.get("account_id") {
        let Some(id) = api::find::account_id(&req.ctx, raw).await? else { return Ok(Err(ApiError::NotFound)) };
        if !canvas_db::files_store::find_account(pool, id).await?.is_some_and(|a| a.workflow_state != "deleted") {
            return Ok(Err(ApiError::NotFound));
        }
        let account = page::AccountShell::load_or_site_admin(req, &shell, id, COURSE_RIGHTS).await?;
        let rce = RceContext::Account {
            account_id: id,
            can_upload_files: account.can("manage_files_add"),
            can_edit_files: account.can("manage_files_edit"),
        };
        (account.page(Page::default()), rce)
    } else if let Some(raw) = req.params.get("group_id") {
        let Some(id) = api::find::group_id(&req.ctx, raw).await? else { return Ok(Err(ApiError::NotFound)) };
        if !canvas_db::files_store::find_group(pool, id).await?.is_some_and(|g| g.workflow_state != "deleted") {
            return Ok(Err(ApiError::NotFound));
        }
        let group = page::GroupShell::load(req, &shell, id, COURSE_RIGHTS).await?;
        let rce = group.rce_context();
        (group.page(Page::default()), rce)
    } else if let Some(raw) = req.params.get("user_id") {
        let Some(id) = api::find::user_id(pool, req.ctx.domain_root_account.id, req.ctx.user_id(), raw).await? else {
            return Ok(Err(ApiError::NotFound));
        };
        if !canvas_db::files_store::find_user(pool, id).await?.is_some_and(|u| u.workflow_state != "deleted") {
            return Ok(Err(ApiError::NotFound));
        }
        user_context = Some(id);
        (Page::default(), RceContext::User)
    } else {
        (Page::default(), RceContext::None)
    };
    let mut env: Map<String, Value> = page::json_env(req, &shell, page.context.as_ref()).await?;
    if let Some(id) = user_context {
        env.insert("context_asset_string".into(), json!(format!("user_{id}")));
    }
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: rce_context,
            account_chain: None,
        },
    )
    .await?;
    // User#set_policy grants both file management rights to the owner.
    if user_context.is_some() && user_context == req.ctx.user_id() {
        env.insert("RICH_CONTENT_CAN_UPLOAD_FILES".into(), json!(true));
        env.insert("RICH_CONTENT_CAN_EDIT_FILES".into(), json!(true));
    }
    apply_rcs_test_host(req, &shell, page.context.as_ref(), &mut env).await?;

    let base_url = format!("{}://{}", req.scheme, shell.default_host);
    let with_base = |v: &Value| -> Value {
        match v.as_str() {
            Some(s) => json!(format!("{base_url}{s}")),
            None => Value::Null,
        }
    };
    let urls = |k: &str| -> Value {
        Value::Array(env.get(k).and_then(Value::as_array).map(|a| a.iter().map(with_base).collect()).unwrap_or_default())
    };
    let get = |k: &str| env.get(k).cloned().unwrap_or(Value::Null);
    let locales = env.get("LOCALES").and_then(Value::as_array).cloned().unwrap_or_else(|| vec![json!("en")]);
    let features: Map<String, Value> = env
        .get("FEATURES")
        .and_then(Value::as_object)
        .map(|f| f.iter().map(|(k, v)| (k.clone(), json!(truthy(v)))).collect())
        .unwrap_or_default();
    Ok(Ok(json!({
        "RICH_CONTENT_APP_HOST": get("RICH_CONTENT_APP_HOST"),
        "RICH_CONTENT_CAN_UPLOAD_FILES": get("RICH_CONTENT_CAN_UPLOAD_FILES"),
        "RICH_CONTENT_INST_RECORD_TAB_DISABLED": get("RICH_CONTENT_INST_RECORD_TAB_DISABLED"),
        "RICH_CONTENT_FILES_TAB_DISABLED": get("RICH_CONTENT_FILES_TAB_DISABLED"),
        "RICH_CONTENT_CAN_EDIT_FILES": get("RICH_CONTENT_CAN_EDIT_FILES"),
        "K5_SUBJECT_COURSE": get("K5_SUBJECT_COURSE"),
        "K5_HOMEROOM_COURSE": get("K5_HOMEROOM_COURSE"),
        "context_asset_string": get("context_asset_string"),
        "DEEP_LINKING_POST_MESSAGE_ORIGIN": get("DEEP_LINKING_POST_MESSAGE_ORIGIN"),
        "current_user_id": get("current_user_id"),
        "disable_keyboard_shortcuts": get("disable_keyboard_shortcuts"),
        "rce_auto_save_max_age_ms": get("rce_auto_save_max_age_ms"),
        "editorButtons": page.editor_buttons,
        "kalturaSettings": { "hide_rte_button": hide_rte_button },
        "LOCALES": locales,
        "LOCALE": locales[0],
        "active_brand_config_json_url": with_base(&get("active_brand_config_json_url")),
        "url_for_high_contrast_tinymce_editor_css": urls("url_for_high_contrast_tinymce_editor_css"),
        "url_to_what_gets_loaded_inside_the_tinymce_editor_css": urls("url_to_what_gets_loaded_inside_the_tinymce_editor_css"),
        "FEATURES": features,
        "LTI_LAUNCH_FRAME_ALLOWANCES": get("LTI_LAUNCH_FRAME_ALLOWANCES"),
    })))
}

/// Ruby's `!!v`.
fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}
