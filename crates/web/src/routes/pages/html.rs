//! HTML routes (`WikiPagesController`) and `PageCommentsController`
//! (`create`, `destroy`).

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::id::GlobalId;
use canvas_db::feature_flags::ContextRef;
use canvas_db::pages_store::{self as db, PageCommentRow};
use canvas_flags::{Env, Target};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use canvas_policy::Policy;
use serde_json::{Map, Value, json};

use super::{find_wiki_page, iso8601, titleize_ascii};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

// ============================================================================
// WikiPagesController HTML redirects & pages
// ============================================================================

/// `GET /courses/:course_id/wiki/:id` (`wiki_pages#show_redirect`, 301).
pub(crate) async fn course_show_redirect(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| show_redirect_inner(req, course, id)).await
}

async fn show_redirect_inner(req: Req, raw_course: String, raw_id: String) -> Result<Response, Fallback> {
    let cid = parse_id(&raw_course)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.workflow_state == "deleted" {
        return Err(Fallback("deleted course"));
    }
    let wiki_id = match course.wiki_id {
        Some(w) => w,
        None => {
            db::ensure_wiki_for_context(
                pool,
                "Course",
                course.id,
                course.name.as_deref().unwrap_or(""),
                course.root_account_id,
                req.ctx.clock.now_naive(),
            )
            .await?
            .id
        }
    };
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let perm_links = match Target::load(&fenv, ContextRef::Account(site_admin)).await? {
        Some(t) => fenv.feature_enabled(&t, "permanent_page_links").await?,
        None => false,
    };
    let slug = match find_wiki_page(pool, wiki_id, &raw_id, perm_links).await? {
        Some(pg) => {
            if perm_links {
                if let Some(lid) = pg.current_lookup_id {
                    db::lookup_slugs(pool, &[lid])
                        .await?
                        .pop()
                        .map(|(_, s)| s)
                        .or(pg.url)
                        .unwrap_or(raw_id)
                } else {
                    pg.url.unwrap_or(raw_id)
                }
            } else {
                pg.url.unwrap_or(raw_id)
            }
        }
        None => raw_id,
    };

    let mut query_parts = Vec::new();
    if let Some(m) = req.params.get("module_item_id") {
        query_parts.push(format!("module_item_id={}", api::params::cgi_escape(m)));
    }
    if let Some(t) = req.params.get("titleize") {
        query_parts.push(format!("titleize={}", api::params::cgi_escape(t)));
    }
    let mut loc = format!("{}/courses/{}/pages/{}", req.base_url(), course.id, slug);
    if !query_parts.is_empty() {
        loc.push('?');
        loc.push_str(&query_parts.join("&"));
    }
    Ok(redirect(StatusCode::MOVED_PERMANENTLY, &loc))
}

/// `GET /courses/:course_id/wiki` (`wiki_pages#front_page`).
pub(crate) async fn course_front_page(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| front_page_inner(req, course)).await
}

async fn front_page_inner(req: Req, raw_course: String) -> Result<Response, Fallback> {
    let cid = parse_id(&raw_course)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.workflow_state == "deleted" || course.horizon_course || course.homeroom_course {
        return Err(Fallback("course state or horizon/homeroom"));
    }
    let wiki = match course.wiki_id {
        Some(wid) => db::find_wiki(pool, wid).await?.ok_or(Fallback("wiki row"))?,
        None => {
            db::ensure_wiki_for_context(
                pool,
                "Course",
                course.id,
                course.name.as_deref().unwrap_or(""),
                course.root_account_id,
                req.ctx.clock.now_naive(),
            )
            .await?
        }
    };
    let me = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let scope = WikiScope {
        users: me.into_iter().collect(),
        accounts: vec![
            AccountId(site_admin),
            AccountId(req.ctx.domain_root_account.id),
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        courses: vec![CourseId(course.id)],
        wikis: vec![wiki.id],
        ..Default::default()
    };
    let facts = load_wiki(pool, &scope).await?;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let (can_read, rad) = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |fl| {
            let p = Policy::new(&facts, fl, now);
            (
                p.grants(p.wiki(wiki.id), me, "read"),
                p.grants(&p.facts.courses[&CourseId(course.id)], me, "read_as_admin"),
            )
        })
        .await?;
    if !can_read {
        return Err(Fallback("front_page not authorized"));
    }
    // Check tab enabled
    if !super::is_pages_tab_enabled(&super::PageContext::Course(course.clone()), rad)? {
        return Err(Fallback("pages tab disabled"));
    }

    let perm_links = match Target::load(&fenv, ContextRef::Account(site_admin)).await? {
        Some(t) => fenv.feature_enabled(&t, "permanent_page_links").await?,
        None => false,
    };
    let front_page = match wiki.get_front_page_url() {
        Some(fu) => find_wiki_page(pool, wiki.id, fu, perm_links).await?,
        None => None,
    };
    if front_page.is_none() {
        let loc = format!("{}/courses/{}/pages", req.base_url(), course.id);
        return Ok(redirect(StatusCode::FOUND, &loc));
    }
    Err(Fallback("wiki_pages#front_page HTML view (wiki_pages_js_env)"))
}

