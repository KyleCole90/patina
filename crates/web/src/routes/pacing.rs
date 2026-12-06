//! Route group `pacing` (rust/docs/route-groups.md):
//! - `GET /api/v1/courses/:course_id/pace_contexts` (`course_pacing/pace_contexts_api#index`)
//! - `GET /courses/:course_id/course_pacing` (`course_paces#index`, HTML)
//! - `GET /api/v1/courses/:course_id/course_pacing/new` (`course_paces#new`)
//! - `PUT /api/v1/courses/:course_id/blackout_dates` (`blackout_dates#bulk_update`)
//! - `POST /api/v1/courses/:course_id/course_pacing/compress_dates` (`course_paces#compress_dates`)
//! - `POST /api/v1/courses/:course_id/course_pacing` (`course_paces#create`)
//! - `PUT /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#update`)
//! - `DELETE /api/v1/courses/:course_id/course_pacing/:id` (`course_paces#destroy`)
//! - section and student enrollment paces (`course_pacing/section_paces_api`,
//!   `course_pacing/student_enrollment_paces_api`; see `context_paces`)

mod blackout_dates;
mod compress;
mod context_paces;
mod index_page;
mod presenter;
mod writes;
pub(crate) use writes::enqueue_course_pace_publish;

pub(crate) use writes::update_course_pace_module_items;

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use canvas_db::feature_flags::ContextRef;
use canvas_db::pacing_rows::{self as db, AccountRow, CoursePaceRow, CourseRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use self::presenter::{
    PaceModel, TagBundle, applied_pace_json, course_pace_json, pace_context_json, progress_json,
};
use super::courses::{accept_language, english};
use super::ported;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::page;
use crate::policy_flags::PolicyFlags;
use crate::AppState;

pub(crate) const GRANULAR_MANAGE_COURSE_CONTENT: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

pub(crate) type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{course_id}/course_pacing", ported(get(html_index)))
        .route("/api/v1/courses/{course_id}/pace_contexts", ported(get(pace_contexts_index)))
        .route("/api/v1/courses/{course_id}/course_pacing/new", ported(get(course_pacing_new)))
        .route("/api/v1/courses/{course_id}/course_pacing/compress_dates", ported(post(course_pacing_compress)))
        .route("/api/v1/courses/{course_id}/course_pacing", ported(post(course_pacing_create)))
        .route(
            "/api/v1/courses/{course_id}/course_pacing/{id}",
            ported(get(course_pacing_show).put(course_pacing_update).delete(course_pacing_destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/blackout_dates",
            ported(put(blackout_dates_bulk_update).get(course_bd_index).post(course_bd_create)),
        )
        .route("/api/v1/courses/{course_id}/blackout_dates/new", ported(get(course_bd_new)))
        .route(
            "/api/v1/courses/{course_id}/blackout_dates/{id}",
            ported(get(course_bd_show).put(course_bd_update).delete(course_bd_destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/sections/{id}/pace",
            ported(get(section_pace_show).patch(section_pace_update).delete(section_pace_delete)),
        )
        .route("/api/v1/courses/{course_id}/sections/{id}/paces", ported(post(section_pace_create)))
        .route(
            "/api/v1/courses/{course_id}/student_enrollments/{id}/pace",
            ported(get(enrollment_pace_show).patch(enrollment_pace_update).delete(enrollment_pace_delete)),
        )
        .route("/api/v1/courses/{course_id}/student_enrollments/{id}/paces", ported(post(enrollment_pace_create)))
        .route("/api/v1/accounts/{account_id}/blackout_dates", ported(get(account_bd_index).post(account_bd_create)))
        .route("/api/v1/accounts/{account_id}/blackout_dates/new", ported(get(account_bd_new)))
        .route(
            "/api/v1/accounts/{account_id}/blackout_dates/{id}",
            ported(get(account_bd_show).put(account_bd_update).delete(account_bd_destroy)),
        )
}

async fn blackout_dates(
    app: AppState,
    req: Request,
    kind: blackout_dates::Kind,
    context: String,
    id: Option<String>,
    action: blackout_dates::Action,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        blackout_dates::run(call, kind, context, id, action).await
    })
    .await
}

macro_rules! blackout_handlers {
    ($($name:ident: $kind:ident $action:ident $($id:ident)?;)*) => {$(
        blackout_handlers!(@one $name $kind $action $($id)?);
    )*};
    (@one $name:ident $kind:ident $action:ident) => {
        async fn $name(State(app): State<AppState>, Path(ctx): Path<String>, req: Request) -> Response {
            blackout_dates(app, req, blackout_dates::Kind::$kind, ctx, None, blackout_dates::Action::$action).await
        }
    };
    (@one $name:ident $kind:ident $action:ident id) => {
        async fn $name(State(app): State<AppState>, Path((ctx, id)): Path<(String, String)>, req: Request) -> Response {
            blackout_dates(app, req, blackout_dates::Kind::$kind, ctx, Some(id), blackout_dates::Action::$action).await
        }
    };
}

blackout_handlers! {
    course_bd_index: Course Index;
    course_bd_create: Course Create;
    course_bd_new: Course New;
    course_bd_show: Course Show id;
    course_bd_update: Course Update id;
    course_bd_destroy: Course Destroy id;
    account_bd_index: Account Index;
    account_bd_create: Account Create;
    account_bd_new: Account New;
    account_bd_show: Account Show id;
    account_bd_update: Account Update id;
    account_bd_destroy: Account Destroy id;
}

async fn context_pace(
    app: AppState,
    req: Request,
    kind: context_paces::Kind,
    course: String,
    context: String,
    action: context_paces::Action,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        context_paces::run(call, kind, course, context, action).await
    })
    .await
}

