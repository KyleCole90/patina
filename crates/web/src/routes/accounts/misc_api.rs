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
        let account = crate::page::brand::viewer_account(&call.ctx).await?;
        let mut res = brand_json_redirect(&call, account).await?;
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
        brand_json_redirect(&call, account.id).await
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
        brand_json_redirect(&call, course.account_id).await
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

/// `redirect_to active_brand_config_url("json")` for the selected account.
async fn brand_json_redirect(call: &Call, account: i64) -> Outcome {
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
    let domain = Target::existing(&env, ContextRef::Account(ctx.domain_root_account.id)).await?;
    let k12 = env.feature_enabled(&domain, "k12").await?;
    let brand = crate::page::brand::resolve(ctx, account, crate::site_admin::id(ctx).await?, high_contrast, k12).await?.active;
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
