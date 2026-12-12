//! The `before_action` chains of LTI API controllers whose actions Rust
//! doesn't serve yet: `require_user`, the account or course, the root
//! account and feature-flag checks, and `require_context_with_permission`.
//! A request that passes every check goes to Rails under the action's name.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;

use super::{ContextKind, Env, Outcome, path_id};
use crate::api::{self, ApiError, Fallback};

/// `require_context_with_permission`: for JSON `render_json_unauthorized`
/// (403 for a user, without `render_unauthorized_action`'s cache headers);
/// for HTML a flash and a redirect to the dashboard.
pub(super) fn refuse_permission(e: &Env<'_>, json: bool) -> Outcome {
    if !json {
        if e.user_id().is_none() { return Err(Fallback::LOGIN_REQUIRED); }
        let msg = crate::i18n::t("en", "application.errors.permission_denied",
            "You don't have permission to access that page", &[]);
        return crate::routes::auth::session_cookie::flash_redirect(
            &e.call.ctx, &format!("{}/", e.call.origin), "error", &msg, false);
    }
    if e.user_id().is_none() {
        return e.render(ApiError::Unauthenticated);
    }
    Ok(e.call.enc.render(
        StatusCode::FORBIDDEN,
        json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}),
    ))
}

fn refuse(e: &Env<'_>, json: bool) -> Outcome {
    refuse_permission(e, json)
}

/// `require_user` on the API: a 401 cached `no-cache` (unlike the
/// `no-store` one of [`super::require_user`]'s controllers).
pub(super) fn require_login(call: &api::Call) -> Option<Response> {
    call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).is_none().then(|| call.error(ApiError::Unauthenticated))
}

/// `ApiRouteSet` routes default to the JSON format whatever the `Accept`.
pub(super) fn api_json(req: &Request) -> bool {
    req.uri().path().starts_with("/api/") || crate::routes::inbox::wants_json(req)
}

/// `require_account_context` (`api_find(Account.active, ...)`).
async fn account(e: &Env<'_>, raw: &str) -> Result<Result<canvas_db::lti_rows::AccountRow, Response>, Fallback> {
    match e.find_account(path_id(raw)?).await? {
        Some(a) => Ok(Ok(a)),
        None => Ok(Err(e.render(ApiError::NotFound)?)),
    }
}