/// `GET /courses/:course_id/pages` (`wiki_pages#index`).
pub(crate) async fn course_index(
    State(app): State<AppState>,
    Path(_course): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |_req| async {
        // Needs rce_js_env + wiki_pages_js_env + ConditionalRelease + tutorial_js_env
        Err(Fallback("wiki_pages#index HTML view (rce_js_env)"))
    })
    .await
}

/// `GET /courses/:course_id/pages/:id` (`wiki_pages#show`).
/// Serves the non-canonical URL 302 redirect natively; hands HTML render & flash redirects to Rails.
pub(crate) async fn course_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_show_inner(req, course, id)).await
}

async fn course_show_inner(req: Req, raw_course: String, raw_id: String) -> Result<Response, Fallback> {
    let cid = parse_id(&raw_course)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.workflow_state == "deleted" {
        return Err(Fallback("deleted course"));
    }
    let Some(wid) = course.wiki_id else {
        return Err(Fallback("wiki_pages#show HTML view"));
    };
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let perm_links = match Target::load(&fenv, ContextRef::Account(site_admin)).await? {
        Some(t) => fenv.feature_enabled(&t, "permanent_page_links").await?,
        None => false,
    };
    if let Some(pg) = find_wiki_page(pool, wid, &raw_id, perm_links).await? {
        let canonical = if perm_links {
            if let Some(lid) = pg.current_lookup_id {
                db::lookup_slugs(pool, &[lid])
                    .await?
                    .pop()
                    .map(|(_, s)| s)
                    .or(pg.url.clone())
                    .unwrap_or_default()
            } else {
                pg.url.clone().unwrap_or_default()
            }
        } else {
            pg.url.clone().unwrap_or_default()
        };
        // Non-canonical URL redirect (e.g. /courses/:id/pages/:numeric_id -> /courses/:id/pages/:url)
        if raw_id != canonical && !canonical.is_empty() {
            // Only redirect if user can read and no DA restriction
            let has_da = pg.only_visible_to_overrides
                || pg.assignment_id.is_some()
                || db::page_has_active_overrides(pool, pg.id).await?;
            if !has_da {
                let me = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
                let scope = WikiScope {
                    users: me.into_iter().collect(),
                    accounts: vec![
                        AccountId(site_admin),
                        AccountId(req.ctx.domain_root_account.id),
                        AccountId(course.account_id),
                        AccountId(course.root_account_id),
                    ],
                    courses: vec![CourseId(course.id)],
                    wikis: vec![wid],
                    wiki_pages: vec![pg.id],
                    ..Default::default()
                };
                let facts = load_wiki(pool, &scope).await?;
                let now = req.ctx.clock.now_naive();
                let can_read = PolicyFlags::new(&req.ctx.app.flags)
                    .settle(&fenv, |fl| {
                        let p = Policy::new(&facts, fl, now);
                        p.grants(p.wiki_page(pg.id), me, "read")
                    })
                    .await?;
                if can_read {
                    let mut loc = format!("{}/courses/{}/pages/{}", req.base_url(), course.id, canonical);
                    if let Some(t) = req.params.get("titleize") {
                        loc.push_str(&format!("?titleize={}", api::params::cgi_escape(t)));
                    }
                    return Ok(redirect(StatusCode::FOUND, &loc));
                }
            }
        }
    }
    Err(Fallback("wiki_pages#show HTML view (wiki_pages_js_env)"))
}

