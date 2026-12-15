//! Route group `accessibility` (rust/docs/route-groups.md): the accessibility
//! checker, scans, previews and fixes.

mod extra;

/// The `SystemStackError` Ruby's checker raises past its walk depth, which
/// `HtmlChecker` does not rescue; the scan row Rails saved first stays.
pub(crate) fn check_raised(u: canvas_a11y::Unsupported) -> Fallback {
    // write-safety: Rails' 500 page, never a proxy (callers commit first)
    Fallback::raised("SystemStackError", u.0.to_string())
}

/// `ResourceScannerService#scan_resource` rescues the insert of a path
/// exceeding the varchar limit. It has already removed rescannable issues
/// and checked the course limit, but the bulk create rolls back as a unit.
pub(crate) async fn path_error(
    pool: &canvas_db::PgPool,
    course: i64,
    scan: i64,
    issues: &[canvas_a11y::Issue],
    now: NaiveDateTime,
) -> Result<Option<String>, Fallback> {
    use canvas_core::yaml::{self, Value as Y};
    if !issues.iter().any(|i| i.path.chars().count() > 1024) {
        return Ok(None);
    }
    let (name, _) = canvas_db::notify_store::course_names(pool, course).await?;
    let cause = "ERROR:  value too long for type character varying(1024)\n";
    let message = format!("PG::StringDataRightTruncation: {cause} caused by {cause}");
    let data = yaml::encode(&Y::Hash(vec![
        (Y::Str("progress_id".into()), Y::Int(scan)),
        (Y::Str("course_id".into()), Y::Int(course)),
        (Y::Str("course_name".into()), Y::Str(name)),
        (Y::Str("exception_message".into()), Y::Str(message.clone())),
        (Y::Str("hostname".into()), Y::Str(api::error_report::hostname())),
        (Y::Str("pid".into()), Y::Int(std::process::id().into())),
    ]));
    let id = canvas_db::auth_error_reports::insert_captured(
        pool, "resource_accessibility_scan", &message, &api::error_report::unknown_email(), None, &data, now,
    ).await?;
    Ok(Some(id.to_string()))
}

/// What `ContentLoader` or `HtmlFixer` raises out of the action.
fn fix_failure(f: canvas_a11y::fix::Failure) -> Fallback {
    match f {
        canvas_a11y::fix::Failure::Raised(class, message) => Fallback::raised(class, message),
        canvas_a11y::fix::Failure::Unsupported(u) => crate::user_content::html_error(u, "a11y fix input"),
    }
}
mod rules;

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use canvas_db::accessibility_scans::{self as db, Filters, ResourceColumn, ResourceTable, Scan, Sort, SortKey};
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Kind, Lookup, Target};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use canvas_policy::Policy;
use chrono::{NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};

use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::{AccountShell, Crumb, Page as HtmlPage, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{course_id}/accessibility/course_scan", ported(get(course_scan).post(create_course_scan)))
        .route("/courses/{course_id}/accessibility/issue_summary", ported(get(issue_summary)))
        .route("/courses/{course_id}/accessibility/resource_scan", ported(get(resource_scan)))
        .route("/courses/{course_id}/accessibility/resource_scan/poll", ported(get(resource_scan_poll)))
        .route(
            "/courses/{course_id}/accessibility/resource_scan/{id}/close_issues",
            ported(patch(resource_scan_close_issues)),
        )
        .route("/courses/{course_id}/accessibility/preview", ported(get(preview_show).post(preview_create)))
        .route(
            "/courses/{course_id}/accessibility/issues",
            ported(post(extra::issues_create).patch(extra::issues_update).put(extra::issues_update)),
        )
        .route(
            "/courses/{course_id}/accessibility/generate/alt_text",
            ported(post(extra::generate_alt_text)),
        )
        .route(
            "/courses/{course_id}/accessibility/generate/table_caption",
            ported(post(extra::generate_table_caption)),
        )
        .route("/courses/{course_id}/accessibility_issues/{id}", ported(patch(update_issue).put(update_issue)))
        .route("/accounts/{account_id}/accessibility", ported(get(account_accessibility_html)))
        .route(
            "/api/v1/accounts/{account_id}/accessibility_issue_summary",
            ported(get(account_issue_summary)),
        )
        .route(
            "/api/v1/accounts/{account_id}/accessibility_issue_summary.json",
            ported(get(account_issue_summary)),
        )
        .route(
            "/api/v1/users/{user_id}/educator_accessibility_course_scan",
            ported(post(extra::educator_course_scan_create)),
        )
        .route(
            "/api/v1/users/{user_id}/educator_accessibility_course_statistics",
            ported(get(extra::educator_course_statistics_index)),
        )
}

pub(self) type Outcome = Result<Response, Fallback>;

/// What the actions read from the request beyond [`Call`].
pub(self) struct Extra {
    course: String,
    /// `request.query_parameters`, raw, for the nested `filters[...]` params.
    query: Vec<(String, String)>,
    accept: Option<String>,
    pub(self) xhr: bool,
    pub(self) headers: axum::http::HeaderMap,
    pub(self) uri: axum::http::Uri,
}

pub(self) fn extra(course: String, req: &Request) -> Extra {
    let query = form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let h = |name| req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let xhr = h(HeaderName::from_static("x-requested-with")).as_deref() == Some("XMLHttpRequest");
    Extra {
        course,
        query,
        accept: h(header::ACCEPT),
        xhr,
        headers: req.headers().clone(),
        uri: req.uri().clone(),
    }
}

/// `render status: :forbidden` without a template (`ActionView::MissingTemplate`):
/// rescued by `rescue_expected_error_type` as an unreported 500 page/XHR JSON.
pub(self) async fn missing_template(call: &Call, x: &Extra, course_id: i64) -> Outcome {
    let is_html = x
        .accept
        .as_deref()
        .is_none_or(|a| a.contains("text/html") || a.contains("*/*"));
    let mut req = crate::routes::eportfolios::page_req_from_call(call, &x.headers, &x.uri, is_html);
    crate::page::error_pages::render_missing_template_at(
        &mut req,
        &x.headers,
        crate::page::error_pages::ErrorAt::new("Course", course_id, None),
    )
    .await
}

