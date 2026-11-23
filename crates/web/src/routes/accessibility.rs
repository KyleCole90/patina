//! Route group `accessibility` (rust/docs/route-groups.md): the accessibility
//! checker's JSON reads. `Accessibility::CourseScanController#show`,
//! `IssueSummaryController#show` and `ResourceScanController#index` are
//! served here. The checker page, the scan itself, previews and fixes run
//! the Ruby rule engine and stay on Rails.

mod rules;

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use canvas_core::id::GlobalId;
use canvas_db::accessibility_scans::{self as db, Filters, ResourceColumn, ResourceTable, Scan, Sort, SortKey};
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Kind, Lookup, Target};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::load::{Scope, load};
use canvas_policy::Policy;
use chrono::{NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};

use super::ported;
use crate::AppState;
use crate::api::{self, Call, Fallback, Page};
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{course_id}/accessibility/course_scan", ported(get(course_scan).post(create_course_scan)))
        .route("/courses/{course_id}/accessibility/issue_summary", ported(get(issue_summary)))
        .route("/courses/{course_id}/accessibility/resource_scan", ported(get(resource_scan)))
}

type Outcome = Result<Response, Fallback>;

/// What the actions read from the request beyond [`Call`].
struct Extra {
    course: String,
    /// `request.query_parameters`, raw, for the nested `filters[...]` params.
    query: Vec<(String, String)>,
    accept_language: Option<String>,
    accept: Option<String>,
}

fn extra(course: String, req: &Request) -> Extra {
    let query = form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let h = |name| req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    Extra { course, query, accept_language: h(header::ACCEPT_LANGUAGE), accept: h(header::ACCEPT) }
}

async fn course_scan(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| show_course_scan(call, x)).await
}

async fn create_course_scan(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| queue_course_scan(call, x)).await
}

async fn issue_summary(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| show_issue_summary(call, x)).await
}

async fn resource_scan(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let x = extra(course, &req);
    api::serve(app, req, move |call| index_resource_scans(call, x)).await
}

/// The course after `require_context` and the controllers'
/// `check_authorized_action`: the checker is on, and the user may read or
/// update the course. Anything else renders an HTML or empty error page in
/// Rails, which stays there.
struct Checked<'a> {
    course: i64,
    env: Env<'a>,
    account: Target,
    site_admin: Option<Target>,
}

async fn check<'a>(call: &'a Call, x: &Extra) -> Result<Checked<'a>, Fallback> {
    let ctx = &call.ctx;
    let login = ctx.login.as_ref().ok_or(Fallback("no user"))?;
    if matches!(login.source, crate::Source::Token(_)) {
        return Err(Fallback("token auth on a page route"));
    }
    let me = login.user.id;
    let pool = ctx.app.db.default_pool();
    // set_locale and set_time_zone: the port writes English and UTC only
    let profile = canvas_db::users::profile(pool, me).await?.ok_or(Fallback("user row"))?;
    let root = canvas_db::accounts::layout(pool, ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;
    if profile.locale.is_some()
        || profile.time_zone.is_some()
        || root.default_locale.is_some()
        || root.default_time_zone.as_deref().is_some_and(|z| z != "UTC")
    {
        return Err(Fallback("user or root locale or time zone"));
    }
    if crate::page::english_only(x.accept_language.as_deref(), profile.browser_locale.as_deref())? {
        return Err(Fallback("browser_locale save"));
    }

    // require_context: `api_find(Course.active, params[:course_id])`
    let id = GlobalId::parse(&x.course).ok_or(Fallback("api_find with a non-numeric id"))?;
    if id.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let course = Target::load(&env, ContextRef::Course(id.0)).await?.ok_or(Fallback("course not found"))?;
    let Kind::Course { course: row } = &course.kind else {
        unreachable!("a course target")
    };
    if row.workflow_state == "deleted" {
        return Err(Fallback("deleted course"));
    }

    // `@context.a11y_checker_enabled?`
    let account = Target::load(&env, ContextRef::Account(row.account_id))
        .await?
        .ok_or(Fallback("course account"))?;
    let enabled = (env.feature_enabled(&account, "a11y_checker").await?
        && env.lookup(&course, "a11y_checker_eap", Lookup::default()).await?.is_some()
        && env.feature_enabled(&course, "a11y_checker_eap").await?)
        || env.feature_enabled(&account, "a11y_checker_ga1").await?;
    if !enabled {
        return Err(Fallback("checker off"));
    }

    // authorized_action(@context, @current_user, [:read, :update])
    if !grants_any(&env, me, id.0, &["read", "update"], ctx.clock.now_naive()).await? {
        return Err(Fallback("not authorized"));
    }
    let site_admin = match site_admin_id {
        Some(sa) => Target::load(&env, ContextRef::Account(sa)).await?,
        None => None,
    };
    Ok(Checked { course: id.0, env, account, site_admin })
}

