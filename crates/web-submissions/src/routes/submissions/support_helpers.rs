//! `SupportHelpers::TurnitinController`, `PlagiarismPlatformController` and
//! `SubmissionLifecycleManageController`: site admin endpoints that run a
//! `SupportHelpers::Fixer`. Outside production `delay_if_production` runs the
//! fixer inline (`synchronous: true`), so the request does the fix, mails the
//! site admin (no rows), and answers `Enqueued <fixer_name>...`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_db::turnitin_rows as tii;
use chrono::NaiveDateTime;

use super::parse_local_id;
use super::turnitin_repair::{self, Fix};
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

/// SupportHelpers::Fixer defaults the lower bound to two months ago.
async fn after_time(call: &Call) -> Result<crate::time_parse::WideTime, Fallback> {
    let parsed = crate::time_parse::param_try_parse(&call.ctx, call.params.get("after_time")).await?;
    Ok(parsed.unwrap_or_else(|| call.ctx.clock.now_naive()
        .checked_sub_months(chrono::Months::new(2)).unwrap_or(NaiveDateTime::MIN).into()))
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

/// AssignmentFixer#fix_type_needed examines only the first broken
/// submission for an assignment. Student error 216 only resubmits.
#[derive(Clone, Copy)]
enum RepairKind {
    None,
    Resubmit,
    Remote(Fix),
}

fn repair_kind(raw: &str) -> Result<Option<RepairKind>, Fallback> {
    use canvas_core::yaml::Value as Y;
    let data = api::raised::yaml(raw)?;
    let Some(items) = hash(&data) else { return Ok(None) };
    fn hash(value: &Y) -> Option<&[(Y, Y)]> {
        match value {
            Y::Hash(v) | Y::HashWithIndifferentAccess(v) => Some(v),
            _ => None,
        }
    }
    fn get<'a>(items: &'a [(Y, Y)], name: &str) -> Option<&'a Y> {
        items
            .iter()
            .find(|(k, _)| matches!(k, Y::Symbol(s) | Y::Str(s) if s == name))
            .map(|(_, v)| v)
    }
    let code = |v| hash(v).and_then(|h| get(h, "error_code")).and_then(|v| match v {
        Y::Int(n) => Some(*n),
        _ => None,
    });
    let any_206 = items.iter().any(|(_, v)| code(v) == Some(206));
    if !any_206 && !matches!(get(items, "status"), Some(Y::Str(s)) if s == "error") {
        return Ok(None);
    }
    Ok(Some(match get(items, "student_error").and_then(code) {
        Some(204) => RepairKind::Remote(Fix::Course),
        Some(216) => RepairKind::Resubmit,
        _ if get(items, "assignment_error").and_then(code) == Some(206) => RepairKind::Remote(Fix::Create),
        _ if get(items, "assignment_error").and_then(code) == Some(419) => RepairKind::Remote(Fix::Update),
        _ if any_206 => RepairKind::Remote(Fix::Create),
        _ => RepairKind::None,
    }))
}

async fn repair(call: &Call, fixer: Tii, assignment: Option<i64>) -> Result<(), Fallback> {
    let after = after_time(call).await?;
    let before = call.ctx.clock.now_naive() - chrono::TimeDelta::hours(1);
    fix(call, fixer, assignment, after, before).await.map(|_| ())
}