/// `after_action :cache_buster` on what the action rendered (a
/// `before_action` refusal halts before it).
pub(self) async fn busted(xhr: bool, out: impl std::future::Future<Output = Outcome>) -> Outcome {
    out.await.map(|res| {
        if res.extensions().get::<crate::page::FlashSwept>().is_some() {
            res
        } else {
            crate::routes::auth::login_redirect::cache_buster(xhr, res)
        }
    })
}

async fn course_scan(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| busted(x.xhr, show_course_scan(call, x))).await
}

async fn create_course_scan(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, queue_course_scan(call, x))).await
}

async fn issue_summary(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| busted(x.xhr, show_issue_summary(call, x))).await
}

async fn resource_scan(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| busted(x.xhr, index_resource_scans(call, x))).await
}

async fn resource_scan_poll(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| busted(x.xhr, poll_resource_scans(call, x))).await
}

async fn resource_scan_close_issues(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, close_scan_issues(call, x, id))).await
}

async fn preview_show(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| busted(x.xhr, show_preview(call, x))).await
}

async fn preview_create(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, create_preview(call, x))).await
}

async fn update_issue(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, patch_issue(call, x, id))).await
}

/// `check_authorized_action`'s `render_unauthorized_action`: a
/// `before_action`, so `cache_buster` never runs on the 401 page.
pub(self) fn refused(course: i64) -> Fallback {
    let at = crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Course", course, None) };
    Fallback::unauthorized_at(at)
}

/// The course after `require_context` and the controllers'
/// `check_authorized_action`: the checker is on, and the user may read or
/// update the course.
pub(self) struct Checked<'a> {
    pub(self) course: i64,
    pub(self) env: Env<'a>,
    pub(self) account: Target,
    pub(self) site_admin: Option<Target>,
    pub(self) zone: crate::routes::calendar::tz::CalTz,
}

pub(self) async fn check<'a>(call: &'a Call, x: &Extra) -> Result<Result<Checked<'a>, Response>, Fallback> {
    let ctx = &call.ctx;
    let login = ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?;
    let me = login.user.id;
    let pool = ctx.app.db.default_pool();
    let profile = canvas_db::users::profile(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let root = canvas_db::accounts::layout(pool, ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    // `set_locale`, with the browser source's `browser_locale` save
    crate::api::locale::english(ctx, crate::api::locale::Context::None).await?;
    let zone = crate::time_parse::account_zone(
        profile
            .time_zone
            .as_deref()
            .or(root.default_time_zone.as_deref()),
    );

    // require_context: `api_find(Course.active, params[:course_id])`
    let id = crate::api::find::course_id(call, &x.course)
        .await?
        .ok_or_else(|| Fallback::not_found_at(crate::page::error_pages::ErrorAt::default()))?;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let course = Target::load(&env, ContextRef::Course(id))
        .await?
        .ok_or_else(|| Fallback::not_found_at(crate::page::error_pages::ErrorAt::default()))?;
    let Kind::Course { course: row } = &course.kind else {
        unreachable!("a course target")
    };
    if row.workflow_state == "deleted" {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::default()));
    }

    // `@context.a11y_checker_enabled?`
    let account = Target::load(&env, ContextRef::Account(row.account_id))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let enabled = (env.feature_enabled(&account, "a11y_checker").await?
        && env.lookup(&course, "a11y_checker_eap", Lookup::default()).await?.is_some()
        && env.feature_enabled(&course, "a11y_checker_eap").await?)
        || env.feature_enabled(&account, "a11y_checker_ga1").await?;
    if !enabled {
        // AccessibilityIssuesController uses render_unauthorized_action.
        // The other controllers render status: :forbidden without a view.
        if x.uri.path().contains("/accessibility_issues/") {
            return Err(refused(id));
        }
        return Ok(Err(missing_template(call, x, id).await?));
    }

    // authorized_action(@context, @current_user, [:read, :update])
    if !grants_any(&env, me, id, &["read", "update"], ctx.clock.now_naive()).await? {
        return Err(refused(id));
    }
    let site_admin = match site_admin_id {
        Some(sa) => Target::load(&env, ContextRef::Account(sa)).await?,
        None => None,
    };
    Ok(Ok(Checked { course: id, env, account, site_admin, zone }))
}

/// `course.grants_any_right?(user, *rights)`.
pub(self) async fn grants_any(env: &Env<'_>, me: i64, course: i64, rights: &[&str], now: NaiveDateTime) -> Result<bool, Fallback> {
    let facts = load(env.pool, &Scope { users: vec![UserId(me)], courses: vec![CourseId(course)], ..Default::default() })
        .await?;
    let c = &facts.courses[&CourseId(course)];
    let granted = PolicyFlags::new(env.registry)
        .settle(env, |flags| {
            let p = Policy::new(&facts, flags, now);
            rights.iter().any(|r| p.grants(c, Some(UserId(me)), r))
        })
        .await?;
    Ok(granted)
}

/// `time&.iso8601` in UTC.
pub(self) fn iso8601(t: NaiveDateTime) -> String {
    api::json::time(Utc.from_utc_datetime(&t))
}

async fn show_course_scan(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let Some(progress) = db::last_course_scan(c.env.pool, c.course).await? else {
        return head(&x, StatusCode::NOT_FOUND);
    };
    Ok(call.json(json!({
        "id": progress.id,
        "workflow_state": progress.workflow_state,
        "created_at": iso8601(progress.created_at),
    })))
}

