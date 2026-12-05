//! Route group `pages` (`wiki_pages_api`, `wiki_pages`, `page_comments`).
//! See rust/docs/route-groups.md and rust/docs/groups/pages.md.

#[path = "accessibility/rules.rs"]
mod a11y_rules;
mod api_handlers;
pub(crate) use api_handlers::duplicate_page_rows;
mod assignment_json;
mod group_html;
mod html;
pub(crate) mod json;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{delete, get, post};
use canvas_db::feature_flags::ContextRef;
use canvas_db::pages_store::{self as db, CourseRow, GroupRow, WikiPageRow, WikiRow};
use canvas_flags::{Env, Target};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use canvas_policy::Policy;
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde_json::{Value, json};
use yaml_rust2::Yaml;

use super::courses::{accept_language, english};
use super::ported;
use crate::api::{self, ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;
use crate::{AppState, Source};

pub fn routes() -> Router<AppState> {
    Router::new()
        // --- wiki_pages_api (Course) ---
        .route(
            "/api/v1/courses/{course_id}/pages",
            ported(get(api_course_index).post(api_course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages.json",
            ported(get(api_course_index).post(api_course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/front_page",
            ported(get(api_course_show_front_page).put(api_course_update_front_page)),
        )
        .route(
            "/api/v1/courses/{course_id}/front_page.json",
            ported(get(api_course_show_front_page).put(api_course_update_front_page)),
        )
        .route(
            "/api/v1/courses/{course_id}/page_title_availability",
            ported(get(api_course_check_title)),
        )
        .route(
            "/api/v1/courses/{course_id}/page_title_availability.json",
            ported(get(api_course_check_title)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}",
            ported(get(api_course_show).put(api_course_update).post(api_course_method_override).delete(api_course_destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/duplicate",
            ported(post(api_course_duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/duplicate.json",
            ported(post(api_course_duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/accessibility/scan",
            ported(post(api_course_a11y_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/accessibility/scan.json",
            ported(post(api_course_a11y_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/accessibility/queue_scan",
            ported(post(api_course_a11y_queue_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages_ai/alt_text",
            ported(post(api_course_ai_alt_text)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/revisions",
            ported(get(api_course_revisions)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/revisions.json",
            ported(get(api_course_revisions)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/revisions/latest",
            ported(get(api_course_show_latest_revision)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/revisions/latest.json",
            ported(get(api_course_show_latest_revision)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/revisions/{revision_id}",
            ported(get(api_course_show_revision).post(api_course_revert)),
        )
        // --- wiki_pages_api (Group) ---
        .route(
            "/api/v1/groups/{group_id}/pages",
            ported(get(api_group_index).post(api_group_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages.json",
            ported(get(api_group_index).post(api_group_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/front_page",
            ported(get(api_group_show_front_page).put(api_group_update_front_page)),
        )
        .route(
            "/api/v1/groups/{group_id}/front_page.json",
            ported(get(api_group_show_front_page).put(api_group_update_front_page)),
        )
        .route(
            "/api/v1/groups/{group_id}/page_title_availability",
            ported(get(api_group_check_title)),
        )
        .route(
            "/api/v1/groups/{group_id}/page_title_availability.json",
            ported(get(api_group_check_title)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages/{url_or_id}",
            ported(get(api_group_show).put(api_group_update).delete(api_group_destroy)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages/{url_or_id}/revisions",
            ported(get(api_group_revisions)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages/{url_or_id}/revisions.json",
            ported(get(api_group_revisions)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages/{url_or_id}/revisions/latest",
            ported(get(api_group_show_latest_revision)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages/{url_or_id}/revisions/latest.json",
            ported(get(api_group_show_latest_revision)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages/{url_or_id}/revisions/{revision_id}",
            ported(get(api_group_show_revision).post(api_group_revert)),
        )
        .route(
            "/api/v1/groups/{group_id}/pages_ai/alt_text",
            ported(post(api_group_ai_alt_text)),
        )
        // --- wiki_pages (HTML & redirects) ---
        .route("/courses/{course_id}/wiki", ported(get(html::course_front_page)))
        .route("/courses/{course_id}/new_page", ported(get(html::course_new)))
        .route("/courses/{course_id}/wiki/{id}", ported(get(html::course_show_redirect)))
        .route("/courses/{course_id}/wiki/{id}/revisions", ported(get(html::course_revisions_redirect)))
        .route(
            "/courses/{course_id}/wiki/{id}/revisions/{revision_id}",
            ported(get(html::course_revision_redirect)),
        )
        .route("/groups/{group_id}/wiki", ported(get(group_html::group_front_page)))
        .route("/groups/{group_id}/new_page", ported(get(group_html::group_new)))
        .route("/groups/{group_id}/wiki/{id}", ported(get(html::group_show_redirect)))
        .route("/groups/{group_id}/wiki/{id}/revisions", ported(get(html::group_revisions_redirect)))
        .route(
            "/groups/{group_id}/wiki/{id}/revisions/{revision_id}",
            ported(get(html::group_revision_redirect)),
        )
        .route("/courses/{course_id}/pages", ported(get(html::course_index)))
        .route("/courses/{course_id}/pages/", ported(get(html::course_index)))
        .route("/courses/{course_id}/pages/{id}", ported(get(html::course_show)))
        .route("/courses/{course_id}/pages/{id}/", ported(get(html::course_show)))
        .route("/courses/{course_id}/pages/{id}/edit", ported(get(html::course_edit)))
        .route(
            "/courses/{course_id}/pages/{wiki_page_id}/revisions",
            ported(get(html::course_revisions)),
        )
        .route("/groups/{group_id}/pages", ported(get(group_html::group_index)))
        .route("/groups/{group_id}/pages/{id}", ported(get(group_html::group_show)))
        .route(
            "/groups/{group_id}/pages/{id}/edit",
            ported(get(group_html::group_edit)),
        )
        .route(
            "/groups/{group_id}/pages/{wiki_page_id}/revisions",
            ported(get(group_html::group_revisions)),
        )
        // --- page_comments ---
        .route(
            "/eportfolios/{eportfolio_id}/entries/{entry_id}/comments",
            ported(post(html::page_comment_create)),
        )
        .route(
            "/eportfolios/{eportfolio_id}/entries/{entry_id}/comments/{id}",
            ported(delete(html::page_comment_destroy).post(html::page_comment_destroy_override)),
        )
}

// ============================================================================
// Route wrappers (Course & Group API)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextKind {
    Course,
    Group,
}

async fn api_course_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::index(call, ContextKind::Course, id, lang)).await
}
async fn api_group_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::index(call, ContextKind::Group, id, lang)).await
}
async fn api_course_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::create(call, ContextKind::Course, id, lang)).await
}
async fn api_group_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::create(call, ContextKind::Group, id, lang)).await
}
async fn api_course_show(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::show(call, ContextKind::Course, id, Some(strip_json_ext(url)), lang)).await
}
async fn api_group_show(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::show(call, ContextKind::Group, id, Some(strip_json_ext(url)), lang)).await
}
async fn api_course_show_front_page(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::show(call, ContextKind::Course, id, None, lang)).await
}
async fn api_group_show_front_page(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::show(call, ContextKind::Group, id, None, lang)).await
}
async fn api_course_update(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::update(call, ContextKind::Course, id, Some(strip_json_ext(url)), lang)).await
}
/// `Rack::MethodOverride`: a form POST with `_method=put` (the calendar's
/// planner edits) is the update; anything else is Rails' 404.
async fn api_course_method_override(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    // Rack reads `_method` from a form body only
    let form = req.headers().get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|ct| {
        ct.starts_with("application/x-www-form-urlencoded") || ct.starts_with("multipart/form-data")
    });
    api::serve_json(app, req, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref().filter(|_| form) {
            Some("put") | Some("patch") => api_handlers::update(call, ContextKind::Course, id, Some(strip_json_ext(url)), lang).await,
            _ => Err(Fallback("POST wiki page without _method override")),
        }
    })
    .await
}
async fn api_group_update(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::update(call, ContextKind::Group, id, Some(strip_json_ext(url)), lang)).await
}
async fn api_course_update_front_page(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::update(call, ContextKind::Course, id, None, lang)).await
}
async fn api_group_update_front_page(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::update(call, ContextKind::Group, id, None, lang)).await
}
async fn api_course_destroy(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::destroy(call, ContextKind::Course, id, strip_json_ext(url), lang)).await
}
async fn api_group_destroy(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::destroy(call, ContextKind::Group, id, strip_json_ext(url), lang)).await
}
async fn api_course_duplicate(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::duplicate(call, id, url, lang)).await
}
async fn api_course_a11y_scan(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::accessibility_scan(call, id, url, lang)).await
}
async fn api_course_a11y_queue_scan(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::accessibility_queue_scan(call, id, url, lang)).await
}
async fn api_course_ai_alt_text(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::ai_generate_alt_text(call, ContextKind::Course, id, lang)).await
}
async fn api_group_ai_alt_text(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::ai_generate_alt_text(call, ContextKind::Group, id, lang)).await
}
async fn api_course_revisions(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::revisions(call, ContextKind::Course, id, url, lang)).await
}
async fn api_group_revisions(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::revisions(call, ContextKind::Group, id, url, lang)).await
}
async fn api_course_show_latest_revision(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::show_revision(call, ContextKind::Course, id, url, None, lang)).await
}
async fn api_group_show_latest_revision(State(app): State<AppState>, Path((id, url)): Path<(String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::show_revision(call, ContextKind::Group, id, url, None, lang)).await
}
async fn api_course_show_revision(State(app): State<AppState>, Path((id, url, rev)): Path<(String, String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    let rev = strip_json_ext(rev);
    let rev = (rev != "latest").then_some(rev);
    api::serve_json(app, req, move |call| api_handlers::show_revision(call, ContextKind::Course, id, url, rev, lang)).await
}
async fn api_group_show_revision(State(app): State<AppState>, Path((id, url, rev)): Path<(String, String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    let rev = strip_json_ext(rev);
    let rev = (rev != "latest").then_some(rev);
    api::serve_json(app, req, move |call| api_handlers::show_revision(call, ContextKind::Group, id, url, rev, lang)).await
}
async fn api_course_revert(State(app): State<AppState>, Path((id, url, rev)): Path<(String, String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::revert(call, ContextKind::Course, id, url, strip_json_ext(rev), lang)).await
}
async fn api_group_revert(State(app): State<AppState>, Path((id, url, rev)): Path<(String, String, String)>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::revert(call, ContextKind::Group, id, url, strip_json_ext(rev), lang)).await
}
async fn api_course_check_title(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::check_title_availability(call, ContextKind::Course, id, lang)).await
}
async fn api_group_check_title(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_handlers::check_title_availability(call, ContextKind::Group, id, lang)).await
}

fn strip_json_ext(s: String) -> String {
    s.strip_suffix(".json").map(str::to_string).unwrap_or(s)
}

// ============================================================================
// Shared context, policy, flag, and slug helpers
// ============================================================================

pub(crate) enum PageContext {
    Course(CourseRow),
    Group(GroupRow),
}

impl PageContext {
    pub fn id(&self) -> i64 {
        match self {
            PageContext::Course(c) => c.id,
            PageContext::Group(g) => g.id,
        }
    }

    pub fn context_type(&self) -> &'static str {
        match self {
            PageContext::Course(_) => "Course",
            PageContext::Group(_) => "Group",
        }
    }

    pub fn path_prefix(&self) -> &'static str {
        match self {
            PageContext::Course(_) => "courses",
            PageContext::Group(_) => "groups",
        }
    }

    pub fn account_id(&self) -> i64 {
        match self {
            PageContext::Course(c) => c.account_id,
            PageContext::Group(g) => g.account_id.unwrap_or(g.root_account_id),
        }
    }

    pub fn root_account_id(&self) -> i64 {
        match self {
            PageContext::Course(c) => c.root_account_id,
            PageContext::Group(g) => g.root_account_id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            PageContext::Course(c) => c.name.as_deref().unwrap_or(""),
            PageContext::Group(g) => g.name.as_deref().unwrap_or(""),
        }
    }

    pub fn wiki_id(&self) -> Option<i64> {
        match self {
            PageContext::Course(c) => c.wiki_id,
            PageContext::Group(g) => g.wiki_id,
        }
    }

    pub fn default_wiki_editing_roles(&self) -> Option<&str> {
        match self {
            PageContext::Course(c) => c.default_wiki_editing_roles.as_deref(),
            PageContext::Group(_) => None,
        }
    }

    pub fn default_roles(&self) -> &'static str {
        match self {
            PageContext::Course(_) => "teachers",
            PageContext::Group(_) => "members",
        }
    }

    pub fn conditional_release(&self) -> bool {
        match self {
            PageContext::Course(c) => {
                canvas_policy::facts::Settings::parse(c.settings.as_deref())
                    .truthy("conditional_release")
            }
            PageContext::Group(_) => false,
        }
    }

    pub fn tab_configuration(&self) -> Option<&str> {
        match self {
            PageContext::Course(c) => c.tab_configuration.as_deref(),
            PageContext::Group(_) => None,
        }
    }

    pub fn course(&self) -> Option<&CourseRow> {
        match self {
            PageContext::Course(c) => Some(c),
            PageContext::Group(_) => None,
        }
    }
}