/// `GET /courses/:course_id/pages/:id/edit` (`wiki_pages#edit`).
pub(crate) async fn course_edit(
    State(app): State<AppState>,
    Path(_path): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |_req| async {
        Err(Fallback("wiki_pages#edit HTML view (rce_js_env)"))
    })
    .await
}

/// `GET /courses/:course_id/pages/:wiki_page_id/revisions` (`wiki_pages#revisions`).
pub(crate) async fn course_revisions(
    State(app): State<AppState>,
    Path((course, page_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_revisions_inner(req, course, page_id)).await
}

async fn course_revisions_inner(
    req: Req,
    raw_course: String,
    raw_page: String,
) -> Result<Response, Fallback> {
    let cid = parse_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, cid, &["read"]).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    let Some(wid) = course.wiki_id else {
        return Err(Fallback("wiki_pages#revisions missing wiki"));
    };
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let perm_links = match Target::load(&fenv, ContextRef::Account(shell.site_admin)).await? {
        Some(t) => fenv.feature_enabled(&t, "permanent_page_links").await?,
        None => false,
    };
    let Some(pg) = find_wiki_page(pool, wid, &raw_page, perm_links).await? else {
        return Err(Fallback("wiki_pages#revisions page not found"));
    };
    // Guard against features that add extra ENV keys (master courses, pandapub, DA, block editor, etc.)
    if pg.only_visible_to_overrides
        || pg.assignment_id.is_some()
        || db::page_has_active_overrides(pool, pg.id).await?
        || db::course_has_master_course(pool, cid).await?
        || !db::pages_with_module_tags(pool, &[pg.id]).await?.is_empty()
    {
        return Err(Fallback("wiki_pages#revisions extra env"));
    }
    let me = UserId(shell.user.id);
    let scope = WikiScope {
        users: vec![me],
        accounts: vec![
            AccountId(shell.site_admin),
            AccountId(shell.root.id),
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        courses: vec![CourseId(cid)],
        wikis: vec![wid],
        wiki_pages: vec![pg.id],
        ..Default::default()
    };
    let facts = load_wiki(pool, &scope).await?;
    let now = req.ctx.clock.now_naive();
    let (can_rev, wiki_rights, page_rights) = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |fl| {
            let p = Policy::new(&facts, fl, now);
            let wp = p.wiki_page(pg.id);
            let w = p.wiki(wid);
            let can_rev = p.grants(wp, Some(me), "read_revisions");
            let wr: Map<String, Value> = ["read", "create_page", "update", "update_page", "delete_page", "publish_page", "view_unpublished_items", "manage_assign_to"]
                .iter()
                .map(|r| ((*r).to_string(), json!(p.grants(w, Some(me), r))))
                .collect();
            let pr: Map<String, Value> = ["read", "create", "update", "update_content", "delete", "read_revisions", "manage_assign_to"]
                .iter()
                .map(|r| ((*r).to_string(), json!(p.grants(wp, Some(me), r))))
                .collect();
            (can_rev, wr, pr)
        })
        .await?;
    if !can_rev {
        return Err(Fallback("wiki_pages#revisions not authorized"));
    }
    // Check if pandapub or block editor flags are on (they add ENV keys)
    if perm_links
        || Target::load(&fenv, ContextRef::Account(course.account_id))
            .await?
            .is_some_and(|_| false)
    {
        return Err(Fallback("wiki_pages#revisions permanent_page_links"));
    }
    let _ = (wiki_rights, page_rights, titleize_ascii);
    // Keep revisions HTML behind named fallback unless full set_js_wiki_data ENV is diffed
    let _ = (ctx, Crumb::text(""), Page::default());
    Err(Fallback("wiki_pages#revisions HTML view (set_js_wiki_data)"))
}

pub(crate) async fn group_html_fallback(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, move |_req| async {
        Err(Fallback("group page shell not ported"))
    })
    .await
}

// ============================================================================
// PageCommentsController (`POST .../comments`, `DELETE .../comments/:id`)
// ============================================================================