/// `CourseScanController#create`: `CourseScanService.queue_course_scan`.
/// Keep the Rails job format for scans the native worker cannot process.
async fn queue_course_scan(call: Call, x: Extra) -> Outcome {
    use canvas_jobs::kinds::accessibility_course_scan::{self as scan, SCAN_TAG};
    use canvas_jobs::queue::{Options, Strand};
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let pool = c.env.pool;
    let clock = call.ctx.clock;
    let render = |p: &canvas_jobs::progress::Progress| {
        call.json(json!({ "id": p.id, "workflow_state": p.workflow_state, "created_at": iso8601(p.created_at) }))
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let last = canvas_jobs::progress::last(&mut conn, SCAN_TAG, "Course", c.course).await?;
    if let Some(p) = last.filter(|p| p.pending()) {
        return Ok(render(&p));
    }
    if canvas_db::nav_tabs::accessibility_resource_count(pool, c.course).await? > 1000 {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Course exceeds accessibility scan limit" }),
        ));
    }
    let now = move || clock.now_naive();
    let env = canvas_jobs::worker::Env { pool, flags: c.env.registry, local: c.env.local, now: &now };
    let use_ruby_job = scan::unsupported(&env, c.course)
        .await
        .map_err(Fallback::after_write)?
        .is_some();
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = shard * 10_000_000_000_000 + c.course;
    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    let progress = canvas_jobs::progress::create(&mut tx, SCAN_TAG, "Course", c.course, None, now()).await?;
    if use_ruby_job {
        let mut opts = canvas_jobs::ruby::progress_job_options(
            canvas_jobs::ruby::shard_id_from_default(shard),
        );
        opts.strand = Strand::N(SCAN_TAG.into(), Some(global.to_string()));
        opts.singleton = Some(format!("{SCAN_TAG}_{global}"));
        canvas_jobs::ruby::progress_process_job(
            &mut tx,
            &progress,
            canvas_jobs::ruby::Target::Class("Accessibility::CourseScanService".into()),
            "scan",
            vec![],
            vec![],
            opts,
            false,
            now(),
        )
        .await
        .map_err(Fallback::after_write)?;
    } else {
        let opts = Options {
            strand: Strand::N(SCAN_TAG.into(), Some(global.to_string())),
            singleton: Some(format!("{SCAN_TAG}_{global}")),
            ..canvas_jobs::progress::job_options()
        };
        let job = canvas_jobs::Job::AccessibilityCourseScan { progress_id: progress.id };
        canvas_jobs::progress::process_job(&mut tx, &progress, &job, opts, now(), shard)
            .await
            .map_err(Fallback::after_write)?;
    }
    tx.commit().await?;
    Ok(render(&progress))
}

/// `head status`: no body, and the content type of the format Rails
/// negotiated from `Accept`.
fn head(x: &Extra, status: StatusCode) -> Outcome {
    let accept = x.accept.as_deref().unwrap_or("");
    let is_json = accept
        .split(',')
        .next()
        .is_some_and(|m| m.trim().starts_with("application/json"));
    let mut res = status.into_response();
    let ct = if is_json { "application/json" } else { "text/html" };
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    Ok(res)
}

/// `params[:filters]` and `params[:search]` as `apply_accessibility_filters`
/// reads them.
fn filters(call: &Call, x: &Extra, zone: &crate::routes::calendar::tz::CalTz) -> Result<Filters, Fallback> {
    let query = &x.query;
    let mut lists: HashMap<&str, Vec<String>> = HashMap::new();
    let mut scalar = None;
    for (k, v) in query {
        if k == "filters" {
            scalar = Some(v.as_str());
            continue;
        }
        let Some(rest) = k.strip_prefix("filters[") else { continue };
        let Some((name, tail)) = rest.split_once(']') else { continue };
        let values = lists.entry(name).or_default();
        match tail {
            "[]" => values.push(v.clone()),
            // a scalar sub-param: the last one wins, and blank is absent
            "" => {
                values.clear();
                if !v.is_empty() {
                    values.push(v.clone());
                }
            }
            _ => continue,
        }
    }
    if scalar.is_some_and(|s| !s.is_empty()) {
        return Err(Fallback::raised(
            "TypeError",
            "no implicit conversion of Symbol into Integer".into(),
        ));
    }
    let given = |name: &str| lists.get(name).filter(|v| !v.is_empty());
    let mut f = Filters::default();
    let now_utc = call.ctx.clock.now_naive();
    if let Some(s) = given("fromDate").and_then(|v| v.last()) {
        if let Ok(Some(utc)) = crate::time_parse::zone_parse(&zone, s, now_utc) {
            let local_date = zone.utc_to_local(utc).date();
            if let Some(bod) = local_date.and_hms_opt(0, 0, 0) {
                f.from_date = Some(crate::time_parse::local_to_utc(&zone, bod));
            }
        }
    }
    if let Some(s) = given("toDate").and_then(|v| v.last()) {
        if let Ok(Some(utc)) = crate::time_parse::zone_parse(&zone, s, now_utc) {
            let local_date = zone.utc_to_local(utc).date();
            if let Some(eod) = local_date.and_hms_micro_opt(23, 59, 59, 999_999) {
                f.to_date = Some(crate::time_parse::local_to_utc(&zone, eod));
            }
        }
    }
    if let Some(rules) = given("ruleTypes") {
        f.rule_types = rules.clone();
    }
    if let Some(states) = given("workflowStates") {
        f.workflow_states = states.clone();
    }
    if let Some(types) = given("artifactTypes") {
        f.resource_columns = Some(
            [
                ("wiki_page", ResourceColumn::WikiPage),
                ("assignment", ResourceColumn::Assignment),
                ("discussion_topic", ResourceColumn::DiscussionTopic),
                ("announcement", ResourceColumn::Announcement),
                ("syllabus", ResourceColumn::Syllabus),
            ]
            .into_iter()
            .filter(|(name, _)| types.iter().any(|t| t == name))
            .map(|(_, c)| c)
            .collect(),
        );
    }
    // apply_search_term_filter
    if let Some(term) = call.params.get("search").map(ruby_strip).filter(|t| !t.is_empty()) {
        let escaped = term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        f.search = Some(format!("%{}%", escaped.to_lowercase()));
    }
    Ok(f)
}

/// `String#strip`: ASCII whitespace and NUL.
fn ruby_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0' || c == '\x0b')
}