macro_rules! context_pace_handlers {
    ($($name:ident: $kind:ident $action:ident;)*) => {$(
        async fn $name(State(app): State<AppState>, Path((course, ctx)): Path<(String, String)>, req: Request) -> Response {
            context_pace(app, req, context_paces::Kind::$kind, course, ctx, context_paces::Action::$action).await
        }
    )*};
}

context_pace_handlers! {
    section_pace_show: Section Show;
    section_pace_create: Section Create;
    section_pace_update: Section Update;
    section_pace_delete: Section Delete;
    enrollment_pace_show: StudentEnrollment Show;
    enrollment_pace_create: StudentEnrollment Create;
    enrollment_pace_update: StudentEnrollment Update;
    enrollment_pace_delete: StudentEnrollment Delete;
}

async fn html_index(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| index_page::course_pacing_page(req, course, headers)).await
}

async fn pace_contexts_index(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        pace_contexts_action(call, course).await
    })
    .await
}

async fn course_pacing_new(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        new_action(call, course).await
    })
    .await
}

async fn course_pacing_compress(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        writes::compress_dates(call, course).await
    })
    .await
}

async fn course_pacing_create(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        writes::create_course_pace(call, course).await
    })
    .await
}

async fn course_pacing_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        show_action(call, course, id).await
    })
    .await
}

async fn course_pacing_update(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        writes::update_course_pace(call, course, id).await
    })
    .await
}

async fn course_pacing_destroy(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        writes::destroy_course_pace(call, course, id).await
    })
    .await
}

async fn blackout_dates_bulk_update(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        writes::blackout_dates_bulk_update(call, course).await
    })
    .await
}

/// `Model.find(raw)`'s id; `None` is the `RecordNotFound`.
pub(crate) fn local_id(raw: &str) -> Result<Option<i64>, Fallback> {
    crate::api::find::find_id(raw)
}

/// `require_context` for a `Course`.
pub(crate) async fn find_course(call: &Call, raw: &str) -> Result<Result<CourseRow, Response>, Fallback> {
    let Some(id) = crate::api::find::course_id(call, raw).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if course.workflow_state == "deleted" {
        crate::api::find::deleted_course(&call.ctx)?;
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id)).await?;
    Ok(Ok(course))
}

/// `require_feature_flag` / `ensure_pacing_enabled`: `not_found unless @course.enable_course_paces`.
pub(crate) fn ensure_pacing_enabled(call: &Call, course: &CourseRow) -> Option<Response> {
    let settings = Settings::parse(course.settings.as_deref());
    if settings.truthy("enable_course_paces") {
        None
    } else {
        Some(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
        )))
    }
}