/// Resolve Course or Group from path id (`require_context`).
pub(crate) async fn load_context(
    call: &Call,
    kind: ContextKind,
    raw_id: &str,
    lang: Option<&str>,
) -> Result<Result<PageContext, Response>, Fallback> {
    english(call, lang).await?;
    // `get_context`: `api_find(Course.active | Group.active, ...)`
    let id = match kind {
        ContextKind::Course => crate::api::find::course_id(call, raw_id).await?,
        ContextKind::Group => crate::api::find::group_id(&call.ctx, raw_id).await?,
    };
    let pool = call.ctx.app.db.default_pool();
    if call.ctx.login.is_none() {
        // `before_action :require_user` runs before `require_context` and `require_wiki_page`
        // (except `allow_public_horizon_access :index, :show` on horizon courses, whose
        // `public_horizon_course?` runs `get_context` first: a 404 on index and show).
        let horizon = match (kind, id) {
            (ContextKind::Course, Some(id)) => db::find_course(pool, id).await?.map(|c| c.horizon_course),
            (ContextKind::Group, Some(id)) => db::find_group(pool, id).await?.map(|_| false),
            (_, None) => None,
        };
        return match horizon {
            None => Err(Fallback("wiki pages api logged out with an unknown context")),
            Some(true) => Err(Fallback("horizon course public access")),
            Some(false) => Ok(Err(call.error(ApiError::Unauthenticated))),
        };
    }
    let token = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Token(_)));
    let Some(id) = id else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if !raw_id.bytes().all(|b| b.is_ascii_digit()) {
        // gate 1: Rails 404s ` 1` and SIS ids for a student, unexplained
        return Err(Fallback("wiki pages api with a non-numeric context id"));
    }
    match kind {
        ContextKind::Course => {
            let Some(c) = db::find_course(pool, id).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if c.workflow_state == "deleted" {
                return if token {
                    Err(Fallback("deleted course with a token"))
                } else {
                    Ok(Err(call.error(ApiError::NotFound)))
                };
            }
            crate::api::locale::english(&call.ctx, crate::api::locale::Context::Course(c.locale.as_deref(), c.account_id)).await?;
            if c.time_zone.as_deref().is_some_and(|z| z != "UTC" && z != "Etc/UTC") {
                return Err(Fallback("course time zone"));
            }
            Ok(Ok(PageContext::Course(c)))
        }
        ContextKind::Group => {
            let Some(g) = db::find_group(pool, id).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            if g.workflow_state == "deleted" {
                return if token {
                    Err(Fallback("deleted group with a token"))
                } else {
                    Ok(Err(call.error(ApiError::NotFound)))
                };
            }
            Ok(Ok(PageContext::Group(g)))
        }
    }
}