async fn show_issue_summary(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let f = filters(&call, &x, &c.zone)?;
    let s = db::summary(c.env.pool, c.course, &f).await?;
    let by_rule: Map<String, Value> = s.by_rule_type.into_iter().map(|(rule, n)| (rule, json!(n))).collect();
    Ok(call.json(json!({ "active": s.active, "resolved": s.resolved, "by_rule_type": by_rule })))
}

/// `ResourceScanController::ALLOWED_SORTS` and `apply_sorting`.
async fn sort(call: &Call, c: &Checked<'_>) -> Result<Sort, Fallback> {
    let desc = call.params.get("direction").is_some_and(|d| d.to_lowercase() == "desc");
    let key = match call.params.get("sort").unwrap_or("") {
        "resource_type" => SortKey::ResourceType,
        "resource_workflow_state" => SortKey::ResourceWorkflowState,
        "resource_updated_at" => SortKey::ResourceUpdatedAt,
        "issue_count" => SortKey::IssueCount { closed_tiebreak: close_issues(c).await? },
        _ => SortKey::ResourceName,
    };
    Ok(Sort { key, desc })
}

/// `Account#a11y_checker_close_issues?` on the course's account.
async fn close_issues(c: &Checked<'_>) -> Result<bool, Fallback> {
    let Some(sa) = &c.site_admin else { return Ok(false) };
    Ok(c.env.feature_enabled(sa, "a11y_checker_close_issues").await?
        && (c.env.feature_enabled(&c.account, "a11y_checker").await?
            || c.env.feature_enabled(sa, "a11y_checker_ga2_features").await?))
}

async fn index_resource_scans(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let f = filters(&call, &x, &c.zone)?;
    let sort = sort(&call, &c).await?;
    let pool = c.env.pool;
    let total = db::count_scans(pool, c.course, &f).await?;
    let page = Page::from_params(&call.params, total as usize).ok_or(Fallback::INVALID_PAGE)?;
    let out = if page.current > page.last() || total == 0 {
        Vec::new()
    } else {
        let range = page.range();
        let scans = db::scans_page(pool, c.course, &f, sort, page.per_page, range.start as i64).await?;
        scans_json(pool, &scans).await?
    };
    let base = format!("/courses/{}/accessibility/resource_scan", c.course);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `scan_attributes` for each scan, with its issues (`preload(:accessibility_issues)`).
pub(self) async fn scans_json(pool: &canvas_db::PgPool, scans: &[Scan]) -> Result<Vec<Value>, Fallback> {
    let ids: Vec<i64> = scans.iter().map(|s| s.id).collect();
    let issues = db::issues_for_scans(pool, &ids).await?;
    let mut out = Vec::with_capacity(scans.len());
    for scan in scans {
        let scan_issues: Vec<&db::Issue> = issues.iter().filter(|i| i.accessibility_resource_scan_id == scan.id).collect();
        out.push(scan_json(pool, scan, &scan_issues).await?);
    }
    Ok(out)
}

/// `ResourceScanController#poll`.
async fn poll_resource_scans(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let pool = c.env.pool;
    // `params[:scan_ids]&.split(",")&.map(&:to_i)`: `split` drops trailing empties
    let raw = match call.params.value("scan_ids") {
        None | Some(Param::Null) => "",
        Some(p) => p.text().ok_or_else(|| {
            Fallback::raised(
                "NoMethodError",
                format!("undefined method 'split' for {}", crate::api::raised::receiver(p)),
            )
        })?,
    };
    let mut parts: Vec<&str> = raw.split(',').collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    let ids: Vec<i64> = parts.iter().map(|p| crate::routes::calendar::ruby_to_i_underscores(p)).collect();
    if ids.is_empty() {
        return Ok(call.json(json!({ "scans": [] })));
    }
    let max = canvas_db::groups_collab_store::setting_get(pool, "accessibility_resource_scan_poll_max_ids")
        .await?
        .map_or(10, |v| crate::routes::calendar::ruby_to_i_underscores(&v));
    if ids.len() as i64 > max {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": format!("Too many scan IDs. Maximum allowed: {max}") }),
        )));
    }
    let scans = db::scans_by_ids(pool, c.course, &ids).await?;
    Ok(call.json(json!({ "scans": scans_json(pool, &scans).await? })))
}

/// `ResourceScanController#close_issues` (`BulkCloseIssuesService`). Reopening
/// re-scans the resource in a Ruby job, which stays on Rails.
async fn close_scan_issues(call: Call, x: Extra, raw_id: String) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    // `check_close_issues_feature_flag`
    // `before_action :check_close_issues_feature_flag`
    if !close_issues(&c).await? {
        return Err(refused(c.course));
    }
    let pool = c.env.pool;
    let not_found = || call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "error": "Scan not found" })));
    let scan = match crate::api::find::find_id(&raw_id)? {
        Some(id) => db::scan_by_id(pool, id).await?,
        None => None,
    };
    let Some(scan) = scan.filter(|s| s.course_id == c.course) else {
        return Ok(not_found());
    };
    let close = matches!(call.params.value("close"), Some(Param::Str(s)) if s == "true") || matches!(call.params.value("close"), Some(Param::Bool(true)));
    let failed = |msg: &str| call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": msg })));
    if !close {
        if scan.closed_at.is_none() {
            return Ok(failed("Resource is not closed"));
        }
        return extra::reopen_scan_issues(&call, &c, &scan).await;
    }
    if scan.closed_at.is_some() {
        return Ok(failed("Resource is already closed"));
    }
    let me = call.ctx.login.as_ref().expect("check() requires a user").user.id;
    db::bulk_close_issues(pool, scan.id, me, call.ctx.clock.now_naive()).await?;
    let scan = db::scan_by_id(pool, scan.id).await?.ok_or(Fallback::AFTER_WRITE)?;
    let mut out = scans_json(pool, std::slice::from_ref(&scan)).await.map_err(|_| Fallback::AFTER_WRITE)?;
    Ok(call.json(out.remove(0)))
}

