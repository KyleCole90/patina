//! Route group `grading-config` (rust/docs/route-groups.md): grading
//! standards and schemes, grading periods and their sets, and the grading
//! standards / account grading settings HTML pages.

pub use canvas_web_core::routes::grading_config::*;
pub(crate) mod context;
mod pages;
mod period_writes;
mod periods;
mod standard_writes;
pub use standard_writes::regrade_affected_assignments;
mod standards;
mod used_locations;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{delete, get, patch, post, put};

use self::context::{Meta, Outcome, Which, load_context, missing_context};
use self::standard_writes::ControllerWrite;
use self::standards::SchemeRead;
use self::used_locations::Used;
use super::ported;
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/courses/{course_id}/grading_periods", ported(get(course_periods)))
        .route(
            "/api/v1/courses/{course_id}/grading_periods/{id}",
            ported(
                get(course_period)
                    .put(course_period_update)
                    .delete(course_period_destroy)
                    .post(course_period_method_override),
            ),
        )
        .route("/api/v1/accounts/{account_id}/grading_periods", ported(get(account_periods)))
        // a static segment wins over `{id}` here, where Rails' `:id` routes
        // take `batch_update` as an id for every other verb
        .route(
            "/api/v1/courses/{course_id}/grading_periods/batch_update",
            ported(
                patch(course_period_batch_update)
                    .get(course_period_named)
                    .put(course_period_update_named)
                    .delete(course_period_destroy_named)
                    .post(course_period_method_override_named),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/grading_periods/{id}",
            ported(delete(account_period_destroy)),
        )
        .route(
            "/api/v1/accounts/{account_id}/grading_period_sets",
            ported(get(period_sets).post(period_sets_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/grading_period_sets/{id}",
            ported(patch(period_sets_update).delete(period_sets_destroy)),
        )
        .route(
            "/api/v1/grading_period_sets/{set_id}/grading_periods/batch_update",
            ported(patch(period_batch_update)),
        )
        .route("/api/v1/courses/{course_id}/grading_standards", ported(get(api_course_standards).post(api_course_create)))
        .route("/api/v1/accounts/{account_id}/grading_standards", ported(get(api_account_standards).post(api_account_create)))
        .route(
            "/api/v1/courses/{course_id}/grading_standards/{id}",
            ported(get(api_course_standard).put(api_course_update).delete(api_course_destroy)),
        )
        .route(
            "/api/v1/accounts/{account_id}/grading_standards/{id}",
            ported(get(api_account_standard).put(api_account_update).delete(api_account_destroy)),
        )
        .route("/courses/{course_id}/grading_standards", ported(get(course_standards_or_page).post(course_create)))
        .route("/courses/{course_id}/grading_standards.json", ported(get(course_standards).post(course_create)))
        .route("/accounts/{account_id}/grading_standards", ported(get(account_standards_or_page).post(account_create)))
        .route("/accounts/{account_id}/grading_standards.json", ported(get(account_standards).post(account_create)))
        .route("/accounts/{account_id}/grading_settings", ported(get(account_grading_settings_page)))
        .route("/accounts/{account_id}/grading_settings/{*path}", ported(get(account_grading_settings_subpath)))
        .route(
            "/courses/{course_id}/grading_standards/{id}",
            ported(put(course_update).patch(course_update).delete(course_destroy).post(course_method_override)),
        )
        .route(
            "/accounts/{account_id}/grading_standards/{id}",
            ported(put(account_update).patch(account_update).delete(account_destroy).post(account_method_override)),
        )
        .route("/courses/{course_id}/grading_schemes", ported(get(course_scheme_details).post(course_scheme_create)))
        .route("/accounts/{account_id}/grading_schemes", ported(get(account_scheme_details).post(account_scheme_create)))
        .route("/courses/{course_id}/grading_scheme_summaries", ported(get(course_scheme_summaries)))
        .route("/accounts/{account_id}/grading_scheme_summaries", ported(get(account_scheme_summaries)))
        .route("/courses/{course_id}/grading_schemes/default", ported(get(course_default_scheme)))
        .route("/accounts/{account_id}/grading_schemes/default", ported(get(account_default_scheme)))
        .route(
            "/accounts/{account_id}/grading_schemes/account_default",
            ported(get(account_set_default).put(account_set_default_update)),
        )
        .route(
            "/courses/{course_id}/grading_schemes/{id}",
            ported(get(course_scheme).put(course_scheme_update).delete(course_scheme_destroy)),
        )
        .route(
            "/accounts/{account_id}/grading_schemes/{id}",
            ported(get(account_scheme).put(account_scheme_update).delete(account_scheme_destroy)),
        )
        .route("/courses/{course_id}/grading_schemes/{id}/archive", ported(post(course_archive)))
        .route("/accounts/{account_id}/grading_schemes/{id}/archive", ported(post(account_archive)))
        .route("/courses/{course_id}/grading_schemes/{id}/unarchive", ported(post(course_unarchive)))
        .route("/accounts/{account_id}/grading_schemes/{id}/unarchive", ported(post(account_unarchive)))
        .route("/accounts/{account_id}/grading_scheme_grouped", ported(get(account_scheme_grouped)))
        .route("/accounts/{account_id}/grading_schemes/{id}/used_locations", ported(get(account_used_courses)))
        .route(
            "/accounts/{account_id}/grading_schemes/{id}/used_locations/{course_id}",
            ported(get(account_used_course_assignments)),
        )
        .route(
            "/accounts/{account_id}/grading_schemes/{id}/account_used_locations",
            ported(get(account_used_accounts)),
        )
}

/// What a route hands its action: the context kind and the path params.
#[derive(Clone, Copy)]
enum Action {
    CoursePeriods,
    AccountPeriods,
    CourseBatchUpdate,
    CoursePeriod,
    PeriodUpdate,
    PeriodDestroy,
    PeriodMethodOverride,
    PeriodSets,
    PeriodSetsCreate,
    PeriodSetsUpdate,
    PeriodSetsDestroy,
    ApiStandards,
    ApiStandard,
    ControllerIndex,
    Scheme(SchemeRead),
    ApiCreate,
    ApiUpdate,
    ApiDestroy,
    ControllerWrite(ControllerWrite),
    ControllerMethodOverride,
    Archive,
    SchemeUpdate,
    SchemeCreate,
    SchemeDestroy,
    Unarchive,
    Used(Used),
    SetAccountDefault,
}

macro_rules! route {
    ($name:ident, $which:expr, $action:expr) => {
        route!($name, $which, $action, serve);
    };
    ($name:ident, $which:expr, $action:expr, $serve:ident) => {
        async fn $name(
            State(app): State<AppState>,
            Path(params): Path<Vec<(String, String)>>,
            req: Request,
        ) -> Response {
            let meta = Meta::read(&req);
            api::$serve(app, req, move |call| run(call, meta, $which, $action, params)).await
        }
    };
}

route!(course_periods, Which::Course, Action::CoursePeriods);
route!(course_period, Which::Course, Action::CoursePeriod);
route!(account_periods, Which::Account, Action::AccountPeriods);
route!(course_period_batch_update, Which::Course, Action::CourseBatchUpdate, serve_json);

/// A `{id}` route's handler on the literal `batch_update` segment.
macro_rules! named_route {
    ($name:ident, $action:expr) => {
        named_route!($name, $action, serve);
    };
    ($name:ident, $action:expr, $serve:ident) => {
        async fn $name(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
            let meta = Meta::read(&req);
            let params = vec![("course_id".to_string(), course_id), ("id".to_string(), "batch_update".to_string())];
            api::$serve(app, req, move |call| run(call, meta, Which::Course, $action, params)).await
        }
    };
}
named_route!(course_period_named, Action::CoursePeriod);
named_route!(course_period_update_named, Action::PeriodUpdate, serve_json);
named_route!(course_period_destroy_named, Action::PeriodDestroy);
named_route!(course_period_method_override_named, Action::PeriodMethodOverride, serve_json);
route!(course_period_update, Which::Course, Action::PeriodUpdate, serve_json);
route!(course_period_destroy, Which::Course, Action::PeriodDestroy);
route!(course_period_method_override, Which::Course, Action::PeriodMethodOverride, serve_json);
route!(account_period_destroy, Which::Account, Action::PeriodDestroy);
route!(period_sets, Which::Account, Action::PeriodSets);
route!(period_sets_create, Which::Account, Action::PeriodSetsCreate, serve_json);
route!(period_sets_update, Which::Account, Action::PeriodSetsUpdate, serve_json);
route!(period_sets_destroy, Which::Account, Action::PeriodSetsDestroy);
route!(api_course_standards, Which::Course, Action::ApiStandards);
route!(api_account_standards, Which::Account, Action::ApiStandards);
route!(api_course_standard, Which::Course, Action::ApiStandard);
route!(api_account_standard, Which::Account, Action::ApiStandard);
route!(course_standards, Which::Course, Action::ControllerIndex);
route!(account_standards, Which::Account, Action::ControllerIndex);
route!(course_scheme_details, Which::Course, Action::Scheme(SchemeRead::DetailList));
route!(account_scheme_details, Which::Account, Action::Scheme(SchemeRead::DetailList));
route!(course_scheme_summaries, Which::Course, Action::Scheme(SchemeRead::SummaryList));
route!(account_scheme_summaries, Which::Account, Action::Scheme(SchemeRead::SummaryList));
route!(course_default_scheme, Which::Course, Action::Scheme(SchemeRead::Default));
route!(account_default_scheme, Which::Account, Action::Scheme(SchemeRead::Default));
route!(account_set_default, Which::Account, Action::Scheme(SchemeRead::AccountDefault));
route!(course_scheme, Which::Course, Action::Scheme(SchemeRead::Show));
route!(account_scheme, Which::Account, Action::Scheme(SchemeRead::Show));
route!(api_course_create, Which::Course, Action::ApiCreate, serve_json);
route!(api_account_create, Which::Account, Action::ApiCreate, serve_json);
route!(api_course_update, Which::Course, Action::ApiUpdate, serve_json);
route!(api_account_update, Which::Account, Action::ApiUpdate, serve_json);
route!(api_course_destroy, Which::Course, Action::ApiDestroy);
route!(api_account_destroy, Which::Account, Action::ApiDestroy);
route!(course_create, Which::Course, Action::ControllerWrite(ControllerWrite::Create), serve_json);
route!(account_create, Which::Account, Action::ControllerWrite(ControllerWrite::Create), serve_json);
route!(course_update, Which::Course, Action::ControllerWrite(ControllerWrite::Update), serve_json);
route!(account_update, Which::Account, Action::ControllerWrite(ControllerWrite::Update), serve_json);
route!(course_destroy, Which::Course, Action::ControllerWrite(ControllerWrite::Destroy), serve_json);
route!(account_destroy, Which::Account, Action::ControllerWrite(ControllerWrite::Destroy), serve_json);
route!(course_method_override, Which::Course, Action::ControllerMethodOverride, serve_json);
route!(account_method_override, Which::Account, Action::ControllerMethodOverride, serve_json);
route!(course_archive, Which::Course, Action::Archive, serve_json);
route!(account_archive, Which::Account, Action::Archive, serve_json);
route!(course_scheme_update, Which::Course, Action::SchemeUpdate, serve_json);
route!(account_scheme_update, Which::Account, Action::SchemeUpdate, serve_json);
route!(course_scheme_create, Which::Course, Action::SchemeCreate, serve_json);
route!(account_scheme_create, Which::Account, Action::SchemeCreate, serve_json);
route!(course_scheme_destroy, Which::Course, Action::SchemeDestroy, serve_json);
route!(account_scheme_destroy, Which::Account, Action::SchemeDestroy, serve_json);
route!(course_unarchive, Which::Course, Action::Unarchive, serve_json);
route!(account_unarchive, Which::Account, Action::Unarchive, serve_json);
route!(account_scheme_grouped, Which::Account, Action::Scheme(SchemeRead::Grouped));
route!(account_used_courses, Which::Account, Action::Used(Used::Courses));
// `require_context` takes `params[:course_id]` before `account_id`, so the course is `@context`
async fn account_used_course_assignments(
    State(app): State<AppState>,
    Path((account, id, course)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    // `:course_id` is the last segment: `1.json` is course 1, and the
    // action renders JSON for any format
    let course = match crate::api::format::segment(&account)
        .and_then(|_| crate::api::format::segment(&id))
        .and_then(|_| crate::api::format::split(&course))
    {
        Ok((course, _)) => course.to_string(),
        Err(_) => return crate::api::format::no_route(&app, req).await,
    };
    let meta = Meta::read(&req);
    let params = vec![("course_id".to_string(), course), ("id".to_string(), id)];
    api::serve(app, req, move |call| run(call, meta, Which::Course, Action::Used(Used::CourseAssignments), params)).await
}
route!(account_used_accounts, Which::Account, Action::Used(Used::Accounts));
route!(account_set_default_update, Which::Account, Action::SetAccountDefault, serve_json);

async fn account_standards_or_page(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let meta = Meta::read(&req);
    if meta.wants_json {
        let params = vec![("account_id".into(), account_id)];
        api::serve(app, req, move |call| run(call, meta, Which::Account, Action::ControllerIndex, params)).await
    } else {
        page::serve(app, req, move |req| pages::account_grading_standards(req, account_id)).await
    }
}

async fn course_standards_or_page(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let meta = Meta::read(&req);
    if meta.wants_json {
        let params = vec![("course_id".into(), course_id)];
        api::serve(app, req, move |call| run(call, meta, Which::Course, Action::ControllerIndex, params)).await
    } else {
        page::serve(app, req, move |req| pages::course_grading_standards(req, course_id)).await
    }
}

async fn account_grading_settings_page(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| pages::account_grading_settings(req, account_id)).await
}

async fn account_grading_settings_subpath(
    State(app): State<AppState>,
    Path((account_id, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| pages::account_grading_settings(req, account_id)).await
}

async fn period_batch_update(
    State(app): State<AppState>,
    Path(set_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        // `require_user`
        if call.ctx.login.is_none() {
            return Ok(context::render_json_unauthorized(&call));
        }
        period_writes::batch_update(&call, &set_id).await
    })
    .await
}

async fn run(call: Call, meta: Meta, which: Which, action: Action, params: Vec<(String, String)>) -> Outcome {
    // `ApiRouteSet::V1`'s id regex decides the route before any filter runs
    if call.ctx.api {
        if let Some((_, first)) = params.first() {
            api::format::api_segment(first)?;
        }
        if let Some((_, last)) = params.get(1) {
            api::format::api_id(last)?;
        }
    }
    // `ApplicationController`'s `before_action :require_user`, which none of
    // these controllers skips, refuses before any context loads
    // (`redirect_to_login` as JSON or HTML)
    if call.ctx.login.is_none() {
        if !call.ctx.api && !meta.wants_json && !meta.xhr {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        return Ok(context::render_json_unauthorized(&call));
    }
    let raw = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let id = params.get(1).map(|(_, v)| v.as_str());
    let Some(ctx) = load_context(&call, which, raw).await? else {
        return missing_context(&call);
    };
    crate::after_write::note_context(ctx.type_name(), ctx.id());
    match action {
        Action::CoursePeriods => periods::course_index(&call, &ctx).await,
        Action::AccountPeriods => periods::account_index(&call, &ctx).await,
        Action::CourseBatchUpdate => period_writes::course_batch_update(&call, &ctx).await,
        Action::CoursePeriod => periods::course_show(&call, &ctx, id.unwrap_or_default()).await,
        Action::PeriodUpdate => period_writes::period_update(&call, &ctx, id.unwrap_or_default()).await,
        Action::PeriodDestroy => period_writes::period_destroy(&call, &ctx, id.unwrap_or_default()).await,
        Action::PeriodMethodOverride => {
            let method = call.params.get("_method").map(str::to_ascii_lowercase);
            match method.as_deref() {
                Some("get") | Some("head") => periods::course_show(&call, &ctx, id.unwrap_or_default()).await,
                Some("put") | Some("patch") => {
                    period_writes::period_update(&call, &ctx, id.unwrap_or_default()).await
                }
                Some("delete") => {
                    period_writes::period_destroy(&call, &ctx, id.unwrap_or_default()).await
                }
                _ => Err(Fallback::NO_ROUTE),
            }
        }
        Action::PeriodSets => periods::sets_index(&call, &ctx).await,
        Action::PeriodSetsCreate => period_writes::sets_create(&call, &ctx).await,
        Action::PeriodSetsUpdate => period_writes::sets_update(&call, &ctx, id.unwrap_or_default()).await,
        Action::PeriodSetsDestroy => period_writes::sets_destroy(&call, &ctx, id.unwrap_or_default()).await,
        Action::ApiStandards => standards::api_read(&call, &ctx, None).await,
        Action::ApiStandard => standards::api_read(&call, &ctx, id).await,
        Action::ControllerIndex => standards::controller_index(&call, &meta, &ctx).await,
        Action::Scheme(read) => standards::scheme_read(&call, &meta, &ctx, read, id).await,
        Action::ApiCreate => standard_writes::api_create(&call, &ctx).await,
        Action::ApiUpdate => standard_writes::api_update(&call, &ctx, id.unwrap_or_default()).await,
        Action::ApiDestroy => standard_writes::api_destroy(&call, &ctx, id.unwrap_or_default()).await,
        Action::ControllerWrite(w) => standard_writes::controller_write(&call, &meta, &ctx, w, id).await,
        Action::ControllerMethodOverride => {
            let method = call.params.get("_method").map(str::to_ascii_lowercase);
            match method.as_deref() {
                Some("put") | Some("patch") => {
                    standard_writes::controller_write(&call, &meta, &ctx, ControllerWrite::Update, id).await
                }
                Some("delete") => {
                    standard_writes::controller_write(&call, &meta, &ctx, ControllerWrite::Destroy, id).await
                }
                _ => Err(Fallback::NO_ROUTE),
            }
        }
        Action::Archive => standard_writes::archive(&call, &meta, &ctx, id.unwrap_or_default()).await,
        Action::SchemeUpdate => standard_writes::scheme_update(&call, &meta, &ctx, id.unwrap_or_default()).await,
        Action::SchemeCreate => standard_writes::scheme_create(&call, &meta, &ctx).await,
        Action::SchemeDestroy => standard_writes::scheme_destroy(&call, &meta, &ctx, id.unwrap_or_default()).await,
        Action::Unarchive => standard_writes::unarchive(&call, &meta, &ctx, id.unwrap_or_default()).await,
        Action::Used(which) => used_locations::used(&call, &meta, &ctx, which, id.unwrap_or_default()).await,
        Action::SetAccountDefault => standard_writes::set_account_default(&call, &meta, &ctx).await,
    }
}