pub(crate) async fn ensure_wiki(
    call: &Call,
    ctx: &PageContext,
) -> Result<WikiRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some(wid) = ctx.wiki_id() {
        if let Some(w) = db::find_wiki(pool, wid).await? {
            return Ok(w);
        }
    }
    Ok(db::ensure_wiki_for_context(
        pool,
        ctx.context_type(),
        ctx.id(),
        ctx.name(),
        ctx.root_account_id(),
        call.ctx.clock.now_naive(),
    )
    .await?)
}

/// Request-scoped policy + feature flag evaluator for `pages`.
pub(crate) struct WikiPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub site_admin: i64,
    pub now: NaiveDateTime,
}

impl<'a> WikiPerm<'a> {
    pub async fn load(
        call: &'a Call,
        ctx: &PageContext,
        wiki_id: i64,
        page_ids: &[i64],
    ) -> Result<WikiPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
        let mut scope = WikiScope {
            users: me.into_iter().collect(),
            accounts: vec![
                AccountId(site_admin),
                AccountId(call.ctx.domain_root_account.id),
                AccountId(ctx.account_id()),
                AccountId(ctx.root_account_id()),
            ],
            courses: ctx.course().map(|c| CourseId(c.id)).into_iter().collect(),
            groups: match ctx {
                PageContext::Group(g) => vec![g.id],
                _ => vec![],
            },
            wikis: vec![wiki_id],
            wiki_pages: page_ids.to_vec(),
        };
        if let PageContext::Group(g) = ctx {
            if g.context_type.as_deref() == Some("Course") {
                if let Some(cid) = g.context_id {
                    scope.courses.push(CourseId(cid));
                }
            }
        }
        let facts = load_wiki(pool, &scope).await?;
        let env = Env {
            pool,
            registry: &app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(call.ctx.domain_root_account.id),
            local: app.test_mode,
        };
        Ok(WikiPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env,
            site_admin,
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut f: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| f(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn feature_enabled(&self, target: ContextRef, flag: &str) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.env, target).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }

    pub async fn block_content_editor_enabled(&self, ctx: &PageContext) -> Result<bool, Fallback> {
        let Some(c) = ctx.course() else {
            return Ok(false);
        };
        // Course#block_content_editor_enabled? = account.feature_enabled?(:block_content_editor) && feature_enabled?(:block_content_editor_eap)
        if !self.feature_enabled(ContextRef::Account(c.account_id), "block_content_editor").await? {
            return Ok(false);
        }
        self.feature_enabled(ContextRef::Course(c.id), "block_content_editor_eap").await
    }

    pub async fn horizon_block_content_editor(&self, ctx: &PageContext) -> Result<bool, Fallback> {
        let root_id = ctx.root_account_id();
        let is_horizon_acct = self.facts.accounts.get(&AccountId(root_id)).is_some_and(|a| {
            a.settings.truthy("horizon_account")
        });
        if !is_horizon_acct {
            return Ok(false);
        }
        self.feature_enabled(ContextRef::Account(root_id), "horizon_block_content_editor").await
    }
}

/// Checks `tab_enabled?(@context.class::TAB_PAGES)` for Course/Group.
/// Returns `Ok(true)` if enabled, `Ok(false)` if disabled (404).
pub(crate) fn is_pages_tab_enabled(ctx: &PageContext, read_as_admin: bool) -> Result<bool, Fallback> {
    let Some(raw) = ctx.tab_configuration().filter(|t| !t.trim().is_empty()) else {
        return Ok(true);
    };
    if read_as_admin {
        return Ok(true);
    }
    let doc = yaml_rust2::YamlLoader::load_from_str(raw).map_err(|_| Fallback("tab_configuration yaml"))?;
    let Some(Yaml::Array(items)) = doc.into_iter().next() else {
        return Err(Fallback("tab_configuration shape"));
    };
    for item in items {
        let Yaml::Hash(h) = item else { continue };
        let key = |k: &str| {
            h.get(&Yaml::String(format!(":{k}")))
                .or_else(|| h.get(&Yaml::String(k.into())))
        };
        if matches!(key("id"), Some(Yaml::Integer(2))) {
            let hidden = !matches!(key("hidden"), None | Some(Yaml::Null) | Some(Yaml::Boolean(false)));
            return Ok(!hidden);
        }
    }
    Ok(true)
}