/// `scan.resource` as `scan_attributes` names it, plus `context_url` and `resource_scan_path`.
struct Resource {
    id: i64,
    class: String,
    url: String,
    scan_path: Option<String>,
}

async fn resource(pool: &canvas_db::PgPool, scan: &Scan) -> Result<Option<Resource>, Fallback> {
    let course = scan.course_id;
    if scan.is_syllabus {
        return Ok(Some(Resource {
            id: course,
            class: "Syllabus".into(),
            url: format!("/courses/{course}/assignments/syllabus"),
            scan_path: Some(format!("/courses/{course}/syllabus")),
        }));
    }
    Ok(match (scan.wiki_page_id, scan.assignment_id, scan.discussion_topic_id, scan.announcement_id) {
        (Some(id), ..) => {
            Some(Resource { id, class: "WikiPage".into(), url: format!("/courses/{course}/pages/{id}"), scan_path: None })
        }
        (_, Some(id), ..) => {
            // belongs_to :assignment finds only `type = 'Assignment'` rows
            match db::resource_type(pool, ResourceTable::Assignments, id).await? {
                Some(Some(ref t)) if t == "Assignment" => Some(Resource {
                    id,
                    class: "Assignment".into(),
                    url: format!("/courses/{course}/assignments/{id}"),
                    scan_path: None,
                }),
                _ => None,
            }
        }
        (_, _, Some(id), _) => match db::resource_type(pool, ResourceTable::DiscussionTopics, id).await? {
            Some(t) => Some(Resource {
                id,
                class: t.unwrap_or_else(|| "DiscussionTopic".into()),
                url: format!("/courses/{course}/discussion_topics/{id}"),
                scan_path: None,
            }),
            None => None,
        },
        (_, _, _, Some(id)) => match db::resource_type(pool, ResourceTable::DiscussionTopics, id).await? {
            Some(Some(ref t)) if t == "Announcement" => Some(Resource {
                id,
                class: "Announcement".into(),
                url: format!("/courses/{course}/announcements/{id}"),
                scan_path: None,
            }),
            _ => None,
        },
        _ => None,
    })
}

/// `ResourceScanController#scan_attributes`.
async fn scan_json(pool: &canvas_db::PgPool, scan: &Scan, issues: &[&db::Issue]) -> Result<Value, Fallback> {
    let r = resource(pool, scan).await?;
    let mut h = Map::new();
    h.insert("id".into(), json!(scan.id));
    h.insert("course_id".into(), json!(scan.course_id));
    h.insert("resource_id".into(), json!(r.as_ref().map(|r| r.id)));
    h.insert("resource_type".into(), json!(r.as_ref().map(|r| r.class.as_str())));
    h.insert("resource_name".into(), json!(scan.resource_name));
    h.insert("resource_workflow_state".into(), json!(scan.resource_workflow_state));
    h.insert("resource_updated_at".into(), json!(scan.resource_updated_at.map(iso8601).unwrap_or_default()));
    h.insert("resource_url".into(), json!(r.as_ref().map(|r| r.url.as_str())));
    h.insert("resource_scan_path".into(), json!(r.as_ref().and_then(|r| r.scan_path.as_deref())));
    h.insert("workflow_state".into(), json!(scan.workflow_state));
    h.insert("error_message".into(), json!(scan.error_message.clone().unwrap_or_default()));
    h.insert("closed_at".into(), json!(scan.closed_at.map(iso8601)));
    if scan.workflow_state == "completed" {
        h.insert("issue_count".into(), json!(scan.issue_count));
        h.insert("closed_issue_count".into(), json!(issues.iter().filter(|i| i.workflow_state == "closed").count()));
        let active: Vec<Value> = issues.iter().filter(|i| i.workflow_state == "active").map(|i| issue_json(i)).collect();
        h.insert("issues".into(), Value::Array(active));
    }
    Ok(Value::Object(h))
}

/// `ResourceScanController#issue_attributes`.
fn issue_json(issue: &db::Issue) -> Value {
    let rule = rules::RULES.iter().find(|r| r.id == issue.rule_type);
    let meta = |raw: &Option<String>| -> Value {
        raw.as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or(Value::Null)
    };
    let why = match rule.and_then(|r| r.why.as_ref()) {
        None => Value::Null,
        Some(rules::Text::One(s)) => json!(s),
        Some(rules::Text::Many(v)) => json!(v),
    };
    json!({
        "id": issue.id,
        "rule_id": issue.rule_type,
        "element": meta(&issue.element),
        "display_name": rule.and_then(|r| r.display_name),
        "message": rule.and_then(|r| r.message),
        "why": why,
        "path": issue.node_path,
        "issue_url": rule.and_then(|r| r.link),
        "form": meta(&issue.form),
    })
}

#[derive(Clone, Copy)]
enum IssueResource {
    WikiPage(i64),
    Assignment(i64),
    DiscussionTopic(i64),
    Syllabus(i64),
}

fn issue_resource(issue: &db::IssueDetail) -> Result<IssueResource, Fallback> {
    if issue.is_syllabus {
        Ok(IssueResource::Syllabus(issue.course_id))
    } else if let Some(id) = issue.wiki_page_id {
        Ok(IssueResource::WikiPage(id))
    } else if let Some(id) = issue.assignment_id {
        Ok(IssueResource::Assignment(id))
    } else if let Some(id) = issue.discussion_topic_id.or(issue.announcement_id) {
        Ok(IssueResource::DiscussionTopic(id))
    } else {
        let class = if issue.attachment_id.is_some() { "Attachment" } else { "NilClass" };
        Err(Fallback::raised("ArgumentError", format!("Unsupported resource type: {class}")))
    }
}

async fn load_issue_resource(
    pool: &canvas_db::PgPool,
    target: IssueResource,
) -> Result<Option<db::ResourceContent>, canvas_db::Error> {
    match target {
        IssueResource::WikiPage(id) => db::load_wiki_page(pool, id, None).await,
        IssueResource::Assignment(id) => db::load_assignment(pool, id, None).await,
        IssueResource::DiscussionTopic(id) => db::load_discussion_topic(pool, id, None).await,
        IssueResource::Syllabus(course_id) => db::load_syllabus(pool, course_id).await,
    }
}