/// Which registration-family checks an action runs after the account.
#[derive(Clone, Copy)]
pub(super) enum Family {
    /// `Lti::RegistrationsController`: sub-accounts need a flag; some
    /// actions need their own flag (404 in `render_error`'s shape).
    Registrations(Option<&'static str>),
    /// `Registrations` for an action that serves sub-accounts too:
    /// `require_root_account_instrumented_or_sub_account_and_feature_flag`
    /// lets one through under `canvas_apps_sub_account_access`.
    RegistrationsAnyAccount(Option<&'static str>),
    /// `Lti::ContextControlsController` and `Lti::DeploymentsController`:
    /// a root account, then `lti_registrations_next` (404 `{error:}`).
    Controls,
    /// `Lti::AssetProcessorTiiMigrationsApiController`: the permission,
    /// then `require_feature_enabled` (`not_found`).
    TiiMigrations { root: bool },
}

/// The account `before_action`s of `family`'s controllers.
pub(super) async fn account_checks<'a>(
    call: &'a api::Call,
    json: bool,
    raw_account: &str,
    family: Family,
) -> Result<Gate<'a, canvas_db::lti_rows::AccountRow>, Fallback> {
    if let Some(err) = require_login(call) {
        return Ok(Gate::Done(err));
    }
    let e = Env::new(call).await?;
    let acc = match account(&e, raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(Gate::Done(res)),
    };
    let root = acc.is_root();
    let root_id = if root { acc.id } else { acc.root_account_id.unwrap_or(acc.id) };
    let done = |r: Outcome| -> Result<Gate<'a, canvas_db::lti_rows::AccountRow>, Fallback> { Ok(Gate::Done(r?)) };
    match family {
        Family::Registrations(flag) | Family::RegistrationsAnyAccount(flag) => {
            if !root {
                // `raise ActiveRecord::RecordNotFound`
                if !e.account_flag(root_id, "canvas_apps_sub_account_access").await? {
                    return done(e.render(ApiError::NotFound));
                }
            }
            if let Some(flag) = flag {
                if !e.account_flag(root_id, flag).await? {
                    return done(Ok(e.call.enc.render(
                        StatusCode::NOT_FOUND,
                        json!({"errors": [{"code": "not_found", "message": "The specified resource does not exist."}]}),
                    )));
                }
            }
            let acc = ContextKind::Account(acc);
            if !e.grants_context(&acc, "manage_lti_registrations").await? {
                return done(refuse(&e, json));
            }
            let ContextKind::Account(acc) = acc else { unreachable!() };
            if !root && matches!(family, Family::Registrations(_)) {
                return done(Ok(e.call.enc.render(
                    StatusCode::FORBIDDEN,
                    json!({"errors": "sub-accounts can only view registrations"}),
                )));
            }
            Ok(Gate::Pass(e, acc))
        }
        Family::Controls => {
            if !root {
                return done(e.render(ApiError::NotFound));
            }
            if !e.account_flag(acc.id, "lti_registrations_next").await? {
                return done(Ok(e.call.enc.render(StatusCode::NOT_FOUND, json!({"error": "The specified resource does not exist."}))));
            }
            let acc = ContextKind::Account(acc);
            if !e.grants_context(&acc, "manage_lti_registrations").await? {
                return done(refuse(&e, json));
            }
            let ContextKind::Account(acc) = acc else { unreachable!() };
            Ok(Gate::Pass(e, acc))
        }
        Family::TiiMigrations { root: need_root } => {
            if need_root && !root {
                return done(e.render(ApiError::NotFound));
            }
            if !e.grants_context(&ContextKind::Account(acc.clone()), "manage_lti_registrations").await? {
                return done(refuse(&e, json));
            }
            if !e.account_flag(root_id, "lti_asset_processor_tii_migration").await? {
                // `require_feature_enabled`: `not_found` raises `RoutingError`
                return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Account", acc.id, None)));
            }
            Ok(Gate::Pass(e, acc))
        }
    }
}

/// A before_action chain's outcome: the rows the action runs on, or the
/// response a filter already rendered.
pub(super) enum Gate<'a, T> {
    Pass(Env<'a>, T),
    Done(Response),
}

/// `let (e, row) = pass!(checks)`: returns a rendered [`Gate::Done`].
macro_rules! pass {
    ($gate:expr) => {
        match $gate {
            $crate::routes::lti::gates::Gate::Pass(e, row) => (e, row),
            $crate::routes::lti::gates::Gate::Done(res) => return Ok(res),
        }
    };
}
pub(super) use pass;

/// `Lti::ResourceLinksController`: the course, `manage_assignments_add`,
/// and for writes `manage_lti_add`.
pub(super) async fn course_checks<'a>(call: &'a api::Call, json: bool, raw_course: &str, write: bool) -> Result<Gate<'a, canvas_db::lti_rows::CourseRow>, Fallback> {
    if let Some(err) = require_login(call) {
        return Ok(Gate::Done(err));
    }
    let e = Env::new(call).await?;
    let cid = e.course_id(path_id(raw_course)?).await?;
    // `require_course_context`: `api_find(Course.active, ...)`
    let Some(c) = canvas_db::lti_rows::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted") else {
        return Ok(Gate::Done(e.render(ApiError::NotFound)?));
    };
    let ctx = ContextKind::Course(c);
    if !e.grants_context(&ctx, "manage_assignments_add").await? {
        return Ok(Gate::Done(refuse(&e, json)?));
    }
    if write && !e.grants_context(&ctx, "manage_lti_add").await? {
        return Ok(Gate::Done(refuse(&e, json)?));
    }
    let ContextKind::Course(c) = ctx else { unreachable!() };
    Ok(Gate::Pass(e, c))
}