/// Checks that the course's effective time zone is UTC (and account chain has no locale override).
pub(crate) async fn ensure_utc_course(call: &Call, course: &CourseRow, chain: &[AccountRow]) -> Result<(), Fallback> {
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id)).await?;
    let root_tz = chain.last().and_then(|a| a.default_time_zone.as_deref());
    let effective = course.time_zone.as_deref().or(root_tz);
    let is_utc = match effective {
        Some("UTC" | "Etc/UTC") => true,
        None if call.ctx.app.test_mode => true,
        _ => false,
    };
    if !is_utc {
        return Err(Fallback("non-UTC course time zone"));
    }
    Ok(())
}

/// `authorized_action(@course, @current_user, rights)`.
pub(crate) async fn authorize_course(call: &Call, course: &CourseRow, rights: &[&str]) -> Result<Option<Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Some(call.error(ApiError::Unauthenticated)));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let env = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let now = call.ctx.clock.now_naive();
    let allowed = PolicyFlags::new(&call.ctx.app.flags)
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            let c = &facts.courses[&CourseId(course.id)];
            rights.iter().any(|r| p.grants(c, Some(UserId(me)), r))
        })
        .await?;
    if allowed {
        Ok(None)
    } else {
        Ok(Some(call.error(ApiError::Unauthorized)))
    }
}

pub(crate) struct PacingFlags {
    pub skip_selected_days: bool,
    pub status_labels: bool,
    pub mastery_paths: bool,
    pub draft_state: bool,
}

pub(crate) async fn course_flags(call: &Call, course: &CourseRow) -> Result<PacingFlags, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let root = Target::existing(&env, ContextRef::Account(course.root_account_id))
        .await?;
    Ok(PacingFlags {
        skip_selected_days: env.feature_enabled(&root, "course_paces_skip_selected_days").await?,
        status_labels: env.feature_enabled(&root, "course_pace_pacing_status_labels").await?,
        mastery_paths: env.feature_enabled(&root, "course_pace_pacing_with_mastery_paths").await?,
        draft_state: env.feature_enabled(&root, "course_pace_draft_state").await?,
    })
}

/// `CoursePacesController#load_and_run_progress`.
pub(crate) async fn resolve_load_and_run_progress(
    pool: &canvas_db::PgPool,
    pace_id: i64,
    origin: &str,
    now: NaiveDateTime,
) -> Result<Option<Value>, Fallback> {
    let Some(prog) = db::latest_publish_progress(pool, pace_id).await? else {
        return Ok(None);
    };
    if prog.workflow_state == "completed" {
        return Ok(None);
    }
    if prog.workflow_state == "queued" {
        match prog.delayed_job_id.as_deref().and_then(|s| s.parse::<i64>().ok()) {
            None => return Err(Fallback("queued progress without delayed_job_id")),
            Some(job_id) => {
                if db::delayed_job_exists(pool, job_id).await? {
                    // write-safety: run_at touch; Rails' rerun sets the same
                    db::touch_delayed_job_run_at(pool, job_id, now).await?;
                } else {
                    // write-safety: the write is in the other branch
                    return Err(Fallback("queued progress with missing delayed_job"));
                }
            }
        }
    }
    Ok(Some(progress_json(&prog, origin)?))
}