pub(crate) fn tab_disabled_response(call: &Call, ctx: &PageContext) -> Response {
    let msg = match ctx {
        PageContext::Course(_) => "That page has been disabled for this course",
        PageContext::Group(_) => "That page has been disabled for this group",
    };
    call.error(ApiError::Json(
        axum::http::StatusCode::NOT_FOUND,
        json!({ "message": msg }),
    ))
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    })
}

/// `Wiki#find_page(param)`
pub(crate) async fn find_wiki_page(
    pool: &canvas_db::PgPool,
    wiki_id: i64,
    param: &str,
    permanent_page_links: bool,
) -> Result<Option<WikiPageRow>, Fallback> {
    if let Some(rest) = param.strip_prefix("page_id:") {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            let id: i64 = rest.parse().map_err(|_| Fallback("page_id overflow"))?;
            return Ok(db::find_page_by_explicit_id(pool, wiki_id, id).await?);
        }
    }
    let url_form = to_url_slug(param);
    if permanent_page_links {
        if let Some(p) = db::find_page_by_lookup_slug(pool, wiki_id, param, false).await? {
            return Ok(Some(p));
        }
        if let Some(ref slug) = url_form {
            if slug != param {
                if let Some(p) = db::find_page_by_lookup_slug(pool, wiki_id, slug, false).await? {
                    return Ok(Some(p));
                }
            }
        }
    }
    let mut urls = vec![param.to_string()];
    if let Some(slug) = url_form {
        if slug != param {
            urls.push(slug);
        }
    }
    if let Some(p) = db::find_page_by_urls(pool, wiki_id, &urls, false).await? {
        return Ok(Some(p));
    }
    // Fallback to id: `param.to_i` (Ruby leading digits)
    let id = api::paginate::ruby_to_i(param);
    if id > 0 {
        if let Some(p) = db::find_page_by_id(pool, wiki_id, id, false).await? {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

/// `WikiPage.url_for(title)` for ASCII + Katakana titles we can match 100%.
/// Returns `None` for strings where Stringex has non-trivial transliterations.
pub(crate) fn url_for_title(title: &str) -> Option<String> {
    if title.trim().is_empty() {
        return Some(title.to_string());
    }
    let has_katakana = title.chars().any(|c| ('\u{30A0}'..='\u{30FF}').contains(&c));
    if has_katakana {
        // convert_misc_characters.collapse: only handle safe unicode without misc ASCII symbols
        let has_misc = title.chars().any(|c| {
            matches!(
                c,
                '&' | '@' | '$' | '%' | '#' | '+' | '=' | '?' | '/' | '\\' | '<' | '>' | '"' | '\'' | '*'
            ) || c.is_whitespace()
        });
        if has_misc {
            return None;
        }
        return Some(title.to_string());
    }
    to_url_slug(title)
}

/// Exact Stringex `String#to_url` for common ASCII strings.
/// Returns `None` if the input contains characters with non-trivial Stringex rules.
pub(crate) fn to_url_slug(s: &str) -> Option<String> {
    if !s.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b' ' | b'-' | b'_' | b'!' | b'?' | b'.' | b',' | b':' | b';' | b'(' | b')' | b'#' | b'\'' | b'"'
            )
    }) {
        return None;
    }
    // Stringex removes quotes/apostrophes before replacing punctuation with dashes,
    // and turns `#` into ` number `.
    let mut expanded = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\'' | '"' => {}
            '#' => expanded.push_str(" number "),
            c => expanded.push(c),
        }
    }
    let mut out = String::new();
    let mut prev_dash = true;
    for b in expanded.bytes() {
        if b.is_ascii_alphanumeric() {
            out.push((b as char).to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-').to_string();
    Some(trimmed)
}

/// Rails ActiveSupport `String#titleize` for simple ASCII slugs (`nonexistent-url` -> `Nonexistent Url`).
pub(crate) fn titleize_ascii(s: &str) -> Option<String> {
    if !s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b' ')) {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut new_word = true;
    for ch in s.chars() {
        if matches!(ch, '-' | '_' | ' ') {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            new_word = true;
        } else if new_word {
            out.push(ch.to_ascii_uppercase());
            new_word = false;
        } else {
            out.push(ch);
        }
    }
    Some(out.trim_end().to_string())
}

/// `Time.zone.parse` / ISO-8601 UTC timestamp parser.
pub(crate) fn parse_iso8601_utc(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc).naive_utc());
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S UTC") {
        return Some(dt);
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(dt);
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        return Some(dt);
    }
    None
}