pub(self) fn param_opt_str(p: Option<&Param>) -> Option<String> {
    p.filter(|v| !matches!(v, Param::Null)).map(Param::ruby_to_s)
}

/// `find_resource`'s `context.<resources>.find(resource_id)`.
fn resource_id(p: Option<&Param>, course: i64) -> Result<i64, Fallback> {
    let nf = || {
        Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", course, None)
        })
    };
    match p {
        Some(Param::Str(s)) => crate::api::find::find_id(s)?.ok_or_else(nf),
        Some(Param::Num(n)) => n.parse::<i64>().map_err(|_| nf()),
        _ => Err(nf()),
    }
}

/// `Accessibility::PreviewController#show`.
async fn show_preview(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let raw_issue = call.params.get("issue_id").filter(|v| !v.trim().is_empty());
    let Some(raw_issue) = raw_issue else {
        return head(&x, StatusCode::BAD_REQUEST);
    };
    // `AccessibilityIssue.find(issue_id)`
    let issue = match crate::api::find::find_id(raw_issue)? {
        Some(id) => db::find_issue_by_id(c.env.pool, id).await?,
        None => None,
    };
    let Some(issue) = issue else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", c.course, None)
        }));
    };
    // ContentLoader checks staleness before attempting to read HTML.
    if issue.attachment_id.is_some() || (!issue.is_syllabus && issue.wiki_page_id.is_none()
        && issue.assignment_id.is_none() && issue.discussion_topic_id.is_none() && issue.announcement_id.is_none())
    {
        let file = match issue.attachment_id {
            Some(id) => canvas_db::files_store::attachment_by_id(c.env.pool, id).await?,
            None => None,
        }.ok_or_else(|| Fallback::nil_method("updated_at"))?;
        if file.updated_at.is_some_and(|updated| updated > issue.created_at) {
            return Ok(call.enc.render(
                StatusCode::CONFLICT,
                json!({ "error": "Resource has been updated since this issue was detected" }),
            ));
        }
        return Ok(call.enc.render(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "error": "Unsupported resource type: Attachment" }),
        ));
    }
    let target = issue_resource(&issue)?;
    let Some(res) = load_issue_resource(c.env.pool, target).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", c.course, None)
        }));
    };
    if res.updated_at.is_some_and(|u| u > issue.created_at) {
        return Ok(call.enc.render(
            StatusCode::CONFLICT,
            json!({ "error": "Resource has been updated since this issue was detected" }),
        ));
    }
    if let Some(path) = issue.node_path.as_deref().filter(|p| !p.trim().is_empty()) {
        let html = res.html.as_deref().unwrap_or("");
        match canvas_a11y::fix::preview_element(html, &issue.rule_type, path).map_err(fix_failure)? {
            Some((content, metadata)) => {
                let mut obj = Map::new();
                obj.insert("content".into(), json!(content));
                for (k, v) in metadata {
                    obj.insert(k, v);
                }
                Ok(call.json(Value::Object(obj)))
            }
            None => Ok(call.enc.render(
                StatusCode::NOT_FOUND,
                json!({ "error": format!("Element not found at path: {path}") }),
            )),
        }
    } else {
        Ok(call.json(json!({ "content": res.html })))
    }
}

/// `Accessibility::PreviewController#create`.
async fn create_preview(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let rule = param_opt_str(call.params.value("rule"));
    let content_type = param_opt_str(call.params.value("content_type")).unwrap_or_default();
    let content_id = call.params.value("content_id");
    let path = param_opt_str(call.params.value("path"));
    let value = param_opt_str(call.params.value("value"));

    let load = |id: Option<&Param>| {
        let id = resource_id(id, c.course);
        let content_type = content_type.as_str();
        let pool = c.env.pool;
        let course = c.course;
        async move {
            Ok::<_, Fallback>(match content_type {
                "Page" => db::load_wiki_page(pool, id?, Some(course)).await?,
                "Assignment" => db::load_assignment(pool, id?, Some(course)).await?,
                "DiscussionTopic" | "Announcement" => db::load_discussion_topic(pool, id?, Some(course)).await?,
                _ => return Err(Fallback::raised("ArgumentError", format!("Unsupported resource type: {content_type}"))),
            })
        }
    };
    let res = if content_type == "Syllabus" {
        db::load_syllabus(c.env.pool, c.course).await?
    } else if let Some(Param::List(ids)) = content_id {
        // find([ids]) returns an Array only if all requested rows exist.
        for id in ids.iter().filter(|id| !matches!(id, Param::Null)) {
            if load(Some(id)).await?.is_none() {
                return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", c.course, None)));
            }
        }
        return Err(Fallback::raised("ArgumentError", "Unsupported resource type: Array".into()));
    } else {
        load(content_id).await?
    };
    let Some(res) = res else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", c.course, None)
        }));
    };
    if canvas_a11y::fix::fix_parse_overflows(res.html.as_deref().unwrap_or("")) {
        return Err(check_raised(canvas_a11y::STACK_TOO_DEEP));
    }
    let Some(rule) = rule.filter(|r| rules::RULES.iter().any(|k| k.id == r)) else {
        return Err(Fallback::raised(
            "NoMethodError",
            if path.is_none() {
                "undefined method 'id' for class NilClass caused by undefined method 'sub' for nil".into()
            } else {
                "undefined method 'id' for class NilClass".into()
            },
        ));
    };
    let Some(path_str) = path.as_deref() else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "content": null, "path": null, "error": "undefined method 'sub' for nil" }),
        ));
    };
    if path_str.trim().is_empty() {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "content": null, "path": null, "error": format!("Element not found for path: {path_str}") }),
        ));
    }
    let outcome = canvas_a11y::fix::run_fix(
        res.html.as_deref().unwrap_or(""),
        &rule,
        path_str,
        value.as_deref(),
        true,
    )
    .map_err(fix_failure)?;

    let mut obj = Map::new();
    obj.insert("content".into(), json!(outcome.content));
    obj.insert("path".into(), json!(outcome.path));
    if let Some(err) = &outcome.error {
        obj.insert("error".into(), json!(err));
    }
    for (k, v) in outcome.metadata {
        obj.insert(k, v);
    }
    let status = if outcome.error.is_none() { StatusCode::OK } else { StatusCode::BAD_REQUEST };
    Ok(call.enc.render(status, Value::Object(obj)))
}