/// The fixer's `fix`. Returns `broken_count`, which `broken_objects`
/// memoizes before anything is fixed.
async fn fix(
    call: &Call,
    fixer: Tii,
    assignment: Option<i64>,
    after: crate::time_parse::WideTime,
    before: NaiveDateTime,
) -> Result<usize, Fallback> {
    // Nested AssignmentFixers are created during the job, after the outer
    // fixer's window was frozen at enqueue time.
    let nested_before = call.ctx.clock.now_naive() - chrono::TimeDelta::hours(1);
    let pool = call.ctx.app.db.default_pool();
    let mut pending = Vec::new();
    let mut checks = Vec::new();
    let mut repairs = Vec::new();
    let mut broken = 0;
    match fixer {
        Tii::Md5 | Tii::Error2305 => {
            let pattern = if matches!(fixer, Tii::Md5) {
                "%MD5 not authenticated%"
            } else {
                "%2305%"
            };
            let ids = tii::broken_assignments(pool, pattern, after).await?;
            broken = ids.len();
            for id in ids {
                if let Some(Some(account)) = sdb::support_assignment_account(pool, id).await? {
                    if !tii::turnitin_settings(pool, account).await? { continue }
                    repairs.push((id, if matches!(fixer, Tii::Md5) { Fix::Md5 } else { Fix::Create }));
                    for row in tii::broken_submissions(pool, Some(id), after, nested_before, &["%error%"]).await? {
                        if repair_kind(&row.turnitin_data)?.is_some() { pending.push(row); }
                    }
                }
            }
        }
        Tii::Shard => {
            let cutoff = if assignment.is_some() { before } else { nested_before };
            let mut rows = tii::broken_submissions(pool, assignment, after, cutoff, &["%error%"]).await?;
            if assignment.is_none() {
                // ShardFixer selects assignments in its original window. Each
                // nested fixer then sees all eligible rows of that assignment.
                let assignments: std::collections::HashSet<_> = rows.iter()
                    .filter(|row| row.updated_at < before)
                    .map(|row| row.assignment_id)
                    .collect();
                broken = assignments.len();
                rows.retain(|row| assignments.contains(&row.assignment_id));
            }
            let mut kinds = std::collections::HashMap::new();
            for row in rows {
                let Some(kind) = repair_kind(&row.turnitin_data)? else { continue };
                if assignment.is_some() {
                    broken += 1;
                }
                if !tii::turnitin_settings(pool, row.account_id).await? { continue }
                match *kinds.entry(row.assignment_id).or_insert(kind) {
                    RepairKind::None => {}
                    RepairKind::Resubmit => pending.push(row),
                    RepairKind::Remote(fix) => {
                        if !repairs.iter().any(|(id, _)| *id == row.assignment_id) {
                            repairs.push((row.assignment_id, fix));
                        }
                        pending.push(row);
                    }
                }
            }
        }
        Tii::Pending | Tii::Expired => {
            let patterns: &[&str] = if matches!(fixer, Tii::Expired) {
                &[
                    "%:status: pending\n:status: error\n:assignment_error: !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n  error_code: 217%",
                ]
            } else {
                &[
                    "--- \n:last_processed_attempt: _\n",
                    "--- \n:last_processed_attempt: _\nattachment_________: \n  :status: pending\n",
                    "--- \n:last_processed_attempt: _\nattachment_________: \n  :status: pending\n  :object_id: \"_________\"\n",
                ]
            };
            for row in tii::broken_submissions(pool, None, after, before, patterns).await? {
                if matches!(fixer, Tii::Pending) && row.turnitin_data.contains(":object_id:") {
                    checks.push(row);
                } else {
                    broken += 1;
                    pending.push(row);
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut lead = |row: &tii::Repair| version_lead(fixer, seen.insert(row.assignment_id));
    // AssignmentFixer resubmits each assignment's broken rows before
    // moving on to the next assignment. Preserve this order for versions.
    for (id, fix) in repairs {
        turnitin_repair::repair(call, id, fix).await.map_err(Fallback::after_write)?;
        for row in pending.iter().filter(|r| r.assignment_id == id) {
            resubmit_row(call, row, lead(row)).await.map_err(Fallback::after_write)?;
        }
        pending.retain(|r| r.assignment_id != id);
    }
    for row in &pending {
        resubmit_row(call, row, lead(row)).await.map_err(Fallback::after_write)?;
    }
    for row in &checks {
        turnitin_repair::check_status(call, row).await.map_err(Fallback::after_write)?;
    }
    Ok(broken)
}

/// `SupportHelpers::Tii::<name>#fix` for the job worker, with the fixer's
/// `@after_time` (and `@assignment` for `AssignmentFixer`). Returns
/// `prettify_broken_count`.
pub async fn run_tii_fix(
    call: &Call,
    name: &str,
    assignment: Option<i64>,
    after: crate::time_parse::WideTime,
    before: NaiveDateTime,
) -> Result<String, Fallback> {
    let (fixer, object) = match name {
        "MD5Fixer" => (Tii::Md5, "assignment"),
        "Error2305Fixer" => (Tii::Error2305, "assignment"),
        "ShardFixer" => (Tii::Shard, "assignment"),
        "AssignmentFixer" => (Tii::Shard, "submission"),
        "StuckInPendingFixer" => (Tii::Pending, "submission"),
        "ExpiredAccountFixer" => (Tii::Expired, "submission"),
        _ => return Err(Fallback::raised("NameError", format!("uninitialized constant SupportHelpers::Tii::{name}"))),
    };
    // AssignmentFixer#fix returns early without Turnitin settings; `fix`
    // skips those rows too, and counts the same bad submissions
    let n = fix(call, fixer, assignment.filter(|_| name == "AssignmentFixer"), after, before).await?;
    Ok(pretty(n, object))
}

/// `"#{count} #{name.pluralize(count)}"`
fn pretty(n: usize, object: &str) -> String {
    if n == 1 { format!("1 {object}") } else { format!("{n} {object}s") }
}

/// The version yaml follows `attributes`, whose keys come in the order the
/// fixer read them: `AssignmentFixer#fix_type_needed` (Shard and Assignment
/// fixers) reads `broken_objects.first.turnitin_data`, so only an
/// assignment's first resubmitted row has it early.
fn version_lead(fixer: Tii, first_of_assignment: bool) -> &'static [&'static str] {
    match fixer {
        Tii::Shard if first_of_assignment => &["assignment_id", "turnitin_data", "workflow_state", "grade", "id"],
        Tii::Pending | Tii::Expired => &["workflow_state", "grade", "id"],
        _ => &["assignment_id", "workflow_state", "grade", "id"],
    }
}

async fn resubmit_row(call: &Call, row: &tii::Repair, lead: &[&str]) -> Result<(), Fallback> {
    super::turnitin_resubmit::resubmit(call, row.course_id, row.account_id, row.assignment_id, row.turnitin_enabled, row.id).await?;
    canvas_db::submissions_grading::refresh_plagiarism_version(call.ctx.app.db.default_pool(), row.id, lead).await?;
    Ok(())
}

async fn tii_action(call: Call, fixer: Tii) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    repair(&call, fixer, None).await?;
    Ok(enqueued(&call, &format!("TurnItIn {}", fixer.name())))
}

async fn tii_assignment_action(call: Call) -> Outcome {
    if let Some(res) = guard(&call).await? {
        return Ok(res);
    }
    let Some(raw) = call.params.get("id") else {
        return Ok(plain(StatusCode::BAD_REQUEST, "Missing assignment `id` parameter".into()));
    };
    let pool = call.ctx.app.db.default_pool();
    let id = crate::api::paginate::ruby_to_i(raw);
    let Some(account) = sdb::support_assignment_account(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if account.is_none() {
        return Err(Fallback::nil_method("root_account"));
    }
    repair(&call, Tii::Shard, Some(id)).await?;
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
        after_time(&call).await?;
        let pool = call.ctx.app.db.default_pool();
        let id = |name| crate::api::paginate::ruby_to_i(call.params.get(name).unwrap_or_default());
        let aid = id("attachment_id");
        let Some(sub) = canvas_db::submissions_grading::load_submission_by_id(pool, id("submission_id")).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !canvas_db::lti_rows::attachment_exists(pool, aid).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        if tii::assignment_external_tool_tag(pool, sub.assignment_id).await?.is_none() {
            return Err(Fallback::nil_method("content"));
        }
        let key = format!("attachment_{aid}");
        let data = sub.turnitin_data.as_deref().map(api::raised::yaml).transpose()?;
        let asset = data.as_ref().and_then(|d| d.get(&key))
            .filter(|v| !matches!(v, canvas_core::yaml::Value::Nil))
            .ok_or_else(|| Fallback::nil_method("[]"))?;
        turnitin_repair::update_attachment(&call, sub.assignment_id, sub.user_id, aid, asset)
            .await.map_err(Fallback::after_write)?;
        return Ok(enqueued(&call, "TurnItIn LtiAttachmentFixer"));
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