pub(crate) async fn page_comment_create(
    State(app): State<AppState>,
    Path((ep_id, entry_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    api::serve_json(app, req, move |call| {
        page_comment_create_inner(call, ep_id, entry_id, accept)
    })
    .await
}

async fn page_comment_create_inner(
    call: Call,
    raw_ep: String,
    raw_entry: String,
    accept: String,
) -> Result<Response, Fallback> {
    let ep_id = parse_id(&raw_ep)?;
    let entry_id = parse_id(&raw_entry)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ep) = db::find_active_eportfolio(pool, ep_id).await? else {
        return Err(Fallback("eportfolio not found"));
    };
    let Some(entry) = db::find_eportfolio_entry(pool, ep.id, entry_id).await? else {
        return Err(Fallback("eportfolio entry not found"));
    };
    // EportfolioEntry#set_policy: `given { |user| user && allow_comments } can :comment`
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if me.is_none() || !entry.allow_comments.unwrap_or(false) {
        return Err(Fallback("page_comment unauthorized"));
    }
    if !call.params.has("page_comment") {
        return Err(Fallback("missing page_comment param"));
    }
    let message = call.params.get("page_comment[message]");
    if message.is_some_and(|m| m.chars().count() > 65535) {
        return Err(Fallback("page_comment message too long"));
    }
    let now = call.ctx.clock.now_naive();
    let comment = db::insert_page_comment(pool, entry.id, me, message, now).await?;

    let wants_json = accept.contains("application/json") && !accept.contains("text/html");
    if wants_json {
        let mut res = call.json(page_comment_json(&comment));
        set_no_store(&mut res);
        return Ok(res);
    }
    // HTML redirect matching PageCommentsController#create
    let cat_slug = entry.category_slug.as_deref().unwrap_or("");
    let entry_slug = entry.slug.as_deref().unwrap_or("");
    let path = if cat_slug.is_empty() {
        format!("/eportfolios/{}", ep.id)
    } else if entry_slug.is_empty() {
        format!("/eportfolios/{}/{}", ep.id, cat_slug)
    } else {
        format!("/eportfolios/{}/{}/{}", ep.id, cat_slug, entry_slug)
    };
    let loc = format!("{}{path}", call.origin);
    let mut res = redirect(StatusCode::FOUND, &loc);
    set_no_store(&mut res);
    Ok(res)
}

pub(crate) async fn page_comment_destroy(
    State(app): State<AppState>,
    Path((ep_id, entry_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        page_comment_destroy_inner(call, ep_id, entry_id, id)
    })
    .await
}

async fn page_comment_destroy_inner(
    call: Call,
    raw_ep: String,
    raw_entry: String,
    raw_id: String,
) -> Result<Response, Fallback> {
    let ep_id = parse_id(&raw_ep)?;
    let entry_id = parse_id(&raw_entry)?;
    let comment_id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ep) = db::find_active_eportfolio(pool, ep_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(entry) = db::find_eportfolio_entry(pool, ep.id, entry_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(comment) = db::find_page_comment(pool, entry.id, comment_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if me != Some(ep.user_id) {
        return Err(Fallback("page_comment destroy non-owner"));
    }
    db::delete_page_comment(pool, comment.id).await?;
    let mut res = call.json(page_comment_json(&comment));
    set_no_store(&mut res);
    Ok(res)
}

fn set_no_store(res: &mut Response) {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
}

fn page_comment_json(c: &PageCommentRow) -> Value {
    json!({
        "page_comment": {
            "id": c.id,
            "message": c.message,
            "page_id": c.page_id,
            "page_type": c.page_type,
            "user_id": c.user_id,
            "created_at": iso8601(c.created_at),
            "updated_at": iso8601(c.updated_at),
        }
    })
}

fn parse_id(raw: &str) -> Result<i64, Fallback> {
    let Some(g) = GlobalId::parse(raw) else {
        return Err(Fallback("non-numeric id"));
    };
    if g.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    Ok(g.0)
}

fn redirect(status: StatusCode, location: &str) -> Response {
    let body = format!(
        "<html><body>You are being <a href=\"{location}\">redirected</a>.</body></html>"
    );
    let mut res = (status, body).into_response();
    if let Ok(v) = HeaderValue::from_str(location) {
        res.headers_mut().insert(header::LOCATION, v);
    }
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    res
}
