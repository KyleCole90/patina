//! `NewQuizzesController` routes:
//! - `GET /courses/{course_id}/assignments/{assignment_id}/{banks,build,course_concluded,errors,exports,launch,moderation,observing,reporting,settings,taking,version}` (+ wildcard subpaths)
//! - `GET /courses/{course_id}/banks` (+ wildcard subpaths)
//! - `GET /accounts/{account_id}/banks` (+ wildcard subpaths)

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::get;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env as FlagEnv, Target};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, CourseShell, Req, Shell};
use crate::routes::ported;

const NQ_RIGHTS: &[&'static str] = &["read", "participate_as_student"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{course_id}/assignments/{assignment_id}/banks", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/banks/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/build", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/build/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/course_concluded", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/errors", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/errors/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/exports", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/exports/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/launch", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/moderation", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/moderation/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/observing", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/observing/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/reporting", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/reporting/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/settings", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/settings/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/taking", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/taking/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/version", ported(get(launch)))
        .route("/courses/{course_id}/banks", ported(get(course_banks)))
        .route("/courses/{course_id}/banks/{*path}", ported(get(course_banks_sub)))
        .route("/accounts/{account_id}/banks", ported(get(account_banks)))
        .route("/accounts/{account_id}/banks/{*path}", ported(get(account_banks_sub)))
}

async fn launch(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| launch_page(r, course_id, assignment_id, headers)).await
}

async fn launch_sub(
    State(app): State<AppState>,
    Path((course_id, assignment_id, _path)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| launch_page(r, course_id, assignment_id, headers)).await
}

async fn course_banks(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| course_banks_page(r, course_id, headers)).await
}

async fn course_banks_sub(
    State(app): State<AppState>,
    Path((course_id, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| course_banks_page(r, course_id, headers)).await
}

async fn account_banks(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| account_banks_page(r, account_id, headers)).await
}

async fn account_banks_sub(
    State(app): State<AppState>,
    Path((account_id, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| account_banks_page(r, account_id, headers)).await
}

async fn flag_enabled_on(req: &Req, shell: &Shell, ctx: ContextRef, flag: &str) -> Result<bool, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(t) = Target::load(&fenv, ctx).await? else {
        return Ok(false);
    };
    Ok(fenv.feature_enabled(&t, flag).await?)
}

async fn launch_page(
    req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    if raw_course.contains('.') || raw_asg.contains('.') {
        return Err(Fallback("new_quizzes#launch format suffix"));
    }
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback("page without a login"));
    }
    // `require_context`: `api_find(Course.active, ..)`; `launch`: `@context.assignments.find(..)`
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let aid = crate::api::find::find_id(&raw_asg)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, NQ_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();

    // `before_action :require_new_quizzes_native_experience`
    let native_enabled = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Course(cid),
        "new_quizzes_native_experience",
    )
    .await?;
    if !native_enabled {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                halted_before_action: true,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }

    let meta = match aid {
        Some(aid) => canvas_db::modules_rows::assignments_basic_meta(pool, &[aid]).await?,
        None => Default::default(),
    };
    let Some(asg) = aid.and_then(|aid| meta.get(&aid)) else {
        return Err(Fallback("new_quizzes#launch assignment not found"));
    };
    if !asg.quiz_lti {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                halted_before_action: true,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    // Native New Quizzes launch with active quiz_lti tool uses `Lti::VariableExpander` +
    // `NewQuizzes::LaunchDataBuilder` + DynamicSettings `new_quizzes.yml`.
    Err(Fallback("new_quizzes#launch signed LTI launch data"))
}

async fn course_banks_page(
    req: Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    if raw_course.contains('.') {
        return Err(Fallback("new_quizzes#banks format suffix"));
    }
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback("page without a login"));
    }
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, NQ_RIGHTS).await?;
    let native_enabled = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Course(cid),
        "new_quizzes_native_experience",
    )
    .await?;
    if !native_enabled {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                halted_before_action: true,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    Err(Fallback("new_quizzes#banks signed LTI launch data"))
}

async fn account_banks_page(
    req: Req,
    raw_account: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    if raw_account.contains('.') {
        return Err(Fallback("new_quizzes#banks format suffix"));
    }
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback("page without a login"));
    }
    // `require_context`: `api_find(Account.active, ..)`
    let aid = crate::api::find::account_id(&req.ctx, &raw_account).await?.ok_or(Fallback::NOT_FOUND)?;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, aid, &["read"]).await?;
    let native_enabled = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(aid),
        "new_quizzes_native_experience",
    )
    .await?;
    if !native_enabled {
        let mut res = crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            Box::new(move |mut p| {
                p.js_env_from_view = true;
                ctx.page(p)
            }),
            None,
            None,
            false,
        )
        .await?;
        res.headers_mut().remove(axum::http::header::PRAGMA);
        res.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        return Ok(res);
    }
    Err(Fallback("new_quizzes#banks account signed LTI launch data"))
}