pub(crate) fn iso8601(t: NaiveDateTime) -> String {
    api::json::time(Utc.from_utc_datetime(&t))
}

/// `value_to_boolean` matching `Canvas::Plugin.value_to_boolean`.
pub(crate) fn value_to_bool(s: &str) -> bool {
    match s.to_ascii_lowercase().as_str() {
        "yes" | "y" | "true" | "t" | "on" | "1" => true,
        "no" | "n" | "false" | "f" | "off" | "0" => false,
        other => api::paginate::ruby_to_i(other) != 0,
    }
}

/// ActiveModel `errors` JSON shape: `{"errors": {"field": [{"attribute":..., "type":..., "message":...}]}}`
/// Wait: Canvas `render json: @page.errors, status: :bad_request` uses ActiveModel::Errors#as_json!
/// Let's format the exact `{"errors": ...}` / Rails `errors.to_json` shape!
pub(crate) fn errors_json(entries: &[(&str, &str)]) -> Value {
    // Wait: Canvas's `ActiveModel::Errors#as_json` override returns:
    // `{"errors": {"<attr>": [{"attribute": "<attr>", "type": "<msg>", "message": "<msg>"}]}}`
    let mut map = serde_json::Map::new();
    for (attr, msg) in entries {
        let entry = map
            .entry((*attr).to_string())
            .or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(arr) = entry {
            arr.push(json!({
                "attribute": attr,
                "message": msg,
                "type": msg,
            }));
        }
    }
    json!({ "errors": Value::Object(map) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_stringex() {
        assert_eq!(url_for_title("New Wiki Page!").as_deref(), Some("new-wiki-page"));
        assert_eq!(url_for_title("Hidden Page").as_deref(), Some("hidden-page"));
        assert_eq!(url_for_title("Front Page").as_deref(), Some("front-page"));
        assert_eq!(url_for_title("New Wiki Front Page!").as_deref(), Some("new-wiki-front-page"));
        assert_eq!(
            url_for_title("グループ映画プロジェクトの概要hi").as_deref(),
            Some("グループ映画プロジェクトの概要hi")
        );
        assert_eq!(url_for_title("!!!").as_deref(), Some(""));
        assert_eq!(titleize_ascii("nonexistent-url").as_deref(), Some("Nonexistent Url"));
        assert_eq!(titleize_ascii("front-page").as_deref(), Some("Front Page"));
    }
}
