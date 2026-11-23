//! Route group `grading-config` (rust/docs/route-groups.md): grading
//! standards and schemes, grading periods and their sets. The JSON reads
//! and the grading standard writes (form or JSON bodies) are ported; the HTML pages and the
//! grading period and set writes (which recompute scores) stay on Rails.

mod context;
mod periods;
mod standard_writes;
mod standards;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post, put};

use self::context::{Meta, Outcome, Which, load_context, not_found};
use self::standard_writes::ControllerWrite;
use self::standards::SchemeRead;
use super::ported;
use crate::AppState;
use crate::api::{self, Call, Fallback};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/courses/{course_id}/grading_periods", ported(get(course_periods)))
        .route("/api/v1/courses/{course_id}/grading_periods/{id}", ported(get(course_period)))
        .route("/api/v1/accounts/{account_id}/grading_period_sets", ported(get(period_sets)))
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
        .route("/courses/{course_id}/grading_standards", ported(get(course_standards).post(course_create)))
        .route("/courses/{course_id}/grading_standards.json", ported(get(course_standards).post(course_create)))
        .route("/accounts/{account_id}/grading_standards", ported(get(account_standards).post(account_create)))
        .route("/accounts/{account_id}/grading_standards.json", ported(get(account_standards).post(account_create)))
        .route("/courses/{course_id}/grading_standards/{id}", ported(put(course_update).delete(course_destroy)))
        .route("/accounts/{account_id}/grading_standards/{id}", ported(put(account_update).delete(account_destroy)))
        .route("/courses/{course_id}/grading_schemes", ported(get(course_scheme_details)))
        .route("/accounts/{account_id}/grading_schemes", ported(get(account_scheme_details)))
        .route("/courses/{course_id}/grading_scheme_summaries", ported(get(course_scheme_summaries)))
        .route("/accounts/{account_id}/grading_scheme_summaries", ported(get(account_scheme_summaries)))
        .route("/courses/{course_id}/grading_schemes/default", ported(get(course_default_scheme)))
        .route("/accounts/{account_id}/grading_schemes/default", ported(get(account_default_scheme)))
        .route("/accounts/{account_id}/grading_schemes/account_default", ported(get(account_set_default)))
        .route("/courses/{course_id}/grading_schemes/{id}", ported(get(course_scheme).put(course_scheme_update)))
        .route("/accounts/{account_id}/grading_schemes/{id}", ported(get(account_scheme).put(account_scheme_update)))
        .route("/courses/{course_id}/grading_schemes/{id}/archive", ported(post(course_archive)))
        .route("/accounts/{account_id}/grading_schemes/{id}/archive", ported(post(account_archive)))
}

/// What a route hands its action: the context kind and the path params.
#[derive(Clone, Copy)]
enum Action {
    CoursePeriods,
    CoursePeriod,
    PeriodSets,
    ApiStandards,
    ApiStandard,
    ControllerIndex,
    Scheme(SchemeRead),
    ApiCreate,
    ApiUpdate,
    ApiDestroy,
    ControllerWrite(ControllerWrite),
    Archive,
    SchemeUpdate,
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
route!(period_sets, Which::Account, Action::PeriodSets);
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
route!(api_course_create, Which::Course, Action::ApiCreate);
route!(api_account_create, Which::Account, Action::ApiCreate);
route!(api_course_update, Which::Course, Action::ApiUpdate);
route!(api_account_update, Which::Account, Action::ApiUpdate);
route!(api_course_destroy, Which::Course, Action::ApiDestroy);
route!(api_account_destroy, Which::Account, Action::ApiDestroy);
route!(course_create, Which::Course, Action::ControllerWrite(ControllerWrite::Create), serve_json);
route!(account_create, Which::Account, Action::ControllerWrite(ControllerWrite::Create), serve_json);
route!(course_update, Which::Course, Action::ControllerWrite(ControllerWrite::Update), serve_json);
route!(account_update, Which::Account, Action::ControllerWrite(ControllerWrite::Update), serve_json);
route!(course_destroy, Which::Course, Action::ControllerWrite(ControllerWrite::Destroy), serve_json);
route!(account_destroy, Which::Account, Action::ControllerWrite(ControllerWrite::Destroy), serve_json);
route!(course_archive, Which::Course, Action::Archive);
route!(account_archive, Which::Account, Action::Archive);
route!(course_scheme_update, Which::Course, Action::SchemeUpdate, serve_json);
route!(account_scheme_update, Which::Account, Action::SchemeUpdate, serve_json);

async fn run(call: Call, meta: Meta, which: Which, action: Action, params: Vec<(String, String)>) -> Outcome {
    // the HTML-route actions answer JSON only through `respond_to format.json`
    if !call.ctx.api && !meta.wants_json {
        return Err(Fallback("grading page as HTML"));
    }
    // an anonymous request answers from filters the port doesn't run
    if call.ctx.login.is_none() {
        return Err(Fallback("anonymous request"));
    }
    let raw = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let id = params.get(1).map(|(_, v)| v.as_str());
    let Some(ctx) = load_context(&call, which, raw).await? else {
        return not_found(&call);
    };
    match action {
        Action::CoursePeriods => periods::course_index(&call, &ctx).await,
        Action::CoursePeriod => periods::course_show(&call, &ctx, id.unwrap_or_default()).await,
        Action::PeriodSets => periods::sets_index(&call, &ctx).await,
        Action::ApiStandards => standards::api_read(&call, &ctx, None).await,
        Action::ApiStandard => standards::api_read(&call, &ctx, id).await,
        Action::ControllerIndex => standards::controller_index(&call, &meta, &ctx).await,
        Action::Scheme(read) => standards::scheme_read(&call, &meta, &ctx, read, id).await,
        Action::ApiCreate => standard_writes::api_create(&call, &ctx).await,
        Action::ApiUpdate => standard_writes::api_update(&call, &ctx, id.unwrap_or_default()).await,
        Action::ApiDestroy => standard_writes::api_destroy(&call, &ctx, id.unwrap_or_default()).await,
        Action::ControllerWrite(w) => standard_writes::controller_write(&call, &meta, &ctx, w, id).await,
        Action::Archive => standard_writes::archive(&call, &meta, &ctx, id.unwrap_or_default()).await,
        Action::SchemeUpdate => standard_writes::scheme_update(&call, &meta, &ctx, id.unwrap_or_default()).await,
    }
}
