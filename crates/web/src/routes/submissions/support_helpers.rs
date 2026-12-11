//! `SupportHelpers::TurnitinController`, `PlagiarismPlatformController` and
//! `SubmissionLifecycleManageController`: site admin endpoints that run a
//! `SupportHelpers::Fixer`. Outside production `delay_if_production` runs the
//! fixer inline (`synchronous: true`), so the request does the fix, mails the
//! site admin (no rows), and answers `Enqueued <fixer_name>...`.
//!
//! Each fix that would call Turnitin or save rows Rust doesn't model goes to
//! Rails before anything is written; finding nothing to fix is served here.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::submissions_rows as sdb;

use super::parse_local_id;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::sis_jobs::require_site_admin_permission;

type Outcome = Result<Response, Fallback>;

#[derive(Clone, Copy)]
enum Tii {
    Md5,
    Error2305,
    Shard,
    Pending,
    Expired,
}

impl Tii {
    fn name(self) -> &'static str {
        match self {
            Tii::Md5 => "MD5Fixer",
            Tii::Error2305 => "Error2305Fixer",
            Tii::Shard => "ShardFixer",
            Tii::Pending => "StuckInPendingFixer",
            Tii::Expired => "ExpiredAccountFixer",
        }
    }
}

pub(super) async fn tii_md5(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| tii_action(call, Tii::Md5)).await
}
pub(super) async fn tii_error2305(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| tii_action(call, Tii::Error2305)).await
}
pub(super) async fn tii_shard(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| tii_action(call, Tii::Shard)).await
}
pub(super) async fn tii_pending(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| tii_action(call, Tii::Pending)).await
}
pub(super) async fn tii_expired(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| tii_action(call, Tii::Expired)).await
}
pub(super) async fn tii_assignment(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, tii_assignment_action).await
}
pub(super) async fn tii_lti_attachment(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, tii_lti_attachment_action).await
}
pub(super) async fn slm_course(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, slm_course_action).await
}
pub(super) async fn plagiarism_add_service(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, add_service_action).await
}
pub(super) async fn plagiarism_resubmit(
    State(app): State<AppState>,
    Path(assignment_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| resubmit_action(call, assignment_id)).await
}

/// `before_action :require_site_admin` (`require_site_admin_with_permission(:update)`).
async fn guard(call: &Call) -> Result<Option<Response>, Fallback> {
    require_site_admin_permission(call, "update").await
}

/// `run_fixer`'s `params[:after_time] &&= Time.zone.parse(...)`: an
/// `ArgumentError` there is Rails' 500. The window it sets only narrows what
/// the fixer finds, and the checks below look past it.
async fn after_time(call: &Call) -> Result<(), Fallback> {
    crate::time_parse::param_try_parse(&call.ctx, call.params.get("after_time")).await?;
    Ok(())
}

/// `render plain: "Enqueued #{fixer.fixer_name}..."`. `job_id` is
/// `Time.now.to_i + Random.rand(1000)`.
fn enqueued(call: &Call, fixer_name: &str) -> Response {
    let [hi, lo] = crate::routes::auth::crypto::random_bytes::<2>();
    let job_id = call.ctx.clock.now().timestamp() + i64::from(u16::from_be_bytes([hi, lo]) % 1000);
    plain(StatusCode::OK, format!("Enqueued {fixer_name} #{job_id}..."))
}

fn plain(status: StatusCode, body: String) -> Response {
    let mut res = Response::new(axum::body::Body::from(body));
    *res.status_mut() = status;
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    res
}

async fn tii_action(call: Call, fixer: Tii) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    after_time(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    if sdb::support_tii_candidates_exist(pool, fixer.name()).await? {
        return Err(Fallback("support_helpers turnitin fix with broken objects"));
    }
    Ok(enqueued(&call, &format!("TurnItIn {}", fixer.name())))
}

async fn tii_assignment_action(call: Call) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    let Some(raw) = call.params.get("id") else {
        return Ok(plain(StatusCode::BAD_REQUEST, "Missing assignment `id` parameter".into()));
    };
    after_time(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    // `params[:id].to_i`, then `Assignment.find`
    let id = crate::api::paginate::ruby_to_i(raw);
    let Some(account) = sdb::support_assignment_account(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `fix`: nothing to do unless the course has Turnitin settings
    let Some(account) = account else {
        return Err(Fallback::nil_method("root_account"));
    };
    if super::turnitin_resubmit::turnitin_settings(pool, account).await? {
        return Err(Fallback("support_helpers turnitin assignment fix"));
    }
    Ok(enqueued(&call, "TurnItIn AssignmentFixer"))
}

/// `lti_attachment`: every path short of both ids `render`s an options hash
/// with `text:`, which Rails no longer has, and raises (a 500, no report).
async fn tii_lti_attachment_action(call: Call) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    let has = |k| call.params.get(k).is_some();
    if has("submission_id") && has("attachment_id") {
        return Err(Fallback("support_helpers turnitin lti attachment fix"));
    }
    Ok(call.error(ApiError::Status(StatusCode::INTERNAL_SERVER_ERROR)))
}