/// `AccessibilityIssuesController#update`.
async fn patch_issue(call: Call, x: Extra, raw_id: String) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let me = call.ctx.login.as_ref().expect("check verified login").user.id;
    // Course#tab_enabled?(TAB_ACCESSIBILITY) also requires a granular content permission
    let can_manage = grants_any(
        &c.env,
        me,
        c.course,
        &["manage_course_content_add", "manage_course_content_edit", "manage_course_content_delete"],
        call.ctx.clock.now_naive(),
    )
    .await?;
    if !can_manage {
        return Err(refused(c.course));
    }

    // `@context.accessibility_issues.find(params[:id])`
    let issue = match crate::api::find::find_id(&raw_id)? {
        Some(id) => db::find_course_issue(c.env.pool, c.course, id).await?,
        None => None,
    };
    let Some(issue) = issue else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", c.course, None)
        }));
    };

    let workflow_state = param_opt_str(call.params.value("workflow_state"));
    let Some(state) = workflow_state.as_deref().filter(|s| matches!(*s, "resolved" | "dismissed")) else {
        return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": "Invalid workflow_state" })));
    };

    let now = call.ctx.clock.now_naive();
    if state == "resolved" {
        if !call.params.has("value") {
            return Ok(call.enc.render(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "Value is required for resolved state" }),
            ));
        }
        let raw = call.params.value("value");
        if let Some(value) = raw.filter(|v| !matches!(v, Param::Str(_) | Param::Null)) {
            if value.blank() {
                return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": "Value is required for resolved state" })));
            }
            return Err(Fallback::no_method_on("strip", value));
        }
        let value = param_opt_str(raw);
        let allow_nil = matches!(issue.rule_type.as_str(), "img-alt" | "img-alt-filename" | "img-alt-length");
        let sanitized_value = match value.as_deref() {
            None if allow_nil => None,
            None => {
                return Ok(call.enc.render(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "error": "Value is required for resolved state" }),
                ));
            }
            Some(v) if v.trim().is_empty() => {
                return Ok(call.enc.render(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "error": "Value is required for resolved state" }),
                ));
            }
            Some(v) => Some(canvas_a11y::sanitize::clean_default(v).map_err(crate::user_content::gumbo_limit)?),
        };

        let target = issue_resource(&issue)?;
        let version_syllabus = matches!(target, IssueResource::Syllabus(_))
            && c.env.feature_enabled(&c.account, "syllabus_versioning").await?;
        let Some(res) = load_issue_resource(c.env.pool, target).await? else {
            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                page_no_cache: true,
                ..crate::page::error_pages::ErrorAt::new("Course", c.course, None)
            }));
        };
        if canvas_a11y::fix::fix_parse_overflows(res.html.as_deref().unwrap_or("")) {
            return Err(check_raised(canvas_a11y::STACK_TOO_DEEP));
        }
        let Some(path_str) = issue.node_path.as_deref() else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "error": "undefined method 'sub' for nil" }),
            ));
        };
        if path_str.trim().is_empty() {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "error": format!("Element not found for path: {path_str}") }),
            ));
        }
        let outcome = canvas_a11y::fix::run_fix(
            res.html.as_deref().unwrap_or(""),
            &issue.rule_type,
            path_str,
            sanitized_value.as_deref(),
            false,
        )
        .map_err(fix_failure)?;
        if let Some(err) = outcome.error {
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "error": err })));
        }
        let fixed_html = outcome.content.unwrap_or_default();

        let zone = crate::time_parse::request_zone(&call.ctx).await?;
        let graded = if let (IssueResource::DiscussionTopic(id), Some(aid)) = (target, res.extra_id) {
            use crate::routes::discussions::{ResolvedContext, topic_stream};
            let pool = c.env.pool;
            let topic = canvas_db::graphql_discussions::find_topic(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
            let course = canvas_db::serializer_rows::courses(pool, &[c.course]).await?.pop().ok_or(Fallback::NOT_FOUND)?;
            let ctx = ResolvedContext::Course(course);
            let users = if topic.published() && topic.group_category_id.is_none() {
                topic_stream::participants_with_visibility(pool, &ctx, &topic, now).await?
            } else {
                Vec::new()
            };
            let mut attrs = canvas_db::assignment_versions::load_attrs(pool, aid).await?;
            attrs.set("description", canvas_core::yaml::Value::Str(fixed_html.clone()));
            attrs.set("updated_at", canvas_db::assignment_versions::yaml_time(now));
            let yaml = attrs.version_yaml(&[
                "title", "submission_types", "workflow_state", "description", "final_grader_id",
                "grader_count", "grader_names_visible_to_final_grader", "grader_comments_visible_to_graders",
                "graders_anonymous_to_graders", "group_category_id", "turnitin_enabled", "vericite_enabled",
                "anonymous_grading", "moderated_grading", "lti_context_id", "peer_review_count", "peer_reviews",
                "context_type", "points_possible",
            ]);
            Some((id, aid, ctx, users, yaml))
        } else {
            None
        };
        let mut tx = c.env.pool.begin().await.map_err(crate::api::raised::db_err)?;
        match target {
            IssueResource::WikiPage(id) => {
                db::update_wiki_page_body(&mut tx, id, res.extra_id, c.course, &fixed_html, now).await?;
            }
            IssueResource::Assignment(id) => {
                db::update_assignment_description(&mut tx, id, c.course, &fixed_html, now).await?;
            }
            IssueResource::DiscussionTopic(id) => {
                db::update_discussion_topic_message(&mut tx, id, c.course, &fixed_html, now).await?;
                if let Some((_, aid, _, _, yaml)) = &graded {
                    db::sync_graded_topic(&mut tx, *aid, &fixed_html, yaml, now).await?;
                }
            }
            IssueResource::Syllabus(course_id) => {
                super::courses::save_fixed_syllabus(&mut tx, course_id, &fixed_html, &call, version_syllabus).await?;
            }
        }
        db::update_issue_and_scan_count(&mut tx, issue.id, issue.accessibility_resource_scan_id, state, me, now)
            .await?;
        tx.commit().await?;
        if let Some((id, _, ctx, users, _)) = graded {
            super::discussions::topic_stream::upsert_topic_stream_item_as(
                c.env.pool, &ctx, id, &users, now, super::graphql::StreamTimes::Accessibility(&zone), None,
            ).await.map_err(Fallback::after_write)?;
        }
    } else {
        let mut tx = c.env.pool.begin().await.map_err(crate::api::Fallback::after_write)?;
        db::update_issue_and_scan_count(&mut tx, issue.id, issue.accessibility_resource_scan_id, state, me, now)
            .await?;
        tx.commit().await?;
    }

    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /accounts/:account_id/accessibility` (`AccountsController#accessibility`).