/// `GET /api/v1/courses/:course_id/pace_contexts` (`course_pacing/pace_contexts_api#index`).
async fn pace_contexts_action(call: Call, raw_course: String) -> Outcome {
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    if let Some(res) = authorize_course(&call, &course, GRANULAR_MANAGE_COURSE_CONTENT).await? {
        return Ok(res);
    }
    let ctx_type = call.params.get("type").unwrap_or("");
    if !matches!(ctx_type, "course" | "section" | "student_enrollment") {
        // `head :bad_request`
        let mut res = StatusCode::BAD_REQUEST.into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
        return Ok(res);
    }

    let pool = call.ctx.app.db.default_pool();
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id)).await?;

    let search_term = call.params.get("search_term").filter(|s| !s.is_empty());
    let sort_name = call.params.get("sort") == Some("name");
    let desc = call.params.get("order") == Some("desc");
    let context_ids: Option<Vec<i64>> = match call.params.get("contexts").filter(|s| !s.is_empty()) {
        Some(raw) => {
            let parsed: Vec<i64> = serde_json::from_str(raw).map_err(|_| Fallback("contexts JSON parse"))?;
            Some(parsed)
        }
        None => None,
    };

    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let pace_ids: Vec<i64> = all_paces.iter().map(|p| p.id).collect();
    let duration_sums: HashMap<i64, i64> = db::pace_duration_sums(pool, &pace_ids).await?.into_iter().collect();

    let mut pace_sec_ids: Vec<i64> = all_paces.iter().filter_map(|p| p.course_section_id).collect();
    pace_sec_ids.sort_unstable();
    pace_sec_ids.dedup();
    let pace_sec_names: HashMap<i64, String> = db::find_sections(pool, &pace_sec_ids)
        .await?
        .into_iter()
        .map(|s| (s.id, s.name))
        .collect();

    let mut pace_user_ids: Vec<i64> = all_paces.iter().filter_map(|p| p.user_id).collect();
    pace_user_ids.sort_unstable();
    pace_user_ids.dedup();
    let pace_user_names: HashMap<i64, Option<String>> =
        db::user_names(pool, &pace_user_ids).await?.into_iter().collect();

    let primary_pace = all_paces
        .iter()
        .find(|p| p.course_section_id.is_none() && p.user_id.is_none());
    let section_pace = |sid: i64| all_paces.iter().find(|p| p.course_section_id == Some(sid));
    let user_pace = |uid: i64| all_paces.iter().find(|p| p.user_id == Some(uid));

    let base_url = format!("{}/api/v1/courses/{}/pace_contexts", call.origin, course.id);

    let (items_json, total, link) = match ctx_type {
        "course" => {
            let total = 1usize;
            let page = Page::from_params(&call.params, total).ok_or(Fallback::INVALID_PAGE)?;
            let link = page.link_header(&base_url, &call.params);
            let shown = if page.range().is_empty() {
                vec![]
            } else {
                let sec_count = db::all_sections_count(pool, course.id).await?;
                let stu_count = db::course_student_enrollments_count(pool, course.id).await?;
                let applied = primary_pace
                    .map(|p| applied_pace_json(p, &course, &pace_sec_names, &pace_user_names, &duration_sums));
                vec![pace_context_json(
                    course.name.as_deref(),
                    "Course",
                    course.id,
                    Some(sec_count),
                    Some(stu_count),
                    applied,
                    None,
                )]
            };
            (shown, total, link)
        }
        "section" => {
            let sections = db::pace_context_sections(
                pool,
                course.id,
                search_term,
                context_ids.as_deref(),
                sort_name,
                desc,
            )
            .await?;
            let total = sections.len();
            let page = Page::from_params(&call.params, total).ok_or(Fallback::INVALID_PAGE)?;
            let link = page.link_header(&base_url, &call.params);
            let slice = page.slice(&sections);
            let slice_ids: Vec<i64> = slice.iter().map(|s| s.id).collect();
            let counts: HashMap<i64, i64> = db::section_student_enrollments_counts(pool, &slice_ids)
                .await?
                .into_iter()
                .collect();
            let shown = slice
                .iter()
                .map(|s| {
                    let applied = section_pace(s.id)
                        .or(primary_pace)
                        .map(|p| applied_pace_json(p, &course, &pace_sec_names, &pace_user_names, &duration_sums));
                    pace_context_json(
                        Some(&s.name),
                        "CourseSection",
                        s.id,
                        None,
                        Some(counts.get(&s.id).copied().unwrap_or(0)),
                        applied,
                        None,
                    )
                })
                .collect();
            (shown, total, link)
        }
        "student_enrollment" => {
            let enrollments = db::pace_context_student_enrollments(
                pool,
                course.id,
                search_term,
                context_ids.as_deref(),
                sort_name,
                desc,
            )
            .await?;
            let total = enrollments.len();
            let page = Page::from_params(&call.params, total).ok_or(Fallback::INVALID_PAGE)?;
            let link = page.link_header(&base_url, &call.params);
            let slice = page.slice(&enrollments);

            let flags = course_flags(&call, &course).await?;
            let overdue_by_user: HashMap<i64, i64> = if flags.status_labels && !enrollments.is_empty() {
                let all_uids: Vec<i64> = enrollments.iter().map(|e| e.user_id).collect();
                db::off_pace_counts_by_user(pool, course.id, &all_uids)
                    .await?
                    .into_iter()
                    .collect()
            } else {
                HashMap::new()
            };

            let slice_uids: Vec<i64> = slice.iter().map(|e| e.user_id).collect();
            let latest_by_user: HashMap<i64, i64> = db::latest_student_enrollments(pool, course.id, &slice_uids)
                .await?
                .into_iter()
                .map(|e| (e.user_id, e.id))
                .collect();

            let shown = slice
                .iter()
                .map(|e| {
                    let valid = latest_by_user.get(&e.user_id).copied() == Some(e.id);
                    let applied = if valid {
                        user_pace(e.user_id)
                            .or_else(|| section_pace(e.course_section_id))
                            .or(primary_pace)
                            .map(|p| applied_pace_json(p, &course, &pace_sec_names, &pace_user_names, &duration_sums))
                    } else {
                        None
                    };
                    pace_context_json(
                        e.user_name.as_deref(),
                        "StudentEnrollment",
                        e.id,
                        None,
                        None,
                        applied,
                        Some(!overdue_by_user.contains_key(&e.user_id)),
                    )
                })
                .collect();
            (shown, total, link)
        }
        _ => unreachable!(),
    };

    let mut body = Map::new();
    body.insert("pace_contexts".into(), Value::Array(items_json));
    body.insert("total_entries".into(), json!(total));
    Ok(api::with_link(call.json(Value::Object(body)), &link))
}