/// `course.grants_any_right?(user, *rights)`.
async fn grants_any(env: &Env<'_>, me: i64, course: i64, rights: &[&str], now: NaiveDateTime) -> Result<bool, Fallback> {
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
fn iso8601(t: NaiveDateTime) -> String {
    api::json::time(Utc.from_utc_datetime(&t))
}

async fn show_course_scan(call: Call, x: Extra) -> Outcome {
    let c = check(&call, &x).await?;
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
/// A course whose scan the Rust job can't run goes to Rails whole.
async fn queue_course_scan(call: Call, x: Extra) -> Outcome {
    use canvas_jobs::kinds::accessibility_course_scan::{self as scan, SCAN_TAG};
    use canvas_jobs::queue::{Options, Strand};
    let c = check(&call, &x).await?;
    let pool = c.env.pool;
    let clock = call.ctx.clock;
    let render = |p: &canvas_jobs::progress::Progress| {
        call.json(json!({ "id": p.id, "workflow_state": p.workflow_state, "created_at": iso8601(p.created_at) }))
    };
    let mut conn = pool.acquire().await.map_err(|_| Fallback("db connection"))?;
    let last = canvas_jobs::progress::last(&mut conn, SCAN_TAG, "Course", c.course).await?;
    if let Some(p) = last.filter(|p| p.pending()) {
        return Ok(render(&p));
    }
    let now = move || clock.now_naive();
    let env = canvas_jobs::worker::Env { pool, flags: c.env.registry, local: c.env.local, now: &now };
    if let Some(why) = scan::unsupported(&env, c.course).await.map_err(|_| Fallback("course scan precheck"))? {
        return Err(Fallback(why));
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = shard * 10_000_000_000_000 + c.course;
    let mut tx = pool.begin().await.map_err(|_| Fallback("db transaction"))?;
    let progress = canvas_jobs::progress::create(&mut tx, SCAN_TAG, "Course", c.course, None, now()).await?;
    let opts = Options {
        strand: Strand::N(SCAN_TAG.into(), Some(global.to_string())),
        singleton: Some(format!("{SCAN_TAG}_{global}")),
        ..canvas_jobs::progress::job_options()
    };
    let job = canvas_jobs::Job::AccessibilityCourseScan { progress_id: progress.id };
    canvas_jobs::progress::process_job(&mut tx, &progress, &job, opts, now(), shard)
        .await
        .map_err(|_| Fallback("enqueue course scan"))?;
    tx.commit().await?;
    Ok(render(&progress))
}

/// `head status`: no body, and the content type of the format Rails
/// negotiated from `Accept`. Only the frontend's JSON `Accept` is ported.
fn head(x: &Extra, status: StatusCode) -> Outcome {
    let accept = x.accept.as_deref().unwrap_or("");
    // `BROWSER_LIKE_ACCEPTS` reads as HTML
    let browser_like = accept.contains("*/*") && accept.contains(',');
    if browser_like || !accept.split(',').any(|m| m.trim() == "application/json") {
        return Err(Fallback("head with a non-JSON Accept"));
    }
    let mut res = status.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(res)
}

/// `params[:filters]` and `params[:search]` as `apply_accessibility_filters`
/// reads them.
fn filters(call: &Call, x: &Extra) -> Result<Filters, Fallback> {
    let query = &x.query;
    let mut lists: HashMap<&str, Vec<String>> = HashMap::new();
    let mut scalar = None;
    for (k, v) in query {
        if k == "filters" {
            scalar = Some(v.as_str());
            continue;
        }
        let Some(rest) = k.strip_prefix("filters[") else { continue };
        let (name, tail) = rest.split_once(']').ok_or(Fallback("filters param shape"))?;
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
            _ => return Err(Fallback("nested filters param")),
        }
    }
    if scalar.is_some_and(|s| !s.is_empty()) || (scalar.is_some() && !lists.is_empty()) {
        return Err(Fallback("filters param type"));
    }
    let given = |name: &str| lists.get(name).filter(|v| !v.is_empty());
    if given("fromDate").is_some() || given("toDate").is_some() || given("workflowStates").is_some() {
        return Err(Fallback("date or workflow state filter"));
    }
    let mut f = Filters::default();
    if let Some(rules) = given("ruleTypes") {
        f.rule_types = rules.clone();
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
    let c = check(&call, &x).await?;
    let f = filters(&call, &x)?;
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
    let c = check(&call, &x).await?;
    let f = filters(&call, &x)?;
    let sort = sort(&call, &c).await?;
    let pool = c.env.pool;
    let total = db::count_scans(pool, c.course, &f).await?;
    let page = Page::from_params(&call.params, total as usize).ok_or(Fallback("invalid page"))?;
    if page.current > page.last() {
        return Err(Fallback("page past the end"));
    }
    let range = page.range();
    let scans = db::scans_page(pool, c.course, &f, sort, page.per_page, range.start as i64).await?;
    let ids: Vec<i64> = scans.iter().map(|s| s.id).collect();
    let issues = db::issues_for_scans(pool, &ids).await?;
    let mut out = Vec::with_capacity(scans.len());
    for scan in &scans {
        let scan_issues: Vec<&db::Issue> = issues.iter().filter(|i| i.accessibility_resource_scan_id == scan.id).collect();
        out.push(scan_json(pool, scan, &scan_issues).await?);
    }
    let base = format!("/courses/{}/accessibility/resource_scan", c.course);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `scan.resource` as `scan_attributes` names it, plus `context_url`.
struct Resource {
    id: i64,
    class: String,
    url: String,
}

async fn resource(pool: &canvas_db::PgPool, scan: &Scan) -> Result<Resource, Fallback> {
    if scan.is_syllabus {
        return Err(Fallback("syllabus scan"));
    }
    let course = scan.course_id;
    let sti = |table, id| async move {
        db::resource_type(pool, table, id).await?.ok_or(Fallback("scan resource row"))
    };
    Ok(match (scan.wiki_page_id, scan.assignment_id, scan.discussion_topic_id, scan.announcement_id) {
        (Some(id), ..) => Resource { id, class: "WikiPage".into(), url: format!("/courses/{course}/pages/{id}") },
        (_, Some(id), ..) => {
            // belongs_to :assignment finds only `type = 'Assignment'` rows
            if sti(ResourceTable::Assignments, id).await?.as_deref() != Some("Assignment") {
                return Err(Fallback("assignment subclass"));
            }
            Resource { id, class: "Assignment".into(), url: format!("/courses/{course}/assignments/{id}") }
        }
        (_, _, Some(id), _) => {
            let class = sti(ResourceTable::DiscussionTopics, id).await?.unwrap_or_else(|| "DiscussionTopic".into());
            Resource { id, class, url: format!("/courses/{course}/discussion_topics/{id}") }
        }
        (_, _, _, Some(id)) => {
            if sti(ResourceTable::DiscussionTopics, id).await?.as_deref() != Some("Announcement") {
                return Err(Fallback("announcement row of another type"));
            }
            Resource { id, class: "Announcement".into(), url: format!("/courses/{course}/announcements/{id}") }
        }
        _ => return Err(Fallback("scan without a page, assignment or topic")),
    })
}

/// `ResourceScanController#scan_attributes`.
async fn scan_json(pool: &canvas_db::PgPool, scan: &Scan, issues: &[&db::Issue]) -> Result<Value, Fallback> {
    let r = resource(pool, scan).await?;
    let mut h = Map::new();
    h.insert("id".into(), json!(scan.id));
    h.insert("course_id".into(), json!(scan.course_id));
    h.insert("resource_id".into(), json!(r.id));
    h.insert("resource_type".into(), json!(r.class));
    h.insert("resource_name".into(), json!(scan.resource_name));
    h.insert("resource_workflow_state".into(), json!(scan.resource_workflow_state));
    h.insert("resource_updated_at".into(), json!(scan.resource_updated_at.map(iso8601).unwrap_or_default()));
    h.insert("resource_url".into(), json!(r.url));
    h.insert("resource_scan_path".into(), Value::Null);
    h.insert("workflow_state".into(), json!(scan.workflow_state));
    h.insert("error_message".into(), json!(scan.error_message.clone().unwrap_or_default()));
    h.insert("closed_at".into(), json!(scan.closed_at.map(iso8601)));
    if scan.workflow_state == "completed" {
        h.insert("issue_count".into(), json!(scan.issue_count));
        h.insert("closed_issue_count".into(), json!(issues.iter().filter(|i| i.workflow_state == "closed").count()));
        let active: Result<Vec<Value>, Fallback> =
            issues.iter().filter(|i| i.workflow_state == "active").map(|i| issue_json(i)).collect();
        h.insert("issues".into(), Value::Array(active?));
    }
    Ok(Value::Object(h))
}

/// `ResourceScanController#issue_attributes`.
fn issue_json(issue: &db::Issue) -> Result<Value, Fallback> {
    let rule = rules::RULES.iter().find(|r| r.id == issue.rule_type);
    let meta = |raw: &Option<String>| -> Result<Value, Fallback> {
        match raw {
            None => Ok(Value::Null),
            Some(text) => serde_json::from_str(text).map_err(|_| Fallback("issue metadata")),
        }
    };
    let why = match rule.and_then(|r| r.why.as_ref()) {
        None => Value::Null,
        Some(rules::Text::One(s)) => json!(s),
        Some(rules::Text::Many(v)) => json!(v),
    };
    Ok(json!({
        "id": issue.id,
        "rule_id": issue.rule_type,
        "element": meta(&issue.element)?,
        "display_name": rule.and_then(|r| r.display_name),
        "message": rule.and_then(|r| r.message),
        "why": why,
        "path": issue.node_path,
        "issue_url": rule.and_then(|r| r.link),
        "form": meta(&issue.form)?,
    }))
}