async fn account_accessibility_html(
    State(app): State<AppState>,
    Path(raw_account): Path<String>,
    req: Request,
) -> Response {
    crate::page::serve(app, req, move |req| account_accessibility_page(req, raw_account)).await
}

async fn account_accessibility_page(mut req: Req, raw_account: String) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_account)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let aid = match raw_account.as_str() {
        "self" => shell.root.id,
        "site_admin" => crate::site_admin::id(&req.ctx).await?,
        "default" => crate::site_admin::default_id(&req.ctx).await?,
        // `get_context`: `api_find(Account.active, params[:account_id])`
        raw => crate::api::find::account_id(&req.ctx, raw).await?.ok_or(Fallback::NOT_FOUND)?,
    };
    let ctx = AccountShell::load(&req, &shell, aid, &["read_course_list"]).await?;
    if !ctx.can("read_course_list") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Account", aid, None)));
    }
    let env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let sa_target = Target::load(&env, ContextRef::Account(shell.site_admin))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let acct_target = Target::load(&env, ContextRef::Account(aid))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let enabled = env
        .feature_enabled(&sa_target, "a11y_checker_account_statistics")
        .await?
        && (env.feature_enabled(&acct_target, "a11y_checker").await?
            || env
                .feature_enabled(&sa_target, "a11y_checker_ga2_features")
                .await?);
    if !enabled {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Account", aid, None)));
    }
    let l = shell.locale.as_str();
    let a11y_label = crate::i18n::t_inferred(l, "Accessibility", &[]);
    let page = ctx.page(HtmlPage {
        title: Some(a11y_label.clone()),
        crumbs: vec![Crumb::text(a11y_label)],
        instui_topnav: true,
        active_tab: Some("accessibility".into()),
        js_bundles: vec!["accessibility_course_statistics"],
        content: String::new(),
        js_env_from_view: true,
        ..HtmlPage::default()
    });
    crate::page::render(&req, &shell, page).await
}

/// `GET /api/v1/accounts/:account_id/accessibility_issue_summary`
/// (`AccountsController#accessibility_issue_summary`).
async fn account_issue_summary(
    State(app): State<AppState>,
    Path(raw_account): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show_account_issue_summary(call, raw_account)).await
}

async fn show_account_issue_summary(call: Call, raw_account: String) -> Outcome {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    if login.pseudonym.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let site_admin_id = crate::site_admin::id(&call.ctx).await?;
    let aid = match raw_account.as_str() {
        "self" => call.ctx.domain_root_account.id,
        "site_admin" => site_admin_id,
        "default" => crate::site_admin::default_id(&call.ctx).await?,
        // `get_context`: `api_find(Account.active, params[:account_id])`
        raw => match api::find::account_id(&call.ctx, raw).await? {
            Some(id) => id,
            None => return Ok(call.error(ApiError::NotFound)),
        },
    };
    let Some(acct) = db::find_account(pool, aid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let root_id = acct.root_account_id.filter(|&r| r != 0).unwrap_or(acct.id);
    let is_root = acct.root_account_id.is_none() || acct.root_account_id == Some(0);

    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin_id),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(aid), AccountId(root_id), AccountId(site_admin_id)],
            courses: vec![],
        },
    )
    .await?;
    let now = call.ctx.clock.now_naive();
    let (can_read, can_read_course_list) = PolicyFlags::new(env.registry)
        .settle(&env, |flags| {
            let p = Policy::new(&facts, flags, now);
            let a = p.account(AccountId(aid));
            (p.grants(a, Some(UserId(me)), "read"), p.grants(a, Some(UserId(me)), "read_course_list"))
        })
        .await?;
    if !can_read {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let sa_target = Target::load(&env, ContextRef::Account(site_admin_id))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let acct_target = Target::load(&env, ContextRef::Account(aid))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let can_see_tab = can_read_course_list
        && env.feature_enabled(&sa_target, "a11y_checker_account_statistics").await?
        && (env.feature_enabled(&acct_target, "a11y_checker").await?
            || env.feature_enabled(&sa_target, "a11y_checker_ga2_features").await?);
    if !can_see_tab {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "Not authorized to view accessibility data" }),
        )));
    }

    let term_id = match call.params.get("enrollment_term_id") {
        Some(raw) => {
            // `api_find(@account.root_account.enrollment_terms, ..)`
            let found = match api::find::enrollment_term_id(&call.ctx, root_id, raw, true).await? {
                Some(id) => db::find_enrollment_term_id(pool, root_id, id).await?,
                None => None,
            };
            let Some(tid) = found else {
                return Ok(call.error(ApiError::NotFound));
            };
            Some(tid)
        }
        None => None,
    };

    let (active, resolved) = db::account_issue_summary(pool, aid, is_root, term_id).await?;
    Ok(call.json(json!({ "active": active, "resolved": resolved })))
}