/// `GET /api/v1/courses/:course_id/course_pacing/new` (`course_paces#new`).
/// `course_paces#api_show`: before_actions load the course, check the
/// flag and find the pace (404s), then the action authorizes.
async fn show_action(call: Call, raw_course: String, raw_id: String) -> Outcome {
    if call.params.has("enrollment_id") || call.params.has("course_section_id") {
        return Err(Fallback("api_show with non-course context param"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(res) = ensure_pacing_enabled(&call, &course) {
        return Ok(res);
    }
    let Some(pace_id) = local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(pace) = db::find_course_pace(pool, course.id, pace_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = authorize_course(&call, &course, GRANULAR_MANAGE_COURSE_CONTENT).await? {
        return Ok(res);
    }
    let chain = db::account_chain(pool, course.account_id).await?;
    ensure_utc_course(&call, &course, &chain).await?;
    let flags = course_flags(&call, &course).await?;
    let now = call.ctx.clock.now_naive();
    let progress = resolve_load_and_run_progress(pool, pace.id, &call.origin, now).await?;
    let model = PaceModel::from_row(&pace, db::pace_module_items(pool, pace.id).await?);
    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(Fallback("enrollment term"))?;
    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let pace_json = course_pace_json(
        pool,
        &model,
        &course,
        &term,
        &all_paces,
        flags.skip_selected_days,
        flags.mastery_paths,
        now,
    )
    .await?;
    let mut body = Map::new();
    body.insert("course_pace".into(), pace_json);
    body.insert("progress".into(), progress.unwrap_or(Value::Null));
    Ok(call.json(Value::Object(body)))
}

async fn new_action(call: Call, raw_course: String) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    enum Ctx {
        Course(CourseRow),
        Section { course: CourseRow, section_id: i64 },
        Enrollment { course: CourseRow, user_id: i64, section_id: i64 },
    }

    let resolved = if let Some(raw_enr) = call.params.get("enrollment_id").filter(|s| !s.is_empty()) {
        let Some(eid) = local_id(raw_enr)? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let Some(enr) = db::find_enrollment(pool, eid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let Some(course) = db::find_course(pool, enr.course_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        crate::api::locale::english(&call.ctx, crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id)).await?;
        Ctx::Enrollment { course, user_id: enr.user_id, section_id: enr.course_section_id }
    } else if let Some(raw_sec) = call.params.get("course_section_id").filter(|s| !s.is_empty()) {
        let Some(sid) = local_id(raw_sec)? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let Some(sec) = db::find_section(pool, sid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let Some(course) = db::find_course(pool, sec.course_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        crate::api::locale::english(&call.ctx, crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id)).await?;
        Ctx::Section { course, section_id: sec.id }
    } else {
        let course = match find_course(&call, &raw_course).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        Ctx::Course(course)
    };

    let course = match &resolved {
        Ctx::Course(c) | Ctx::Section { course: c, .. } | Ctx::Enrollment { course: c, .. } => c,
    };

    if let Some(res) = ensure_pacing_enabled(&call, course) {
        return Ok(res);
    }
    if let Some(res) = authorize_course(&call, course, GRANULAR_MANAGE_COURSE_CONTENT).await? {
        return Ok(res);
    }
    let chain = db::account_chain(pool, course.account_id).await?;
    ensure_utc_course(&call, course, &chain).await?;

    let flags = course_flags(&call, course).await?;
    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let is_published = |p: &&CoursePaceRow| p.workflow_state == "active" && p.published_at.is_some();

    let exact_pace: Option<&CoursePaceRow> = match &resolved {
        Ctx::Course(_) => all_paces
            .iter()
            .filter(|p| p.course_section_id.is_none() && p.user_id.is_none())
            .find(is_published)
            .or_else(|| {
                all_paces
                    .iter()
                    .find(|p| p.course_section_id.is_none() && p.user_id.is_none())
            }),
        Ctx::Section { section_id, .. } => all_paces
            .iter()
            .filter(|p| p.course_section_id == Some(*section_id))
            .find(is_published)
            .or_else(|| all_paces.iter().find(|p| p.course_section_id == Some(*section_id))),
        Ctx::Enrollment { user_id, .. } => all_paces
            .iter()
            .filter(|p| p.user_id == Some(*user_id))
            .find(is_published)
            .or_else(|| all_paces.iter().find(|p| p.user_id == Some(*user_id))),
    };

    let now = call.ctx.clock.now_naive();
    let progress = match exact_pace {
        Some(p) => resolve_load_and_run_progress(pool, p.id, &call.origin, now).await?,
        None => None,
    };

    let pace_model = if let Some(p) = exact_pace {
        let items = db::pace_module_items(pool, p.id).await?;
        PaceModel::from_row(p, items)
    } else {
        let (target_sec, target_user) = match &resolved {
            Ctx::Course(_) => (None, None),
            Ctx::Section { section_id, .. } => (Some(*section_id), None),
            Ctx::Enrollment { user_id, .. } => (None, Some(*user_id)),
        };
        // Duplicate a published plan if one exists for the plan, the student's section, or the course primary
        let template: Option<&CoursePaceRow> = all_paces
            .iter()
            .filter(is_published)
            .find(|p| p.course_section_id == target_sec && p.user_id == target_user)
            .or_else(|| match &resolved {
                Ctx::Enrollment { section_id, .. } => all_paces
                    .iter()
                    .filter(is_published)
                    .find(|p| p.course_section_id == Some(*section_id)),
                _ => None,
            })
            .or_else(|| {
                all_paces
                    .iter()
                    .filter(is_published)
                    .find(|p| p.course_section_id.is_none() && p.user_id.is_none())
            });

        if let Some(tpl) = template {
            let items = db::pace_module_items(pool, tpl.id).await?;
            PaceModel::duplicate_for(tpl, items, target_sec, target_user)
        } else {
            let tags = db::course_context_module_tags(pool, course.id).await?;
            let order: Vec<i64> = tags.iter().map(|t| t.id).collect();
            let bundle = TagBundle::load(pool, tags).await?;
            let assignable: Vec<i64> = order
                .into_iter()
                .filter(|id| bundle.assignment_ids.contains_key(id))
                .collect();
            PaceModel::new_unsaved(course.id, target_sec, target_user, assignable)
        }
    };

    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(Fallback("enrollment term"))?;
    let pace_json = course_pace_json(
        pool,
        &pace_model,
        course,
        &term,
        &all_paces,
        flags.skip_selected_days,
        flags.mastery_paths,
        now,
    )
    .await?;

    let mut body = Map::new();
    body.insert("course_pace".into(), pace_json);
    body.insert("progress".into(), progress.unwrap_or(Value::Null));
    Ok(call.json(Value::Object(body)))
}
