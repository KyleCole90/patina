//! `BrandConfigsApiController` (`show`, `show_context`) and
//! `AppCenterController#index`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use serde_json::json;

use super::{require_user, resolve_account, strip_json};
use crate::AppState;
use crate::api::{self, Call, Fallback, find};

type Outcome = Result<Response, Fallback>;

/// `GET /api/v1/brand_variables`: skips `require_user`, and allows any origin.
pub async fn brand_variables(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let root = call.ctx.domain_root_account.id;
        let mut res = brand_json_redirect(&call, root).await?;
        res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        Ok(res)
    })
    .await
}

/// `show_context` on an account: `require_user`, then `require_context`.
pub async fn account_brand_variables(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let account = match resolve_account(&call, &raw).await? {
            Ok(a) => a,
            Err(res) => return Ok(res),
        };
        let root = if account.parent_account_id.is_none() { account.id } else { account.root_account_id };
        brand_json_redirect(&call, root).await
    })
    .await
}

/// `show_context` on a course: `require_user`, then `require_context`.
pub async fn course_brand_variables(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let course = match active_course(&call, &raw).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        brand_json_redirect(&call, course.root_account_id).await
    })
    .await
}

/// `get_context`'s `api_find(Course.active, params[:course_id])`.
pub(super) async fn active_course(call: &Call, raw: &str) -> Result<Result<canvas_db::nav_tabs::NavCourse, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(id) = find::course_id(call, strip_json(raw)).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    match canvas_db::nav_tabs::course(pool, id).await? {
        Some(c) if c.workflow_state != "deleted" => Ok(Ok(c)),
        Some(_) => {
            find::deleted_course(&call.ctx)?;
            Err(Fallback::NOT_FOUND)
        }
        None => Err(Fallback::NOT_FOUND),
    }
}

/// `redirect_to active_brand_config_url("json")`. Every account below
/// `root` shares `root`'s brand config: [`crate::page::brand::resolve`]
/// refuses any other account with one. `Canvas::Cdn.config.host` is unset,
/// so the path is relative to the request.
async fn brand_json_redirect(call: &Call, root: i64) -> Outcome {
    let ctx = &call.ctx;
    let pool = ctx.app.db.default_pool();
    let env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(crate::site_admin::id(ctx).await?),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    // `@current_user&.prefers_high_contrast?`
    let high_contrast = match ctx.login.as_ref() {
        Some(l) => match Target::load(&env, ContextRef::User(l.user.id)).await? {
            Some(t) => env.feature_enabled(&t, "high_contrast").await?,
            None => false,
        },
        None => false,
    };
    let session_brand = ctx.session.as_ref().and_then(|s| s.brand_config.clone());
    let brand = crate::page::brand::resolve(pool, root, session_brand.as_ref().map(|m| m.as_deref()), high_contrast).await?;
    if brand.is_none() && !high_contrast {
        // `BrandConfig.k12_config if !brand_config && k12?`
        let domain_root = Target::load(&env, ContextRef::Account(ctx.domain_root_account.id)).await?;
        if let Some(t) = domain_root {
            if env.feature_enabled(&t, "k12").await? {
                return Err(Fallback("k12 brand config"));
            }
        }
    }
    let a = crate::page::assets::get().map_err(Fallback)?;
    let path = match &brand {
        Some(b) => b.url("json", &a.default_brand_md5),
        None => a.default_brand_url("json", high_contrast),
    };
    Ok(crate::redirect::found(&format!("{}{path}", call.origin)))
}

/// `app_center#index` on an account: `require_user`, then `require_context`.
pub async fn account_app_center(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        if let Err(res) = resolve_account(&call, &raw).await? {
            return Ok(res);
        }
        app_center_apps(&call).await
    })
    .await
}

/// `app_center#index` on a course: `require_user`, then `require_context`.
pub async fn course_app_center(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        if let Err(res) = active_course(&call, &raw).await? {
            return Ok(res);
        }
        app_center_apps(&call).await
    })
    .await
}

/// `AppCenter::AppApi#get_apps` answers `{}` unless the `app_center` plugin
/// is enabled; then Rails calls the app center service.
async fn app_center_apps(call: &Call) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::outcomes_rubrics_rows::plugin_settings_by_name(pool, "app_center").await?.is_some() {
        return Err(Fallback("app_center plugin configured"));
    }
    Ok(call.json(json!({})))
}