async fn slm_course_action(call: Call) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    let Some(raw) = call.params.get("course_id") else {
        return Ok(plain(StatusCode::BAD_REQUEST, "Missing course id parameter".into()));
    };
    after_time(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    let course_id = crate::api::paginate::ruby_to_i(raw);
    // `fix`: `Course.find` (its `RecordNotFound` re-raised past `notify`)
    let Some((root, assignment_ids, _unported)) = sdb::support_course_recompute(pool, course_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let now = call.ctx.clock.now_naive();
    // `SubmissionLifecycleManager.recompute_course(course, update_grades: true)`
    canvas_db::modules_rows::recompute_slm_for_assignments(pool, course_id, root, &assignment_ids, true, false, now)
        .await
        .map_err(Fallback::after_write)?;
    let _ = canvas_db::submissions_grading::late_policy_applicator_for_course(
        pool,
        course_id,
        &assignment_ids,
        now,
    )
    .await
    .map_err(|e| match e {
        canvas_db::submissions_grading::GradeError::Db(err) => Fallback::after_write(err),
        _ => Fallback::AFTER_WRITE,
    })?;
    Ok(enqueued(&call, "CourseFixer"))
}

/// `params.require(key)`: missing or blank raises `ParameterMissing`.
fn require<'a>(call: &'a Call, key: &str) -> Result<&'a Param, Response> {
    match call.params.value(key) {
        Some(Param::Str(s)) if s.trim().is_empty() => Err(call.error(ApiError::param_missing(key))),
        Some(Param::Null) | None => Err(call.error(ApiError::param_missing(key))),
        Some(Param::List(l)) if l.is_empty() => Err(call.error(ApiError::param_missing(key))),
        Some(Param::Hash(h)) if h.is_empty() => Err(call.error(ApiError::param_missing(key))),
        Some(p) => Ok(p),
    }
}

async fn add_service_action(call: Call) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    // `run_fixer(ServiceAppender, vendor_code, product_code, service_name, service_actions)`:
    // the arguments are read before `run_fixer` parses `after_time`
    for key in ["vendor_code", "product_code", "service"] {
        if let Err(res) = require(&call, key) {
            return Ok(res);
        }
    }
    let actions: Vec<String> = match require(&call, "actions") {
        Err(res) => return Ok(res),
        Ok(Param::List(items)) if items.iter().all(|p| matches!(p, Param::Str(_) | Param::Num(_))) => {
            items
                .iter()
                .filter_map(|p| match p {
                    Param::Str(s) => Some(s.to_ascii_uppercase()),
                    Param::Num(n) => Some(n.to_string().to_ascii_uppercase()),
                    _ => None,
                })
                .collect()
        }
        // `.map(&:upcase)` on anything else raises
        Ok(_) => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'upcase'".into(),
            ));
        }
    };
    after_time(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    if sdb::support_active_tool_proxies_exist(pool).await? {
        let vc = call.params.get("vendor_code").unwrap_or("");
        let pc = call.params.get("product_code").unwrap_or("");
        let svc = call.params.get("service").unwrap_or("");
        let now = call.ctx.clock.now_naive();
        let rows = sdb::support_active_tool_proxies_for_family(pool, vc, pc).await?;
        for (id, raw) in rows {
            let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            let Some(arr) = val
                .get_mut("security_contract")
                .and_then(|sc| sc.get_mut("tool_service"))
                .and_then(|ts| ts.as_array_mut())
            else {
                continue;
            };
            if arr.is_empty() {
                continue;
            }
            arr.push(serde_json::json!({
                "service": svc,
                "action": &actions,
                "@type": "RestServiceProfile",
            }));
            if let Ok(updated) = serde_json::to_string(&val) {
                sdb::support_update_tool_proxy_raw_data(pool, id, &updated, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
    }
    Ok(enqueued(&call, "ServiceAppender"))
}

async fn resubmit_action(call: Call, raw: String) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    // `api_find(Assignment, params[:assignment_id])`, an argument to `run_fixer`
    let id = parse_local_id(&raw)?;
    let pool = call.ctx.app.db.default_pool();
    if sdb::support_assignment_account(pool, id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    after_time(&call).await?;
    // `fix`: a `plagiarism_resubmit` live event per submission, no rows
    Ok(enqueued(&call, "AssignmentResubmission"))
}
