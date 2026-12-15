//! HTML routes (`WikiPagesController`: `index`, `show`, `front_page`, `edit`,
//! `revisions`, `show_redirect`) and `PageCommentsController` (`create`, `destroy`).

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store::{self as pedb, BlueprintStatus};
use canvas_db::pages_store::{self as db, CourseRow, PageCommentRow, WikiPageRow, WikiRow};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiPageLockInfo, WikiScope, load_wiki};
use canvas_serializers::{Need, Rows};
use serde_json::{Map, Value, json};

use super::json::{PageJsonOpts, build_wiki_page_json_raw, escape_url_segment};
use super::{PageContext, find_wiki_page, iso8601, value_to_bool};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::env_helpers::{
    ConditionalReleaseOpts, insert_conditional_release_js_env,
    insert_conditional_release_service_env, insert_js_rights, insert_tutorial_js_env,
    render_mark_as_done,
};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::wiki_env::{
    EditorFeature, WikiDataInputs, WikiPageData, WikiPagesEnvInputs, insert_js_wiki_data,
    insert_wiki_pages_js_env,
};
use crate::page::{self, CourseShell, Crumb, LoadOpts, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

/// Extra course rights needed across `wiki_pages` HTML actions.
const WIKI_HTML_EXTRA_RIGHTS: &[&str] = &[
    "manage",
    "manage_content",
    "manage_grades",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
    "view_unpublished_items",
];

/// `Wiki#set_policy` right order for `WIKI_RIGHTS`.
const WIKI_POLICY_RIGHTS: &[&str] = &[
    "read",
    "view_unpublished_items",
    "create_page",
    "update_page",
    "delete_page",
    "update",
    "publish_page",
    "manage_assign_to",
];

/// `WikiPage#set_policy` right order for `PAGE_RIGHTS`.
const PAGE_POLICY_RIGHTS: &[&str] = &[
    "read",
    "update_content",
    "read_revisions",
    "create",
    "update",
    "delete",
    "manage_assign_to",
];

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

/// `GET /groups/:group_id/wiki/:id` (`wiki_pages#show_redirect`, 301).
pub(crate) async fn group_show_redirect(
    State(app): State<AppState>,
    Path((group, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| redirect_inner(req, RedirectCtx::Group, group, id, false)).await
}

/// `GET /courses/:course_id/wiki/:id/revisions` (`wiki_pages#revisions_redirect`, 301).
pub(crate) async fn course_revisions_redirect(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| redirect_inner(req, RedirectCtx::Course, course, id, true)).await
}

/// `GET /courses/:course_id/wiki/:id/revisions/:revision_id` (`wiki_pages#revisions_redirect`, 301).
pub(crate) async fn course_revision_redirect(
    State(app): State<AppState>,
    Path((course, id, _rev)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| redirect_inner(req, RedirectCtx::Course, course, id, true)).await
}

/// `GET /groups/:group_id/wiki/:id/revisions` (`wiki_pages#revisions_redirect`, 301).
pub(crate) async fn group_revisions_redirect(
    State(app): State<AppState>,
    Path((group, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| redirect_inner(req, RedirectCtx::Group, group, id, true)).await
}

/// `GET /groups/:group_id/wiki/:id/revisions/:revision_id` (`wiki_pages#revisions_redirect`, 301).
pub(crate) async fn group_revision_redirect(
    State(app): State<AppState>,
    Path((group, id, _rev)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| redirect_inner(req, RedirectCtx::Group, group, id, true)).await
}

#[derive(Clone, Copy, PartialEq)]
enum RedirectCtx {
    Course,
    Group,
}

async fn show_redirect_inner(req: Req, raw_course: String, raw_id: String) -> Result<Response, Fallback> {
    redirect_inner(req, RedirectCtx::Course, raw_course, raw_id, false).await
}

/// A missing page with no slug cannot be passed to the named route. Rails
/// includes the models in the error report using ActiveRecord#inspect.
async fn blank_revision_url(
    req: &Req,
    kind: RedirectCtx,
    id: i64,
    wiki_id: i64,
    title: &str,
    fenv: &Env<'_>,
) -> Result<Fallback, Fallback> {
    use crate::api::params::ruby_str_inspect;
    let group = kind == RedirectCtx::Group;
    let raw = db::wiki_redirect_context(fenv.pool, group, id).await?;
    let row = super::json::stored_json(&raw)?;
    let zone = crate::time_parse::request_zone(&req.ctx).await?;
    let mut attrs = Vec::new();
    for (key, value) in row.as_object().expect("row_to_json object") {
        let repr = match value {
            Value::Null => "nil".into(),
            Value::String(s) if key.ends_with("_at") => {
                if let Ok(t) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
                    let local = zone.utc_to_local(t).format("%Y-%m-%d %H:%M:%S%.9f");
                    let offset = zone.offset_at_utc(t) / 60;
                    let sign = if offset < 0 { '-' } else { '+' };
                    format!("\"{local} {sign}{:02}{:02}\"", offset.abs() / 60, offset.abs() % 60)
                } else {
                    ruby_str_inspect(s)
                }
            }
            Value::String(s) if key == "tab_configuration" || key == "settings" =>
                super::json::yaml_string(&api::raised::yaml(s)?)?,
            Value::String(s) if s.chars().count() > 50 =>
                ruby_str_inspect(&format!("{}...", s.chars().take(50).collect::<String>())),
            Value::String(s) => ruby_str_inspect(s),
            other => other.to_string(),
        };
        attrs.push(format!("{key}: {repr}"));
    }
    let (class, key) = if group { ("Group", "group_id") } else { ("Course", "course_id") };
    let mut message = format!(
        "No route matches {{action: \"show\", controller: \"wiki_pages\", {key}: #<{class} {}>",
        attrs.join(", ")
    );
    // The course's attributes alone normally exceed ErrorReport's limit.
    {
        let me = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
        let course_id = if group { row["context_id"].as_i64().filter(|_| row["context_type"] == "Course") } else { Some(id) };
        let mut facts = load_wiki(fenv.pool, &WikiScope {
            users: me.into_iter().collect(),
            accounts: [fenv.site_admin_id, fenv.domain_root_account_id, row["account_id"].as_i64(), row["root_account_id"].as_i64()]
                .into_iter().flatten().map(AccountId).collect(),
            courses: course_id.map(CourseId).into_iter().collect(),
            groups: group.then_some(id).into_iter().collect(),
            wikis: vec![wiki_id],
            wiki_pages: Vec::new(),
        }).await?;
        let publish = PolicyFlags::new(&req.ctx.app.flags).settle(fenv, |fl| {
            let policy = Policy::new(&facts, fl, req.ctx.clock.now_naive());
            policy.grants(policy.wiki(wiki_id), me, "publish_page")
        }).await?;
        let state = if publish { "unpublished" } else { "active" };
        let roles = row["default_wiki_editing_roles"].as_str().unwrap_or(if group { "members" } else { "teachers" });
        let context = if group {
            canvas_policy::wiki_page::WikiContext::Group(id)
        } else {
            canvas_policy::wiki_page::WikiContext::Course(CourseId(id))
        };
        facts.wiki.wiki_pages.insert(0, canvas_policy::wiki_page::WikiPage {
            id: 0, wiki_id, context, workflow_state: state.into(), editing_roles: Some(roles.into()),
            unlock_at: None, lock_at: None, assignment_id: None, could_be_locked: false, only_visible_to_overrides: false,
        });
        let (wiki_rights, page_rights, _) = eval_wiki_and_page_rights_for(
            req, fenv, &facts, wiki_id, Some(0), me, req.ctx.clock.now_naive(),
        ).await?;
        let mut page = Page::default();
        insert_js_rights(&mut page.env, "WIKI_RIGHTS", &wiki_rights);
        insert_js_rights(&mut page.env, "PAGE_RIGHTS", &page_rights.expect("temporary page rights"));
        crate::after_write::note_page(page);
        crate::after_write::note_team("unknown");
        message.push_str(&format!(
            ", id: #<WikiPage id: nil, wiki_id: {wiki_id}, title: {}, body: nil, workflow_state: \"{state}\", user_id: nil, created_at: nil, updated_at: nil, url: \"\", protected_editing: false, editing_roles: \"{roles}\", revised_at: nil, could_be_locked: nil, cloned_item_id: nil, migration_id: nil, assignment_id: nil, old_assignment_id: nil, todo_date: nil, context_id: {id}, context_type: \"{class}\", root_account_id: nil, publish_at: nil, current_lookup_id: nil, unlock_at: nil, lock_at: nil, only_visible_to_overrides: false>}}",
            ruby_str_inspect(title),
        ));
    }
    Ok(Fallback::raised("ActionController::UrlGenerationError", message))
}

/// `show_redirect` (301 to the page, keeping `titleize` and `module_item_id`)
/// and `revisions_redirect` (301 to the page's revisions). Neither authorizes.
async fn redirect_inner(
    req: Req,
    kind: RedirectCtx,
    raw_context: String,
    raw_id: String,
    revisions: bool,
) -> Result<Response, Fallback> {
    let cid = match kind {
        RedirectCtx::Course => api::find::course_id_in(&req.ctx, &raw_context).await?,
        RedirectCtx::Group => api::find::group_id(&req.ctx, &raw_context).await?,
    }.ok_or(Fallback::NOT_FOUND)?;
    let pool = req.ctx.app.db.default_pool();
    let (segment, context_id, wiki_id) = match kind {
        RedirectCtx::Course => {
            let Some(course) = db::find_course(pool, cid).await? else {
                return Err(Fallback::NOT_FOUND);
            };
            if course.workflow_state == "deleted" {
                // not an API request, so `get_context` has no `@token`
                return Err(Fallback::NOT_FOUND);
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
            ("courses", course.id, wiki_id)
        }
        RedirectCtx::Group => {
            let Some(group) = db::find_group(pool, cid).await? else {
                return Err(Fallback::NOT_FOUND);
            };
            if group.workflow_state == "deleted" {
                return Err(Fallback::NOT_FOUND);
            }
            let wiki_id = match group.wiki_id {
                Some(id) => id,
                None => {
                    db::ensure_wiki_for_context(
                        pool,
                        "Group",
                        group.id,
                        group.name.as_deref().unwrap_or(""),
                        group.root_account_id,
                        req.ctx.clock.now_naive(),
                    )
                    .await?
                    .id
                }
            };
            ("groups", group.id, wiki_id)
        }
    };
    let site_admin = crate::site_admin::id(&req.ctx).await?;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let perm_links = flag_on(&fenv, ContextRef::Account(site_admin), "permanent_page_links").await?;
    let slug = match find_wiki_page(pool, wiki_id, &raw_id, perm_links).await? {
        Some(pg) => resolve_effective_url(pool, &pg, perm_links)
            .await?
            .filter(|s| !s.is_empty())
            .unwrap_or(raw_id),
        // `build_wiki_page`'s unsaved page carries `url_for` of the title
        None if revisions => {
            let title = match req.params.get("titleize") {
                Some(t) if !t.is_empty() && !value_to_bool(t) => cgi_unescape(&raw_id)?,
                _ => crate::inflector::titleize(&raw_id),
            };
            let url = crate::stringex::url_for(&title);
            if url.is_empty() {
                return Err(blank_revision_url(&req, kind, context_id, wiki_id, &title, &fenv).await?);
            }
            url
        }
        // `get_wiki_page` builds an unsaved page; its URL is the index.
        None => String::new(),
    };

    let mut loc = format!("{}/{}/{}/pages", req.base_url(), segment, context_id);
    if !slug.is_empty() {
        loc.push('/');
        loc.push_str(&slug);
    }
    if revisions {
        loc.push_str("/revisions");
    } else {
        let mut query_parts = Vec::new();
        if let Some(m) = req.params.get("module_item_id") {
            query_parts.push(format!("module_item_id={}", api::params::cgi_escape(m)));
        }
        if let Some(t) = req.params.get("titleize") {
            query_parts.push(format!("titleize={}", api::params::cgi_escape(t)));
        }
        if !query_parts.is_empty() {
            loc.push('?');
            loc.push_str(&query_parts.join("&"));
        }
    }
    let mut res = crate::redirect::found(&loc);
    *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
    // `cache_buster`
    res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

/// `GET /courses/:course_id/wiki` (`wiki_pages#front_page`).
pub(crate) async fn course_front_page(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| front_page_inner(req, course, headers)).await
}

/// `front_page`'s `authorized_action(@context.wiki, ...)` refusal with no
/// front page: the course's 401 page under the pages tab, carrying what
/// `set_js_rights` and `set_js_wiki_data` set (`@page` is nil).
async fn front_page_unauthorized(
    mut req: Req,
    cid: i64,
    course: db::CourseRow,
    wiki: &db::WikiRow,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let fenv = flag_env(&req, &shell);
    let me = UserId(shell.user.id);
    let now = req.ctx.clock.now_naive();
    // Wiki#front_page builds a temporary record when the configured slug
    // has no page. The before_actions still put that record in the 401.
    let (page, facts) = if let Some(url) = wiki.get_front_page_url() {
        let (mut pg, facts) = build_new_course_page(&req, &shell, &fenv, &course, wiki, url, me, now).await?;
        pg.title = Some(crate::inflector::titleize(url));
        pg.url = Some(url.to_owned());
        pg.body = None;
        (Some(pg), facts)
    } else {
        (None, load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wiki.id, &[]).await?)
    };
    let (wiki_rights, page_rights, _) =
        eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, page.as_ref().map(|pg| pg.id), me, now).await?;
    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    if let Some(rights) = page_rights {
        insert_js_rights(&mut env, "PAGE_RIGHTS", &rights);
    }
    let effective_url;
    let page = if let Some(pg) = page {
        let (page_json, url) = build_html_wiki_page_json(
            &req, &shell, &fenv, &facts, &course, wiki, &pg, false,
            determine_editor_feature(&fenv, &course).await?, false,
        ).await?;
        effective_url = url;
        Some(WikiPageData { page_json, effective_url: &effective_url, latest_revision: None })
    } else {
        None
    };
    insert_js_wiki_data(
        &mut env,
        &WikiDataInputs {
            course_id: cid,
            course_name: course.name.as_deref().unwrap_or(""),
            default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
            can_read_course: ctx.can("read"),
            course_home: false,
            page,
        },
    );
    let opts = crate::routes::discussions::pages::CourseUnauthOpts { env, active_tab: Some("pages"), ..Default::default() };
    crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await
}

async fn front_page_inner(mut req: Req, raw_course: String, headers: header::HeaderMap) -> Result<Response, Fallback> {
    let cid = api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if course.workflow_state == "deleted" {
        return Err(Fallback::NOT_FOUND);
    }
    let wiki = ensure_course_wiki(pool, &course, req.ctx.clock.now_naive()).await?;
    let site_admin = crate::site_admin::id(&req.ctx).await?;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let perm_links = flag_on(&fenv, ContextRef::Account(site_admin), "permanent_page_links").await?;
    let front_page = match wiki.get_front_page_url() {
        Some(fu) => find_wiki_page(pool, wiki.id, fu, perm_links).await?,
        None => None,
    };
    // If there is no front page, check read auth + tab enabled and 302 to /pages
    let Some(pg) = front_page else {
        let me = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
        let facts = load_course_wiki_facts(pool, me, site_admin, req.ctx.domain_root_account.id, &course, wiki.id, &[]).await?;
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
            if req.ctx.login.is_none() {
                // the login redirect keeps the action's `cache_buster`
                let at = crate::page::error_pages::ErrorAt { login_no_store: true, ..crate::page::error_pages::ErrorAt::new("Course", cid, Some("pages")) };
                return Err(Fallback::unauthorized_at(at));
            }
            return front_page_unauthorized(req, cid, course, &wiki, headers).await;
        }
        if !super::is_pages_tab_enabled(pool, &PageContext::Course(course.clone()), rad).await? {
            // `render_tab_disabled`
            let base = req.base_url();
            return crate::routes::discussions::pages::redirect_course_tab_disabled(&req, &headers, &base, cid);
        }
        let loc = format!("{}/courses/{}/pages", req.base_url(), course.id);
        let xhr = crate::page::error_pages::is_xhr(&headers);
        return Ok(crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&loc)));
    };

    // Front page exists: render wiki_pages/show HTML
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let ctx = CourseShell::load_opts(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS,
        LoadOpts { any_root: true, k5: true, horizon: true, ..LoadOpts::default() }).await?;
    let csp = course_root_csp(&fenv, &shell, &course).await?;

    let me = UserId(shell.user.id);
    let facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wiki.id, &[pg.id]).await?;
    let now = req.ctx.clock.now_naive();
    let (wiki_rights, page_rights, can_read_wiki) = eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, Some(pg.id), me, now).await?;
    let pages_tab_enabled = ctx.tab_enabled(page::nav::TAB_PAGES);
    if !can_read_wiki && shell.anonymous {
        // `authorized_action` sends nobody to the login page (the before_actions wrote nothing)
        let at = crate::page::error_pages::ErrorAt { login_no_store: true, ..crate::page::error_pages::ErrorAt::new("Course", cid, Some("pages")) };
        return Err(Fallback::unauthorized_at(at));
    }

    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    let text_editor_pref = user_text_editor_pref(&shell);

    // `set_js_wiki_data` runs `wiki_page_json` before the action's checks
    let (mut page_json, effective_url) = build_html_wiki_page_json(
        &req,
        &shell,
        &fenv,
        &facts,
        &course,
        &wiki,
        &pg,
        perm_links,
        editor_feature,
        ctx.can("participate_as_student"),
    )
    .await?;
    if let Value::Object(o) = &mut page_json {
        crate::page::env_helpers::localize_times(o, &["created_at", "updated_at", "todo_date", "publish_at"], &shell.zone()?);
    }
    let latest_revision = pedb::wiki_page_max_version(pool, pg.id).await?;

    let needs_prereq_js = needs_prerequisites_lookup(&page_json);
    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights.expect("page rights"));
    insert_js_wiki_data(
        &mut env,
        &WikiDataInputs {
            course_id: cid,
            course_name: course.name.as_deref().unwrap_or(""),
            default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
            can_read_course: ctx.can("read"),
            course_home: false,
            page: Some(WikiPageData {
                page_json,
                effective_url: &effective_url,
                latest_revision,
            }),
        },
    );
    if !can_read_wiki {
        let opts = crate::routes::discussions::pages::CourseUnauthOpts { env, active_tab: Some("pages"), ..Default::default() };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }
    if !pages_tab_enabled {
        // `render_tab_disabled`
        return crate::routes::discussions::pages::redirect_course_tab_disabled(&req, &headers, &shell.base_url, cid);
    }

    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let sections = pedb::active_course_sections(pool, cid).await?;
    insert_wiki_pages_js_env(
        &mut env,
        &WikiPagesEnvInputs {
            pool,
            base_url: &shell.base_url,
            course: &course_env,
            account_chain: &account_chain,
            sections: &sections,
            pages_tab_enabled,
            can_set_todo_date: ctx.can("manage_content") || ctx.can("manage_course_content_edit"),
            can_manage_differentiation_tags: can_manage_tags(&ctx),
            editor_feature,
            text_editor_preference: text_editor_pref.map(Value::String),
            permanent_page_links: perm_links,
            ai_alt_text_enabled: false,
        },
        |r| ctx.try_can(r),
    )
    .await?;

    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(page::nav::TAB_PAGES))
        .then(|| format!("/courses/{cid}/student_view/1"));
    let l = shell.locale.as_str();
    let pages_crumb = pages_crumb_for(l, &ctx, cid);
    let title = crate::i18n::join_title(l, &[pg.title.as_deref().unwrap_or(""), course.name.as_deref().unwrap_or("")]);
    let mut js_bundles = Vec::new();
    if needs_prereq_js {
        js_bundles.push("prerequisites_lookup");
    }
    js_bundles.push("wiki_page_show");
    let alignments = outcome_alignments(&req, l, &fenv, &course, pg.id, &mut env, &mut js_bundles).await?;
    let immersive_reader_context_root = immersive_reader_context_root(&fenv, &shell, &course).await?;
    let page = ctx.page_k5_mode(&shell, Page {
        csp,
        immersive_reader_page: true,
        immersive_reader_context_root,
        title: Some(title),
        js_bundles,
        css_bundles: vec!["wiki_page"],
        env,
        crumbs: vec![pages_crumb],
        active_tab: Some("pages".into()),
        content: format!("<div id=\"wiki_page_show\"></div>\n{alignments}<div id=\"module_navigation_target\"></div>"),
        padless: true,
        student_view_button,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /courses/:course_id/pages` (`wiki_pages#index`).
pub(crate) async fn course_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_index_inner(req, course, headers)).await
}

async fn course_index_inner(
    mut req: Req,
    raw_course: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let opts = LoadOpts { any_root: true, horizon: true, ..LoadOpts::default() };
    let ctx = CourseShell::load_opts(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS, opts).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let wiki = ensure_course_wiki(pool, &course, req.ctx.clock.now_naive()).await?;
    let fenv = flag_env(&req, &shell);
    let me = UserId(shell.user.id);
    let facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wiki.id, &[]).await?;
    let now = req.ctx.clock.now_naive();
    let (wiki_rights, _, can_read_wiki) = eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, None, me, now).await?;
    if !can_read_wiki {
        let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
        let mut env = Map::new();
        insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
        insert_js_wiki_data(
            &mut env,
            &WikiDataInputs {
                course_id: cid,
                course_name: course.name.as_deref().unwrap_or(""),
                default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
                can_read_course: ctx.can("read"),
                course_home: false,
                page: None,
            },
        );
        insert_rce_js_env(
            &mut env,
            &RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: RceContext::Course {
                    account_id: course.account_id,
                    can_upload_files: ctx.can("manage_files_add"),
                    can_edit_files: ctx.can("manage_files_edit"),
                    read_as_admin: ctx.can("read_as_admin"),
                    files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
                },
                account_chain: Some(&account_chain),
            },
        )
        .await?;
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                env,
                active_tab: Some("pages"),
                ..Default::default()
            },
        )
        .await;
    }
    if !ctx.tab_enabled(page::nav::TAB_PAGES) {
        return crate::routes::discussions::pages::redirect_course_tab_disabled(
            &req,
            &headers,
            &shell.base_url,
            cid,
        );
    }

    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    let text_editor_pref = user_text_editor_pref(&shell);
    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let sections = pedb::active_course_sections(pool, cid).await?;

    let mut env = Map::new();
    // 1. before_action :set_js_rights
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    // 2. before_action :set_js_wiki_data
    insert_js_wiki_data(
        &mut env,
        &WikiDataInputs {
            course_id: cid,
            course_name: course.name.as_deref().unwrap_or(""),
            default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
            can_read_course: ctx.can("read"),
            course_home: false,
            page: None,
        },
    );
    // 3. before_action :rce_js_env
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::Course {
                account_id: course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    // 4. js_env(ConditionalRelease::Service.env_for(@context))
    insert_conditional_release_service_env(&mut env, &course_env, &account_chain);
    // 5. wiki_pages_js_env(@context)
    insert_wiki_pages_js_env(
        &mut env,
        &WikiPagesEnvInputs {
            pool,
            base_url: &shell.base_url,
            course: &course_env,
            account_chain: &account_chain,
            sections: &sections,
            pages_tab_enabled: ctx.tab_enabled(page::nav::TAB_PAGES),
            can_set_todo_date: ctx.can("manage_content") || ctx.can("manage_course_content_edit"),
            can_manage_differentiation_tags: can_manage_tags(&ctx),
            editor_feature,
            text_editor_preference: text_editor_pref.map(Value::String),
            permanent_page_links: perm_links,
            ai_alt_text_enabled: false,
        },
        |r| ctx.try_can(r),
    )
    .await?;
    // 6. set_tutorial_js_env
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(page::nav::TAB_PAGES))
        .then(|| format!("/courses/{cid}/student_view/1"));
    let l = shell.locale.as_str();
    let pages_crumb = pages_crumb_for(l, &ctx, cid);
    let pages_title = crate::i18n::t(l, "wiki_pages.index.titles.pages", "Pages", &[]);
    let title = crate::i18n::join_title(l, &[course.name.as_deref().unwrap_or(""), &pages_title]);
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["wiki_page_index"],
        css_bundles: vec!["wiki_page", "tinymce"],
        env,
        crumbs: vec![pages_crumb],
        active_tab: Some("pages".into()),
        content: String::new(),
        padless: true,
        student_view_button,
        ..Page::default()
    });
    let res = page::render(&req, &shell, page).await?;
    // `log_asset_access(["pages", @context], "pages", "other")`
    if !shell.anonymous {
        canvas_db::courses_rows::log_course_context_access(pool, me.0, cid, course.root_account_id, "pages", "other", now).await.map_err(Fallback::after_write)?;
    }
    Ok(res)
}

/// `GET /courses/:course_id/pages/:id` (`wiki_pages#show`).
pub(crate) async fn course_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_show_inner(req, course, id, headers)).await
}

async fn course_show_inner(
    mut req: Req,
    raw_course: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let pool = req.ctx.app.db.default_pool();
    let Some(mut course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if course.workflow_state == "deleted" {
        return Err(Fallback::NOT_FOUND);
    }
    let now = req.ctx.clock.now_naive();
    let wiki = ensure_course_wiki(pool, &course, now).await?;
    let wid = wiki.id;
    course.wiki_id = Some(wid);
    let site_admin = crate::site_admin::id(&req.ctx).await?;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let perm_links = flag_on(&fenv, ContextRef::Account(site_admin), "permanent_page_links").await?;
    // a raise in `get_wiki_page` renders the 500 page in the course, with
    // `wiki_pages#show`'s student view button (`STUDENT_VIEW_PAGES`, no tab)
    let in_course = |e: Fallback| {
        if e.0 == Fallback::RAISED.0 {
            let at = crate::page::error_pages::ErrorAt { student_view: true, ..crate::page::error_pages::ErrorAt::default() };
            crate::after_write::note_error_at(crate::page::error_pages::ErrorAt { ctx: Some(("Course", cid)), ..at });
        }
        e
    };
    let Some(pg) = find_wiki_page(pool, wid, &raw_id, perm_links).await.map_err(in_course)? else {
        return handle_missing_page_redirect(&req, &headers, &course, &wiki, &raw_id, now).await.map_err(in_course);
    };
    let canonical = resolve_effective_url(pool, &pg, perm_links)
        .await?
        .unwrap_or_default();

    // Non-canonical URL redirect (e.g. /courses/:id/pages/:numeric_id -> /courses/:id/pages/:url)
    if raw_id != canonical && !canonical.is_empty() {
        let has_da = pg.only_visible_to_overrides
            || pg.assignment_id.is_some()
            || db::page_has_active_overrides(pool, pg.id).await?;
        // `authorized_action(:read) && enforce_assignment_visible`, then the redirect
        if has_da && req.ctx.login.is_some() {
            let shell = Shell::load_k5(&req).await?;
            let ctx = CourseShell::load_opts(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS,
        LoadOpts { any_root: true, k5: true, horizon: true, ..LoadOpts::default() }).await?;
            if !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
                let loc = format!("{}/courses/{cid}/pages", shell.base_url);
                let msg = crate::i18n::t_inferred(&shell.locale, "You do not have access to the requested resource.", &[]);
                return redirect_with_flash(&req, &headers, &loc, "error", &msg);
            }
        }
        let me = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
        let facts = load_course_wiki_facts(pool, me, site_admin, req.ctx.domain_root_account.id, &course, wid, &[pg.id]).await?;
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
            return Ok(crate::redirect::found(&loc));
        }
        // unreadable: `authorized_action` renders the same 401 as the canonical URL
    }

    // Canonical HTML render; logged out, a public course renders for nobody
    use crate::routes::auth::login_redirect as anon;
    let shell = if req.ctx.login.is_some() {
        Shell::load_k5(&req).await?
    } else if anon::anon_can_read_course(&req, cid).await? {
        Shell::load_anonymous(&req).await?
    } else {
        let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
        return anon::unauthorized_to_login(&req, cookie).map(anon::no_cache);
    };
    let ctx = CourseShell::load_opts(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS,
        LoadOpts { any_root: true, k5: true, horizon: true, ..LoadOpts::default() }).await?;
    let csp = course_root_csp(&fenv, &shell, &course).await?;

    let me = (!shell.anonymous).then_some(UserId(shell.user.id));
    let facts = load_course_wiki_facts(pool, me, shell.site_admin, shell.root.id, &course, wid, &[pg.id]).await?;
    let (wiki_rights, page_rights, _) = eval_wiki_and_page_rights_for(&req, &fenv, &facts, wid, Some(pg.id), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let can_read_page = page_rights.iter().any(|&(k, v)| k == "read" && v);
    if me.is_none() && !can_read_page {
        // `authorized_action` with no user redirects to the login page
        let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
        return anon::unauthorized_to_login(&req, cookie).map(anon::no_cache);
    }
    // enforce_assignment_visible only filters a logged-in user.
    if can_read_page && me.is_some() && !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
        let loc = format!("{}/courses/{cid}/pages", shell.base_url);
        let msg = crate::i18n::t_inferred(&shell.locale, "You do not have access to the requested resource.", &[]);
        return redirect_with_flash(&req, &headers, &loc, "error", &msg);
    }

    let page_is_locked = eval_page_lock_deep_for(&req, &fenv, &facts, pg.id, me, now).await? != WikiPageLockInfo::Unlocked;
    let zone = shell.zone()?;

    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    let text_editor_pref = user_text_editor_pref(&shell);
    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let sections = pedb::active_course_sections(pool, cid).await?;

    let (mut page_json, effective_url) = build_html_wiki_page_json(
        &req,
        &shell,
        &fenv,
        &facts,
        &course,
        &wiki,
        &pg,
        perm_links,
        editor_feature,
        ctx.can("participate_as_student"),
    )
    .await?;
    // `js_env` writes the page's times in `Time.zone`
    if let Value::Object(o) = &mut page_json {
        crate::page::env_helpers::localize_times(o, &["created_at", "updated_at", "todo_date", "publish_at"], &zone);
    }
    let latest_revision = pedb::wiki_page_max_version(pool, pg.id).await?;

    let needs_prereq_js = needs_prerequisites_lookup(&page_json);
    let mut env = Map::new();
    // 1. before_action :set_js_rights
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
    // 2. before_action :set_js_wiki_data
    insert_js_wiki_data(
        &mut env,
        &WikiDataInputs {
            course_id: cid,
            course_name: course.name.as_deref().unwrap_or(""),
            default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
            can_read_course: ctx.can("read"),
            course_home: false,
            page: Some(WikiPageData {
                page_json,
                effective_url: &effective_url,
                latest_revision,
            }),
        },
    );
    // 3. conditional_release_js_env (no-op when disabled)
    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts::default(),
    )
    .await?;
    if !can_read_page {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                env,
                active_tab: Some("pages"),
                ..Default::default()
            },
        )
        .await;
    }
    // 4. wiki_pages_js_env(@context)
    insert_wiki_pages_js_env(
        &mut env,
        &WikiPagesEnvInputs {
            pool,
            base_url: &shell.base_url,
            course: &course_env,
            account_chain: &account_chain,
            sections: &sections,
            pages_tab_enabled: ctx.tab_enabled(page::nav::TAB_PAGES),
            can_set_todo_date: ctx.can("manage_content") || ctx.can("manage_course_content_edit"),
            can_manage_differentiation_tags: can_manage_tags(&ctx),
            editor_feature,
            text_editor_preference: text_editor_pref.map(Value::String),
            permanent_page_links: perm_links,
            ai_alt_text_enabled: false,
        },
        |r| ctx.try_can(r),
    )
    .await?;
    // 5. set_master_course_js_env_data(@page, @context)
    if ctx.can("read_as_admin") && pg.id != 0 {
        if let Some(mc_data) = wiki_page_master_course_js_env(pool, cid, &pg).await? {
            env.insert("MASTER_COURSE_DATA".into(), Value::Object(mc_data));
        }
    }

    if perm_links {
        env.insert("TITLE_AVAILABILITY_PATH".into(), json!(format!("/api/v1/courses/{}/page_title_availability", escape_url_segment(&raw_course))));
    }
    if !module_item_exists(&req).await? {
        let page = ctx.page_k5_mode(&shell, Page { env, active_tab: Some("pages".into()), ..Default::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
    }
    let mark_done = if page_is_locked {
        String::new()
    } else {
        render_mark_as_done(
            pool,
            cid,
            "WikiPage",
            pg.id,
            req.params.get("module_item_id"),
            shell.user.id,
            ctx.can("participate_as_student"),
            ctx.can("view_unpublished_items"),
        )
        .await?
    };

    let student_view_button = ctx
        .can("use_student_view")
        .then(|| format!("/courses/{cid}/student_view/1"));
    let l = shell.locale.as_str();
    let pages_crumb = pages_crumb_for(l, &ctx, cid);
    let page_title = pg.title.as_deref().unwrap_or("");
    let title = crate::i18n::join_title(l, &[page_title, course.name.as_deref().unwrap_or("")]);
    let mut js_bundles = Vec::new();
    if needs_prereq_js {
        js_bundles.push("prerequisites_lookup");
    }
    let mut action_features = Vec::new();
    let study = flag_on(&fenv, ContextRef::Course(cid), "study_assist").await?;
    let notebook = flag_on(&fenv, ContextRef::Account(course.account_id), "notebook").await?;
    if (study || notebook) && !shell.anonymous && course.workflow_state == "available"
        && canvas_db::courses_self_enroll::user_is_student(pool, cid, shell.user.id, false).await?
    {
        if study {
            env.insert("WIKI_PAGE_ID".into(), json!(pg.url));
            let mut tools = Vec::new();
            for (flag, label) in [
                ("study_assist_summarize", "Summarize"),
                ("study_assist_quiz_me", "Quiz me"),
                ("study_assist_flashcards", "Flashcards"),
            ] {
                if flag_on(&fenv, ContextRef::Course(cid), flag).await? {
                    tools.push(label);
                }
            }
            env.insert("STUDY_ASSIST_TOOLS".into(), json!(tools));
            action_features.push(("study_assist", json!(true)));
            js_bundles.push("study_assist");
        }
        if notebook {
            action_features.push(("notebook", json!(true)));
            let config = crate::routes::gated::career_config_yaml(pool, req.ctx.app.test_mode).await;
            let hosts = &config["public_app_config"]["hosts"];
            // CanvasCareer::Config#public_app_config assigns hosts["canvas"].
            if hosts.is_badvalue() || hosts.is_null() {
                let method = if config["public_app_config"].is_badvalue() || config["public_app_config"].is_null() { "[]" } else { "[]=" };
                crate::after_write::note_error_at(page::error_pages::ErrorAt::new("Course", cid, Some("pages")));
                crate::after_write::note_page(Page { env, action_features, js_bundles, padless: true, ..Default::default() });
                return Err(Fallback::raised("NoMethodError", format!("undefined method '{method}' for nil")));
            }
            env.insert("WIKI_PAGE_ID".into(), json!(pg.url));
            env.insert("WIKI_PAGE_UPDATED_AT".into(), json!(crate::page::env_helpers::iso8601_in(&zone, pg.updated_at)));
            env.insert("JOURNEY_URL".into(), json!(hosts["journey"].as_str()));
            js_bundles.push("notebook");
        }
    }
    js_bundles.push("wiki_page_show");
    let alignments = outcome_alignments(&req, l, &fenv, &course, pg.id, &mut env, &mut js_bundles).await?;
    let content = format!(
        "{mark_done}<div id=\"wiki_page_show\"></div>\n{alignments}<div id=\"module_navigation_target\"></div>"
    );
    let immersive_reader_context_root = immersive_reader_context_root(&fenv, &shell, &course).await?;
    let page = ctx.page_k5_mode(&shell, Page {
        csp,
        immersive_reader_page: true,
        immersive_reader_context_root,
        title: Some(title),
        js_bundles,
        action_features,
        css_bundles: vec!["wiki_page"],
        env,
        crumbs: vec![pages_crumb, Crumb::text(page_title)],
        active_tab: Some("pages".into()),
        content,
        padless: true,
        student_view_button,
        ..Page::default()
    });
    let res = page::render(&req, &shell, page).await?;
    // `log_asset_access(@page, "wiki", @wiki)`
    if !shell.anonymous {
        let membership_type = canvas_db::courses_rows::first_course_enrollment_type(pool, cid, shell.user.id).await?;
        let _ = canvas_db::courses_rows::log_course_asset_access(
            pool,
            shell.user.id,
            cid,
            course.root_account_id,
            &format!("wiki_page_{}", pg.id),
            "wiki",
            &format!("wiki_{wid}"),
            membership_type.as_deref(),
            pg.title.as_deref(),
            now,
        )
        .await;
    }
    Ok(res)
}

/// `GET /courses/:course_id/pages/:id/edit` (`wiki_pages#edit`).
pub(crate) async fn course_edit(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_edit_inner(req, course, id, headers)).await
}

async fn course_edit_inner(
    mut req: Req,
    raw_course: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(mut course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let bp_status = pedb::course_blueprint_status(pool, cid).await?;
    let now = req.ctx.clock.now_naive();
    let wiki = ensure_course_wiki(pool, &course, now).await?;
    let wid = wiki.id;
    course.wiki_id = Some(wid);
    let fenv = flag_env(&req, &shell);
    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let me = UserId(shell.user.id);

    let mut csp = None;
    let (pg, facts) = match find_wiki_page(pool, wid, &raw_id, perm_links).await? {
        Some(pg) => {
            csp = course_root_csp(&fenv, &shell, &course).await?;
            let facts = load_course_wiki_facts(
                pool,
                Some(me),
                shell.site_admin,
                shell.root.id,
                &course,
                wid,
                &[pg.id],
            )
            .await?;
            (pg, facts)
        }
        None => {
            // `ApplicationController#get_wiki_page` + `Wiki#build_wiki_page` + `WikiPage#initialize_wiki_page`
            let (title, url) = match req.params.get("titleize") {
                Some(t) if !t.is_empty() && !value_to_bool(t) => {
                    let decoded = cgi_unescape(&raw_id)?;
                    let slug = crate::stringex::url_for(&decoded);
                    (decoded, slug)
                }
                _ => {
                    let t = crate::inflector::titleize(&raw_id);
                    // `opts[:url] = WikiPage.url_for(opts[:title])`
                    let u = crate::stringex::url_for(&t);
                    (t, u)
                }
            };
            let mut facts = load_course_wiki_facts(
                pool,
                Some(me),
                shell.site_admin,
                shell.root.id,
                &course,
                wid,
                &[],
            )
            .await?;
            let can_publish = PolicyFlags::new(&req.ctx.app.flags)
                .settle(&fenv, |fl| {
                    let p = Policy::new(&facts, fl, now);
                    p.grants(p.wiki(wid), Some(me), "publish_page")
                })
                .await?;
            let is_front_page = wiki.get_front_page_url().is_some_and(|fu| fu == url);
            let workflow_state = if is_front_page || !can_publish {
                "active"
            } else {
                "unpublished"
            }
            .to_string();
            let body = if is_front_page {
                Some(crate::i18n::t(
                    &shell.locale,
                    "application.wiki_front_page_default_content_course",
                    "Welcome to your new course wiki!",
                    &[],
                ))
            } else {
                None
            };
            let editing_roles = course
                .default_wiki_editing_roles
                .clone()
                .unwrap_or_else(|| "teachers".to_string());
            facts.wiki.wiki_pages.insert(
                0,
                canvas_policy::wiki_page::WikiPage {
                    id: 0,
                    wiki_id: wid,
                    context: canvas_policy::wiki_page::WikiContext::Course(CourseId(cid)),
                    workflow_state: workflow_state.clone(),
                    editing_roles: Some(editing_roles.clone()),
                    unlock_at: None,
                    lock_at: None,
                    assignment_id: None,
                    could_be_locked: false,
                    only_visible_to_overrides: false,
                },
            );
            let pg = WikiPageRow {
                id: 0,
                wiki_id: wid,
                title: Some(title),
                body,
                workflow_state,
                user_id: None,
                created_at: now,
                updated_at: now,
                url: Some(url),
                protected_editing: Some(false),
                editing_roles: Some(editing_roles),
                revised_at: None,
                could_be_locked: Some(false),
                cloned_item_id: None,
                migration_id: None,
                assignment_id: None,
                old_assignment_id: None,
                todo_date: None,
                context_id: cid,
                context_type: "Course".to_string(),
                root_account_id: Some(course.root_account_id),
                publish_at: None,
                current_lookup_id: None,
                unlock_at: None,
                lock_at: None,
                only_visible_to_overrides: false,
            };
            (pg, facts)
        }
    };

    let (wiki_rights, page_rights, _) = eval_wiki_and_page_rights(&req, &fenv, &facts, wid, Some(pg.id), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let can_edit = page_rights
        .iter()
        .any(|&(k, v)| (k == "update" || k == "update_content") && v);
    let content_restricted = if pg.id != 0 && bp_status == BlueprintStatus::Child {
        wiki_page_content_restricted(pool, &pg).await?
    } else {
        false
    };
    if !can_edit || content_restricted {
        let can_read_page = page_rights.iter().any(|&(k, v)| k == "read" && v);
        if can_read_page && pg.id != 0 {
            let eff_url = resolve_effective_url(pool, &pg, perm_links)
                .await?
                .unwrap_or_default();
            if !eff_url.is_empty() {
                return redirect_cannot_edit_page(
                    &req,
                    &headers,
                    &shell.base_url,
                    cid,
                    &eff_url,
                    pg.title.as_deref().unwrap_or(""),
                );
            }
        }
        // `before_action :set_js_rights`, `:set_js_wiki_data`, `:rce_js_env` run before `authorized_action`
        let editor_feature = determine_editor_feature(&fenv, &course).await?;
        let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
        let (page_json, effective_url) = build_html_wiki_page_json(
            &req,
            &shell,
            &fenv,
            &facts,
            &course,
            &wiki,
            &pg,
            perm_links,
            editor_feature,
            ctx.can("participate_as_student"),
        )
        .await?;
        let latest_revision = if pg.id == 0 {
            None
        } else {
            pedb::wiki_page_max_version(pool, pg.id).await?
        };
        let mut env = Map::new();
        insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
        insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
        insert_js_wiki_data(
            &mut env,
            &WikiDataInputs {
                course_id: cid,
                course_name: course.name.as_deref().unwrap_or(""),
                default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
                can_read_course: ctx.can("read"),
                course_home: false,
                page: Some(WikiPageData {
                    page_json,
                    effective_url: &effective_url,
                    latest_revision,
                }),
            },
        );
        insert_rce_js_env(
            &mut env,
            &RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: RceContext::Course {
                    account_id: course.account_id,
                    can_upload_files: ctx.can("manage_files_add"),
                    can_edit_files: ctx.can("manage_files_edit"),
                    read_as_admin: ctx.can("read_as_admin"),
                    files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
                },
                account_chain: Some(&account_chain),
            },
        )
        .await?;
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            env,
            active_tab: Some("pages"),
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }
    if pg.id != 0 && !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
        let loc = format!("{}/courses/{cid}/pages", shell.base_url);
        let msg = crate::i18n::t_inferred(&shell.locale, "You do not have access to the requested resource.", &[]);
        return redirect_with_flash(&req, &headers, &loc, "error", &msg);
    }

    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    let text_editor_pref = user_text_editor_pref(&shell);
    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let sections = pedb::active_course_sections(pool, cid).await?;

    let (page_json, effective_url) = build_html_wiki_page_json(
        &req,
        &shell,
        &fenv,
        &facts,
        &course,
        &wiki,
        &pg,
        perm_links,
        editor_feature,
        ctx.can("participate_as_student"),
    )
    .await?;
    let latest_revision = if pg.id == 0 {
        None
    } else {
        pedb::wiki_page_max_version(pool, pg.id).await?
    };

    let mut env = Map::new();
    // 1. before_action :set_js_rights
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
    // 2. before_action :set_js_wiki_data
    insert_js_wiki_data(
        &mut env,
        &WikiDataInputs {
            course_id: cid,
            course_name: course.name.as_deref().unwrap_or(""),
            default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
            can_read_course: ctx.can("read"),
            course_home: false,
            page: Some(WikiPageData {
                page_json,
                effective_url: &effective_url,
                latest_revision,
            }),
        },
    );
    // 3. before_action :rce_js_env
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::Course {
                account_id: course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    // 3b. set_master_course_js_env_data(@page, @context)
    if ctx.can("read_as_admin") && pg.id != 0 {
        if let Some(mc_data) = wiki_page_master_course_js_env(pool, cid, &pg).await? {
            env.insert("MASTER_COURSE_DATA".into(), Value::Object(mc_data));
        }
    }
    // 4. js_env(ConditionalRelease::Service.env_for(@context))
    insert_conditional_release_service_env(&mut env, &course_env, &account_chain);
    // 5. wiki_pages_js_env(@context)
    insert_wiki_pages_js_env(
        &mut env,
        &WikiPagesEnvInputs {
            pool,
            base_url: &shell.base_url,
            course: &course_env,
            account_chain: &account_chain,
            sections: &sections,
            pages_tab_enabled: ctx.tab_enabled(page::nav::TAB_PAGES),
            can_set_todo_date: ctx.can("manage_content") || ctx.can("manage_course_content_edit"),
            can_manage_differentiation_tags: can_manage_tags(&ctx),
            editor_feature,
            text_editor_preference: text_editor_pref.map(Value::String),
            permanent_page_links: perm_links,
            ai_alt_text_enabled: false,
        },
        |r| ctx.try_can(r),
    )
    .await?;

    let l = shell.locale.as_str();
    let pages_crumb = pages_crumb_for(l, &ctx, cid);
    let page_title = pg.title.as_deref().unwrap_or("");
    let title = crate::i18n::join_title(l, &[page_title, course.name.as_deref().unwrap_or("")]);
    let page = ctx.page(Page {
        csp,
        title: Some(title),
        js_bundles: vec!["wiki_page_edit"],
        css_bundles: vec!["wiki_page", "tinymce"],
        env,
        crumbs: vec![pages_crumb, Crumb::text(page_title)],
        active_tab: Some("pages".into()),
        content: String::new(),
        padless: true,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /courses/:course_id/new_page` (`wiki_pages#new`).
pub(crate) async fn course_new(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_new_inner(req, course, headers)).await
}

async fn course_new_inner(
    mut req: Req,
    raw_course: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let cid = api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let wiki = ensure_course_wiki(pool, &course, req.ctx.clock.now_naive()).await?;
    let fenv = flag_env(&req, &shell);
    let me = UserId(shell.user.id);
    let facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wiki.id, &[]).await?;
    let now = req.ctx.clock.now_naive();
    let (wiki_rights, _, _) = eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, None, me, now).await?;
    let can_update_wiki = wiki_rights.iter().any(|&(k, v)| k == "update" && v);
    let bce_enabled = flag_on(&fenv, ContextRef::Account(course.account_id), "block_content_editor").await?
        && flag_on(&fenv, ContextRef::Course(course.id), "block_content_editor_eap").await?;

    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    insert_js_wiki_data(
        &mut env,
        &WikiDataInputs {
            course_id: cid,
            course_name: course.name.as_deref().unwrap_or(""),
            default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
            can_read_course: ctx.can("read"),
            course_home: false,
            page: None,
        },
    );
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::Course {
                account_id: course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    if !bce_enabled {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                env,
                active_tab: Some("pages"),
                ..Default::default()
            },
        )
        .await;
    }
    if !can_update_wiki {
        // Rails calls `render_unauthorized_action` twice here (DoubleRenderError + ErrorReport).
        return Err(super::double_render_error());
    }

    let l = shell.locale.as_str();
    let pages_crumb = pages_crumb_for(l, &ctx, cid);
    let pages_t = crate::i18n::t(l, "wiki_pages.new.titles.pages", "Pages", &[]);
    let new_page_t = crate::i18n::t(l, "wiki_pages.new.titles.new_page", "New Page", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&pages_t, &new_page_t])),
        js_bundles: vec!["pages"],
        css_bundles: vec!["tinymce", "pages"],
        env,
        crumbs: vec![pages_crumb, Crumb::text(new_page_t)],
        active_tab: Some("pages".into()),
        collapse_course_menu: true,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /courses/:course_id/pages/:wiki_page_id/revisions` (`wiki_pages#revisions`).
pub(crate) async fn course_revisions(
    State(app): State<AppState>,
    Path((course, page_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_revisions_inner(req, course, page_id, headers)).await
}

async fn course_revisions_inner(
    mut req: Req,
    raw_course: String,
    raw_page: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let wiki = ensure_course_wiki(pool, &course, req.ctx.clock.now_naive()).await?;
    let wid = wiki.id;
    let fenv = flag_env(&req, &shell);
    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let me = UserId(shell.user.id);
    let now = req.ctx.clock.now_naive();
    let (pg, facts) = match find_wiki_page(pool, wid, &raw_page, perm_links).await? {
        Some(pg) => {
            let facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wid, &[pg.id]).await?;
            (pg, facts)
        }
        None => {
            build_new_course_page(&req, &shell, &fenv, &course, &wiki, &raw_page, me, now).await?
        }
    };
    let csp = course_root_csp(&fenv, &shell, &course).await?;

    let (wiki_rights, page_rights, _) = eval_wiki_and_page_rights(&req, &fenv, &facts, wid, Some(pg.id), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let can_rev = page_rights.iter().any(|&(k, v)| k == "read_revisions" && v);
    if !can_rev {
        let can_read_page = page_rights.iter().any(|&(k, v)| k == "read" && v);
        if can_read_page && pg.id != 0 {
            let eff_url = resolve_effective_url(pool, &pg, perm_links)
                .await?
                .unwrap_or_default();
            if !eff_url.is_empty() {
                let title = pg.title.as_deref().unwrap_or("");
                let msg = format!("You are not allowed to review the historical revisions of \"{title}\".");
                let loc = format!("{}/courses/{cid}/pages/{eff_url}", shell.base_url);
                return redirect_with_flash(&req, &headers, &loc, "warning", &msg);
            }
        }
        let editor_feature = determine_editor_feature(&fenv, &course).await?;
        let (page_json, effective_url) = build_html_wiki_page_json(
            &req,
            &shell,
            &fenv,
            &facts,
            &course,
            &wiki,
            &pg,
            perm_links,
            editor_feature,
            ctx.can("participate_as_student"),
        )
        .await?;
        let latest_revision = if pg.id == 0 { None } else { pedb::wiki_page_max_version(pool, pg.id).await? };
        let mut env = Map::new();
        insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
        insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
        insert_js_wiki_data(
            &mut env,
            &WikiDataInputs {
                course_id: cid,
                course_name: course.name.as_deref().unwrap_or(""),
                default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
                can_read_course: ctx.can("read"),
                course_home: false,
                page: Some(WikiPageData {
                    page_json,
                    effective_url: &effective_url,
                    latest_revision,
                }),
            },
        );
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            env,
            active_tab: Some("pages"),
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }
    if pg.id != 0 && !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
        let loc = format!("{}/courses/{cid}/pages", shell.base_url);
        let msg = crate::i18n::t_inferred(&shell.locale, "You do not have access to the requested resource.", &[]);
        return redirect_with_flash(&req, &headers, &loc, "error", &msg);
    }

    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    let (page_json, effective_url) = build_html_wiki_page_json(
        &req,
        &shell,
        &fenv,
        &facts,
        &course,
        &wiki,
        &pg,
        perm_links,
        editor_feature,
        ctx.can("participate_as_student"),
    )
    .await?;
    let latest_revision = if pg.id == 0 { None } else { pedb::wiki_page_max_version(pool, pg.id).await? };

    let mut env = Map::new();
    // 1. before_action :set_js_rights
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
    // 2. before_action :set_js_wiki_data
    insert_js_wiki_data(
        &mut env,
        &WikiDataInputs {
            course_id: cid,
            course_name: course.name.as_deref().unwrap_or(""),
            default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
            can_read_course: ctx.can("read"),
            course_home: false,
            page: Some(WikiPageData {
                page_json,
                effective_url: &effective_url,
                latest_revision,
            }),
        },
    );

    let l = shell.locale.as_str();
    let pages_crumb = pages_crumb_for(l, &ctx, cid);
    let page_title = pg.title.as_deref().unwrap_or("");
    let page_url = if pg.id == 0 {
        format!("{}/courses/{cid}/pages", shell.base_url)
    } else {
        format!(
            "{}/courses/{cid}/pages/{}",
            shell.base_url,
            escape_url_segment(&effective_url)
        )
    };
    let title = crate::i18n::t(
        l,
        "wiki_pages.revisions.page_revisions_title",
        "%{title} revisions: %{context_name}",
        &[("title", page_title), ("context_name", course.name.as_deref().unwrap_or(""))],
    );
    let page = ctx.page(Page {
        csp,
        title: Some(title),
        js_bundles: vec!["wiki_page_revisions"],
        css_bundles: vec![],
        env,
        crumbs: vec![
            pages_crumb,
            Crumb::link(page_title, page_url),
            Crumb::text(crate::i18n::t(l, "crumbs.revisions", "Revisions", &[])),
        ],
        active_tab: Some("pages".into()),
        content: "<div id=\"wiki_page_revisions\" class=\"clearfix\">\n</div>".into(),
        padless: true,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// Shared HTML helpers for WikiPagesController
// ============================================================================

pub(super) fn flag_env<'a>(req: &'a Req, shell: &Shell) -> Env<'a> {
    Env {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

pub(super) async fn flag_on(fenv: &Env<'_>, target: ContextRef, name: &str) -> Result<bool, Fallback> {
    match Target::load(fenv, target).await? {
        Some(t) => Ok(fenv.feature_enabled(&t, name).await?),
        None => Ok(false),
    }
}

async fn ensure_course_wiki(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    now: chrono::NaiveDateTime,
) -> Result<WikiRow, Fallback> {
    if let Some(wid) = course.wiki_id {
        if let Some(w) = db::find_wiki(pool, wid).await? {
            return Ok(w);
        }
    }
    Ok(db::ensure_wiki_for_context(
        pool,
        "Course",
        course.id,
        course.name.as_deref().unwrap_or(""),
        course.root_account_id,
        now,
    )
    .await?)
}

pub(super) async fn resolve_effective_url(
    pool: &canvas_db::PgPool,
    pg: &WikiPageRow,
    perm_links: bool,
) -> Result<Option<String>, Fallback> {
    if perm_links {
        if let Some(lid) = pg.current_lookup_id {
            if let Some((_, slug)) = db::lookup_slugs(pool, &[lid]).await?.pop() {
                return Ok(Some(slug));
            }
        }
    }
    Ok(pg.url.clone())
}

const WIKI_PAGE_MC_LOCK_KEYS: &[&str] = &[
    "content",
    "settings",
    "state",
    "points",
    "due_dates",
    "availability_dates",
];

async fn wiki_page_content_restricted(
    pool: &canvas_db::PgPool,
    pg: &WikiPageRow,
) -> Result<bool, Fallback> {
    use canvas_db::discussions_store as ddb;
    use crate::routes::discussions::edit_page::parse_mc_restrictions;
    let Some(mid) = pg
        .migration_id
        .as_deref()
        .filter(|m| m.starts_with("mastercourse_"))
    else {
        return Ok(false);
    };
    let raw = ddb::child_content_restrictions_by_migration_ids(pool, &[mid.to_string()])
        .await?
        .into_iter()
        .next()
        .and_then(|(_, r)| r);
    let restrictions = parse_mc_restrictions(raw.as_deref());
    Ok(restrictions.get("all").and_then(Value::as_bool) == Some(true)
        || restrictions.get("content").and_then(Value::as_bool) == Some(true))
}

async fn wiki_page_master_course_api_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    pg: &WikiPageRow,
    include_defaults: bool,
) -> Result<Option<Map<String, Value>>, Fallback> {
    use canvas_db::discussions_store as ddb;
    use crate::routes::discussions::edit_page::{default_restrictions_for_type, parse_mc_restrictions};

    match pedb::course_blueprint_status(pool, course_id).await? {
        BlueprintStatus::Master => {
            let Some(tpl) = ddb::find_full_master_template(pool, course_id).await? else {
                return Ok(None);
            };
            let raw = ddb::master_content_tag_restrictions_by_content(
                pool,
                tpl.id,
                "WikiPage",
                &[pg.id],
            )
            .await?
            .into_iter()
            .next()
            .and_then(|(_, r)| r);
            let restrictions = parse_mc_restrictions(raw.as_deref());
            let is_restricted = restrictions.values().any(|v| v.as_bool() == Some(true));
            let mut m = Map::new();
            m.insert("is_master_course_master_content".into(), json!(true));
            m.insert("restricted_by_master_course".into(), json!(is_restricted));
            if is_restricted {
                m.insert("master_course_restrictions".into(), Value::Object(restrictions));
            }
            if include_defaults {
                let defaults = default_restrictions_for_type(&tpl, "WikiPage");
                m.insert("default_restrictions".into(), Value::Object(defaults));
            }
            Ok(Some(m))
        }
        BlueprintStatus::Child => {
            if let Some(mid) = pg
                .migration_id
                .as_deref()
                .filter(|m| m.starts_with("mastercourse_"))
            {
                let raw = ddb::child_content_restrictions_by_migration_ids(
                    pool,
                    &[mid.to_string()],
                )
                .await?
                .into_iter()
                .next()
                .and_then(|(_, r)| r);
                let restrictions = parse_mc_restrictions(raw.as_deref());
                let all_locked = restrictions.get("all").and_then(Value::as_bool) == Some(true);
                let is_restricted = all_locked
                    || WIKI_PAGE_MC_LOCK_KEYS
                        .iter()
                        .any(|k| restrictions.get(*k).and_then(Value::as_bool) == Some(true));
                let mut m = Map::new();
                m.insert("is_master_course_child_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(is_restricted));
                if is_restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(restrictions));
                }
                Ok(Some(m))
            } else {
                Ok(Some(Map::new()))
            }
        }
        BlueprintStatus::None => Ok(None),
    }
}

async fn wiki_page_master_course_js_env(
    pool: &canvas_db::PgPool,
    course_id: i64,
    pg: &WikiPageRow,
) -> Result<Option<Map<String, Value>>, Fallback> {
    wiki_page_master_course_api_data(pool, course_id, pg, true).await
}

pub(super) fn redirect_with_flash(
    req: &Req,
    headers: &header::HeaderMap,
    loc: &str,
    flash_key: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    // `redirect_to` keeps the incoming flash
    sess.flash_keep_set(flash_key, msg);
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(loc, true)?;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}

fn redirect_cannot_edit_page(
    req: &Req,
    headers: &header::HeaderMap,
    base_url: &str,
    course_id: i64,
    page_url: &str,
    title: &str,
) -> Result<Response, Fallback> {
    let msg = format!("You are not allowed to edit the page \"{title}\".");
    let loc = format!("{base_url}/courses/{course_id}/pages/{page_url}");
    redirect_with_flash(req, headers, &loc, "warning", &msg)
}

/// Port of `WikiPagesController#show` lines 100-117 when `@page.new_record?`.
async fn handle_missing_page_redirect(
    req: &Req,
    headers: &header::HeaderMap,
    course: &CourseRow,
    wiki: &WikiRow,
    raw_id: &str,
    now: chrono::NaiveDateTime,
) -> Result<Response, Fallback> {
    let shell = if req.ctx.login.is_some() {
        Shell::load_k5(req).await?
    } else {
        Shell::load_anonymous(req).await?
    };
    let cid = course.id;
    let wid = wiki.id;

    let pool = req.ctx.app.db.default_pool();
    let fenv = flag_env(req, &shell);
    let me = (!shell.anonymous).then_some(UserId(shell.user.id));

    let facts = load_course_wiki_facts(
        pool,
        me,
        shell.site_admin,
        shell.root.id,
        course,
        wid,
        &[],
    )
    .await?;
    let editing_roles = course
        .default_wiki_editing_roles
        .clone()
        .unwrap_or_else(|| "teachers".to_string());
    let missing = MissingPage {
        shell: &shell,
        fenv: &fenv,
        wiki,
        raw_id,
        context_path: format!("courses/{cid}"),
        page_context: canvas_policy::wiki_page::WikiContext::Course(CourseId(cid)),
        editing_roles,
    };
    missing_page_redirect(req, headers, &missing, facts, now).await
}

/// The context of a page `handle_missing_page_redirect` builds.
pub(super) struct MissingPage<'a> {
    pub shell: &'a Shell,
    pub fenv: &'a Env<'a>,
    pub wiki: &'a WikiRow,
    pub raw_id: &'a str,
    /// `courses/1` or `groups/2`.
    pub context_path: String,
    pub page_context: canvas_policy::wiki_page::WikiContext,
    /// `context.default_wiki_editing_roles || default_roles`.
    pub editing_roles: String,
}

/// `@page.new_record?` in `WikiPagesController#show`: the built page's
/// rights pick the edit redirect or the index redirect.
pub(super) async fn missing_page_redirect(
    req: &Req,
    headers: &header::HeaderMap,
    m: &MissingPage<'_>,
    mut facts: canvas_policy::facts::Facts,
    now: chrono::NaiveDateTime,
) -> Result<Response, Fallback> {
    let (shell, fenv, wiki, raw_id) = (m.shell, m.fenv, m.wiki, m.raw_id);
    let wid = wiki.id;
    let pool = req.ctx.app.db.default_pool();
    let me = (!shell.anonymous).then_some(UserId(shell.user.id));
    // `@page_name`: `CGI.unescape`d again when `titleize` is false
    let (page_name, title, url) = match req.params.get("titleize") {
        Some(t) if !t.is_empty() && !value_to_bool(t) => {
            let decoded = cgi_unescape(raw_id)?;
            let slug = crate::stringex::url_for(&decoded);
            (decoded.clone(), decoded, slug)
        }
        _ => {
            let t = crate::inflector::titleize(raw_id);
            let u = crate::stringex::url_for(&t);
            (raw_id.to_string(), t, u)
        }
    };

    let can_publish = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = Policy::new(&facts, fl, now);
            p.grants(p.wiki(wid), me, "publish_page")
        })
        .await?;
    let is_front_page = wiki.get_front_page_url().is_some_and(|fu| fu == url);
    let workflow_state = if is_front_page || !can_publish {
        "active"
    } else {
        "unpublished"
    }
    .to_string();
    facts.wiki.wiki_pages.insert(
        0,
        canvas_policy::wiki_page::WikiPage {
            id: 0,
            wiki_id: wid,
            context: m.page_context,
            workflow_state,
            editing_roles: Some(m.editing_roles.clone()),
            unlock_at: None,
            lock_at: None,
            assignment_id: None,
            could_be_locked: false,
            only_visible_to_overrides: false,
        },
    );
    let (_, page_rights, _) =
        eval_wiki_and_page_rights_for(req, fenv, &facts, wid, Some(0), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let can_edit = page_rights
        .iter()
        .any(|&(k, v)| (k == "update" || k == "update_content") && v);

    // `deleted_last.where(url: @page.url)`: the built page's url is its title's slug
    let deleted_url = crate::stringex::url_for(&title);
    let existing_deleted = db::find_page_by_urls(pool, wid, &[deleted_url], true)
        .await?
        .is_some_and(|p| p.workflow_state == "deleted");

    let l = shell.locale.as_str();
    if can_edit {
        let msg = crate::i18n::t(
            l,
            "wiki_pages.notices.create_non_existent_page",
            "The page \"%{title}\" does not exist, but you can create it below",
            &[("title", &title)],
        );
        // `CGI.escape(@page_name).tr("+", " ")`, then the route escapes the segment
        let encoded_name = api::params::cgi_escape(&page_name).replace('+', " ");
        let seg = super::json::escape_url_segment(&encoded_name);
        let mut loc = format!("{}/{}/pages/{seg}/edit", shell.base_url, m.context_path);
        if let Some(t) = req.params.get("titleize") {
            loc.push_str(&format!("?titleize={}", api::params::cgi_escape(t)));
        }
        redirect_with_flash(req, headers, &loc, "info", &msg)
    } else {
        let msg = if existing_deleted {
            crate::i18n::t(
                l,
                "wiki_pages.notices.page_deleted",
                "The page \"%{title}\" has been deleted.",
                &[("title", &title)],
            )
        } else {
            crate::i18n::t(
                l,
                "wiki_pages.notices.page_does_not_exist",
                "The page \"%{title}\" does not exist.",
                &[("title", &title)],
            )
        };
        let loc = format!("{}/{}/pages", shell.base_url, m.context_path);
        redirect_with_flash(req, headers, &loc, "warning", &msg)
    }
}

/// Port of `WikiPage#visible_to_user?` for HTML actions (`enforce_assignment_visible`).
/// Returns `Ok(true)` if visible, `Ok(false)` if hidden from this user by DA overrides.
async fn check_page_da_visible(
    pool: &canvas_db::PgPool,
    ctx: &CourseShell,
    course_id: i64,
    user_id: i64,
    pg: &WikiPageRow,
) -> Result<bool, Fallback> {
    if !db::wiki_page_visible_to_everyone(
        pool,
        pg.id,
        pg.only_visible_to_overrides,
        pg.assignment_id,
    )
    .await?
    {
        let is_teacher_or_mgr = ctx.can("read_as_admin")
            || ctx.can("manage_grades")
            || ctx.can("manage_assignments_add")
            || ctx.can("manage_assignments_edit")
            || ctx.can("manage_assignments_delete")
            || ctx.can("manage_course_content_add")
            || ctx.can("manage_course_content_edit")
            || ctx.can("manage_course_content_delete");
        if !is_teacher_or_mgr {
            let user_ids = if db::user_has_been_observer(pool, course_id, user_id).await? {
                let obs = db::observed_student_ids(pool, course_id, user_id).await?;
                if obs.is_empty() {
                    return Ok(true);
                }
                let mut ids = Vec::with_capacity(obs.len() + 1);
                ids.push(user_id);
                ids.extend(obs);
                ids
            } else {
                vec![user_id]
            };
            if !db::is_wiki_page_visible_to_students(
                pool,
                course_id,
                &user_ids,
                pg.id,
                pg.assignment_id,
            )
            .await?
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// `CGI.unescape`: `+` is a space and `%XX` a byte. Bytes that are not
/// UTF-8 make Ruby's `WikiPage.url_for` raise.
pub(super) fn cgi_unescape(s: &str) -> Result<String, Fallback> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| Fallback::raised("ArgumentError", "invalid byte sequence in UTF-8".into()))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `ENV.csp` for a course under another root account than the domain's:
/// `csp_enabled?` reads `csp_context.root_account`, the course's own. (The
/// shell already falls back when the domain root has the flag.)
async fn course_root_csp(
    fenv: &Env<'_>,
    shell: &Shell,
    course: &CourseRow,
) -> Result<Option<crate::page::csp::Policy>, Fallback> {
    if course.root_account_id == shell.root.id
        || !flag_on(fenv, ContextRef::Account(course.root_account_id), "javascript_csp").await?
    {
        return Ok(None);
    }
    let pool = fenv.pool;
    let chain = crate::page::csp::chain_ids(pool, course.account_id).await?;
    crate::page::csp::course_policy_with_flag(pool, shell, course.id, &chain, true).await
}

/// `show_immersive_reader?` reads `@context.root_account`: for a course
/// under another root than the domain's, its flag.
async fn immersive_reader_context_root(fenv: &Env<'_>, shell: &Shell, course: &CourseRow) -> Result<Option<bool>, Fallback> {
    if course.root_account_id == shell.root.id {
        return Ok(None);
    }
    Ok(Some(flag_on(fenv, ContextRef::Account(course.root_account_id), "immersive_reader_wiki_pages").await?))
}

/// `show.html.erb`'s block under the root account's
/// `outcome_alignment_non_scoring_content`: the `outcome_alignments` bundle
/// and the widget mount, with `set_outcomes_alignment_js_env`'s
/// `ENV.canvas_outcomes` once the course has outcome links and its root
/// account has outcomes service credentials. Gives the mount's markup.
pub(super) async fn outcome_alignments(
    req: &Req,
    l: &str,
    fenv: &Env<'_>,
    course: &CourseRow,
    page_id: i64,
    env: &mut Map<String, Value>,
    js_bundles: &mut Vec<&'static str>,
) -> Result<&'static str, Fallback> {
    if !flag_on(fenv, ContextRef::Account(course.root_account_id), "outcome_alignment_non_scoring_content").await? {
        return Ok("");
    }
    js_bundles.push("outcome_alignments");
    const MOUNT: &str = "<div id=\"canvas_outcomes_alignment_widget\"></div>\n\n";
    let pool = fenv.pool;
    if !db::course_has_outcome_links(pool, course.id).await? {
        return Ok(MOUNT);
    }
    let settings = canvas_db::accounts::layout(pool, course.root_account_id).await?.and_then(|a| a.settings);
    let now = req.ctx.clock.now().timestamp();
    let Some((domain, jwt)) = outcomes_domain_jwt(settings.as_deref(), "outcome_alignment_sets.create", now)? else {
        return Ok(MOUNT);
    };
    let protocol = std::env::var("OUTCOMES_SERVICE_PROTOCOL").unwrap_or_else(|_| {
        if crate::dynamic_settings::rails_env(req.ctx.app.test_mode) == "production" { "https" } else { "http" }.into()
    });
    let host = (!domain.trim().is_empty()).then(|| format!("{protocol}://{domain}"));
    env.insert(
        "canvas_outcomes".into(),
        json!({
            "artifact_type": "canvas.page",
            "artifact_id": page_id,
            "context_uuid": course.uuid,
            "host": host,
            "jwt": jwt,
            "empty_set_heading": crate::i18n::t_inferred(l, "Align outcomes to this page", &[]),
        }),
    );
    Ok(MOUNT)
}

/// `CanvasOutcomesHelper#extract_domain_jwt(root_account, scope)`: the
/// `settings[:provision]["outcomes"]` domain and an HS512 JWT for `scope`,
/// when it has `:consumer_key`, `:jwt_secret` and `:domain`.
fn outcomes_domain_jwt(settings: Option<&str>, scope: &str, now: i64) -> Result<Option<(String, String)>, Fallback> {
    use canvas_core::yaml::Value as Y;
    use hmac::{Hmac, Mac};
    let template_error = |m: String| Fallback::raised("ActionView::Template::Error", m);
    // `hash[key]`: a plain Hash tells a symbol key from a string one; an
    // indifferent hash stores and looks up strings
    let get = |hash: &Y, k: &str, sym: bool| -> Option<Y> {
        let (pairs, indifferent) = match hash {
            Y::Hash(p) => (p, false),
            Y::HashWithIndifferentAccess(p) => (p, true),
            _ => return None,
        };
        pairs
            .iter()
            .find(|(key, _)| match key {
                Y::Symbol(s) => sym && !indifferent && s == k,
                Y::Str(s) => (!sym || indifferent) && s == k,
                _ => false,
            })
            .map(|(_, v)| v.clone())
    };
    let Some(top) = settings.and_then(|s| canvas_core::yaml::decode(s).ok()) else {
        return Ok(None);
    };
    // `settings.dig(:provision, "outcomes") || {}`
    let outcomes = match get(&top, "provision", true) {
        None | Some(Y::Nil) => None,
        Some(p @ (Y::Hash(_) | Y::HashWithIndifferentAccess(_))) => get(&p, "outcomes", false),
        Some(other) => return Err(template_error(format!("{} does not have #dig method", ruby_class(&other)))),
    };
    // `key?(:consumer_key)` and the rest
    let fields = match outcomes {
        None | Some(Y::Nil | Y::Bool(false)) => return Ok(None),
        Some(h @ (Y::Hash(_) | Y::HashWithIndifferentAccess(_))) => {
            [get(&h, "consumer_key", true), get(&h, "jwt_secret", true), get(&h, "domain", true)]
        }
        Some(other) => {
            return Err(template_error(format!(
                "undefined method 'key?' for an instance of {}",
                ruby_class(&other)
            )));
        }
    };
    let [Some(consumer_key), Some(secret), Some(domain)] = fields else {
        return Ok(None);
    };
    let secret = match &secret {
        Y::Str(s) => s.as_bytes(),
        Y::Binary(b) => b.as_slice(),
        Y::Nil | Y::Bool(false) => &[][..],
        _ => return Err(template_error("HMAC key expected to be a String".into())),
    };
    if domain == Y::Nil {
        return Ok(None);
    }
    let consumer_key = api::raised::yaml_json_utc(&consumer_key)?;
    let host = api::raised::yaml_json_utc(&domain)?;
    let domain = match &domain {
        Y::Bool(false) => String::new(),
        Y::Array(a) if a.is_empty() => String::new(),
        Y::Hash(h) | Y::HashWithIndifferentAccess(h) if h.is_empty() => String::new(),
        _ => super::json::yaml_string(&domain)?,
    };
    // `JWT.encode(payload, jwt_secret, "HS512")`
    let b64 = |b: &[u8]| {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
    };
    let payload = json!({ "host": host, "consumer_key": consumer_key, "scope": scope, "exp": now + 86_400 });
    let input = format!("{}.{}", b64(br#"{"alg":"HS512"}"#), b64(payload.to_string().as_bytes()));
    let mut mac = Hmac::<sha2::Sha512>::new_from_slice(secret).expect("HMAC takes any key");
    mac.update(input.as_bytes());
    let jwt = format!("{input}.{}", b64(&mac.finalize().into_bytes()));
    Ok(Some((domain, jwt)))
}

/// The Ruby class name of a YAML value, for an error message.
pub(super) fn ruby_class(v: &canvas_core::yaml::Value) -> &'static str {
    use canvas_core::yaml::Value as Y;
    match v {
        Y::Nil => "NilClass",
        Y::Bool(true) => "TrueClass",
        Y::Bool(false) => "FalseClass",
        Y::Int(_) => "Integer",
        Y::Float(_) => "Float",
        Y::BigDecimal(_) => "BigDecimal",
        Y::Str(_) | Y::Binary(_) => "String",
        Y::Symbol(_) => "Symbol",
        Y::Date(_) => "Date",
        Y::Time(_) => "Time",
        Y::DateTime(_) => "DateTime",
        Y::Array(_) => "Array",
        Y::Hash(_) => "Hash",
        Y::HashWithIndifferentAccess(_) => "ActiveSupport::HashWithIndifferentAccess",
        Y::Object { .. } => "Object",
    }
}

pub(super) fn user_text_editor_pref(shell: &Shell) -> Option<String> {
    let raw = shell.user.preferences.as_deref()?;
    let doc = canvas_core::yaml::decode(raw).ok()?;
    doc.get("text_editor_preference")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

async fn build_new_course_page(
    req: &Req,
    shell: &Shell,
    fenv: &Env<'_>,
    course: &CourseRow,
    wiki: &WikiRow,
    raw_id: &str,
    me: UserId,
    now: chrono::NaiveDateTime,
) -> Result<(WikiPageRow, canvas_policy::facts::Facts), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let cid = course.id;
    let wid = wiki.id;
    let (title, url) = match req.params.get("titleize") {
        Some(t) if !t.is_empty() && !value_to_bool(t) => {
            let decoded = cgi_unescape(raw_id)?;
            let slug = crate::stringex::url_for(&decoded);
            (decoded, slug)
        }
        _ => {
            let t = crate::inflector::titleize(raw_id);
            let u = crate::stringex::url_for(&t);
            (t, u)
        }
    };
    let mut facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, course, wid, &[]).await?;
    let can_publish = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = Policy::new(&facts, fl, now);
            p.grants(p.wiki(wid), Some(me), "publish_page")
        })
        .await?;
    let is_front_page = wiki.get_front_page_url().is_some_and(|fu| fu == url);
    let workflow_state = if is_front_page || !can_publish {
        "active"
    } else {
        "unpublished"
    }
    .to_string();
    let body = if is_front_page {
        Some(crate::i18n::t(
            &shell.locale,
            "application.wiki_front_page_default_content_course",
            "Welcome to your new course wiki!",
            &[],
        ))
    } else {
        None
    };
    let editing_roles = course
        .default_wiki_editing_roles
        .clone()
        .unwrap_or_else(|| "teachers".to_string());
    let pg = temporary_course_page(cid, course.root_account_id, wid, title, url, editing_roles, workflow_state, body, now);
    add_temporary_page_facts(&mut facts, &pg);
    Ok((pg, facts))
}

/// WikiPage.temp_record is never inserted. The synthetic id lets the
/// normal page policy evaluate the temporary page too.
pub(crate) fn add_temporary_page_facts(facts: &mut canvas_policy::facts::Facts, pg: &WikiPageRow) {
    facts.wiki.wiki_pages.insert(
        0,
        canvas_policy::wiki_page::WikiPage {
            id: 0,
            wiki_id: pg.wiki_id,
            context: canvas_policy::wiki_page::WikiContext::Course(CourseId(pg.context_id)),
            workflow_state: pg.workflow_state.clone(),
            editing_roles: pg.editing_roles.clone(),
            unlock_at: None,
            lock_at: None,
            assignment_id: None,
            could_be_locked: false,
            only_visible_to_overrides: false,
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn temporary_course_page(
    cid: i64, root_id: i64, wid: i64, title: String, url: String,
    editing_roles: String, workflow_state: String, body: Option<String>, now: chrono::NaiveDateTime,
) -> WikiPageRow {
    WikiPageRow {
        id: 0,
        wiki_id: wid,
        title: Some(title),
        body,
        workflow_state,
        user_id: None,
        created_at: now,
        updated_at: now,
        url: Some(url),
        protected_editing: Some(false),
        editing_roles: Some(editing_roles),
        revised_at: None,
        could_be_locked: Some(false),
        cloned_item_id: None,
        migration_id: None,
        assignment_id: None,
        old_assignment_id: None,
        todo_date: None,
        context_id: cid,
        context_type: "Course".to_string(),
        root_account_id: Some(root_id),
        publish_at: None,
        current_lookup_id: None,
        unlock_at: None,
        lock_at: None,
        only_visible_to_overrides: false,
    }
}

async fn determine_editor_feature(
    fenv: &Env<'_>,
    course: &CourseRow,
) -> Result<EditorFeature, Fallback> {
    let bce_acct = flag_on(fenv, ContextRef::Account(course.account_id), "block_content_editor").await?;
    let bce = bce_acct && flag_on(fenv, ContextRef::Course(course.id), "block_content_editor_eap").await?;
    if bce {
        return Ok(EditorFeature::BlockContentEditor);
    }
    let be = flag_on(fenv, ContextRef::Account(course.account_id), "block_editor").await?;
    if be {
        return Ok(EditorFeature::BlockEditor);
    }
    Ok(EditorFeature::None)
}

async fn load_course_wiki_facts(
    pool: &canvas_db::PgPool,
    me: Option<UserId>,
    site_admin: i64,
    domain_root: i64,
    course: &CourseRow,
    wiki_id: i64,
    page_ids: &[i64],
) -> Result<canvas_policy::facts::Facts, Fallback> {
    let scope = WikiScope {
        users: me.into_iter().collect(),
        accounts: vec![
            AccountId(site_admin),
            AccountId(domain_root),
            AccountId(course.account_id),
            AccountId(course.root_account_id),
        ],
        courses: vec![CourseId(course.id)],
        wikis: vec![wiki_id],
        wiki_pages: page_ids.to_vec(),
        ..Default::default()
    };
    Ok(load_wiki(pool, &scope).await?)
}

type RightsVec = Vec<(&'static str, bool)>;

pub(super) async fn eval_wiki_and_page_rights(
    req: &Req,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    wiki_id: i64,
    page_id: Option<i64>,
    me: UserId,
    now: chrono::NaiveDateTime,
) -> Result<(RightsVec, Option<RightsVec>, bool), Fallback> {
    eval_wiki_and_page_rights_for(req, fenv, facts, wiki_id, page_id, Some(me), now).await
}

/// [`eval_wiki_and_page_rights`] for a user or nobody (a logged-out request).
async fn eval_wiki_and_page_rights_for(
    req: &Req,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    wiki_id: i64,
    page_id: Option<i64>,
    me: Option<UserId>,
    now: chrono::NaiveDateTime,
) -> Result<(RightsVec, Option<RightsVec>, bool), Fallback> {
    let res = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = Policy::new(facts, fl, now);
            let w = p.wiki(wiki_id);
            let wr: RightsVec = WIKI_POLICY_RIGHTS
                .iter()
                .map(|&r| (r, p.grants(w, me, r)))
                .collect();
            let can_read_wiki = wr.iter().any(|&(k, v)| k == "read" && v);
            let pr = page_id.map(|pid| {
                let wp = p.wiki_page(pid);
                PAGE_POLICY_RIGHTS
                    .iter()
                    .map(|&r| (r, p.grants(wp, me, r)))
                    .collect()
            });
            (wr, pr, can_read_wiki)
        })
        .await?;
    Ok(res)
}

/// `locked_for?(user, check_policies: true, deep_check_if_needed: true)` for a user or
/// nobody. Where the facts can't decide, the module progressions are evaluated as Rails
/// does and the `lock_at` check follows.
pub(super) async fn eval_page_lock_deep_for(
    req: &Req,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    page_id: i64,
    me: Option<UserId>,
    now: chrono::NaiveDateTime,
) -> Result<WikiPageLockInfo, Fallback> {
    let Some(wp) = facts.wiki.wiki_pages.get(&page_id).filter(|_| page_id != 0) else {
        return Ok(WikiPageLockInfo::Unlocked);
    };
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let outcome = flags.settle(fenv, |fl| Policy::new(facts, fl, now).wiki_page_lock_info(wp, me, true, true)).await?;
    // (nobody is locked out before any evaluation, so only a user gets here)
    let (WikiPageLockInfo::NeedsEvaluation, Some(uid)) = (&outcome, me) else {
        return Ok(outcome);
    };
    let lf = &facts.wiki.module_locks;
    if let Some(module) = crate::routes::modules::progression::item_locked_deep(&req.ctx, lf, "WikiPage", page_id, uid.0).await? {
        return Ok(WikiPageLockInfo::Module { asset_string: format!("wiki_page_{page_id}"), module });
    }
    Ok(flags.settle(fenv, |fl| Policy::new(facts, fl, now).wiki_page_lock_after_modules(wp, me)).await?)
}

/// CoursesController#show sets the same wiki ENV as a page view, without
/// marking the page as read for module completion.
pub(crate) async fn course_home_wiki_json(
    req: &Req,
    shell: &Shell,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    wiki: &WikiRow,
    pg: &WikiPageRow,
    perm_links: bool,
) -> Result<(Value, String), Fallback> {
    let course = db::find_course(req.ctx.app.db.default_pool(), pg.context_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let editor = determine_editor_feature(fenv, &course).await?;
    wiki_env_json(req, shell, fenv, facts, &course, wiki, pg, perm_links, editor, false).await
}

#[allow(clippy::too_many_arguments)]
async fn build_html_wiki_page_json(
    req: &Req,
    shell: &Shell,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    course: &CourseRow,
    wiki: &WikiRow,
    pg: &WikiPageRow,
    perm_links: bool,
    editor_feature: EditorFeature,
    _is_student: bool,
) -> Result<(Value, String), Fallback> {
    wiki_env_json(req, shell, fenv, facts, course, wiki, pg, perm_links, editor_feature, true).await
}

#[allow(clippy::too_many_arguments)]
async fn wiki_env_json(
    req: &Req,
    shell: &Shell,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    course: &CourseRow,
    wiki: &WikiRow,
    pg: &WikiPageRow,
    perm_links: bool,
    editor_feature: EditorFeature,
    record_read: bool,
) -> Result<(Value, String), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = (!shell.anonymous).then_some(UserId(shell.user.id));
    let deep_lock = eval_page_lock_deep_for(req, fenv, facts, pg.id, me, now).await?;
    let page_is_locked = deep_lock != WikiPageLockInfo::Unlocked;
    // `context_module_action(nil, ...)` does nothing
    if record_read && pg.id != 0 && !page_is_locked && me.is_some() {
        crate::routes::discussions::module_action::context_module_action(
            &req.ctx,
            course.id,
            shell.user.id,
            &[("WikiPage", pg.id)],
            crate::routes::discussions::module_action::ModuleAction::Read,
        )
        .await?;
    }
    let lookup_slug = if perm_links && pg.id != 0 {
        if let Some(lid) = pg.current_lookup_id {
            db::lookup_slugs(pool, &[lid]).await?.pop().map(|(_, s)| s)
        } else {
            None
        }
    } else {
        None
    };
    let effective_url = if perm_links {
        lookup_slug.clone().or_else(|| pg.url.clone()).unwrap_or_default()
    } else {
        pg.url.clone().unwrap_or_default()
    };
    let block_editor = if editor_feature != EditorFeature::None && pg.id != 0 {
        db::find_block_editors(pool, &[pg.id]).await?.into_iter().next()
    } else {
        None
    };
    let user_ids: Vec<i64> = pg.user_id.into_iter().collect();
    let need = Need {
        course: Some(course.id),
        users: user_ids,
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, shell.root.id).await?;
    let has_brand_overrides = db::account_has_brand_config(pool, course.root_account_id).await?;
    let rewritten_body = if !page_is_locked && !(editor_feature != EditorFeature::None && block_editor.is_some()) {
        Some(
            super::json::resolve_page_body(
                &crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false },
                "Course",
                course.id,
                pg.id,
                me.map(|u| u.0),
                has_brand_overrides,
                pg.body.as_deref(),
            )
            .await?,
        )
    } else {
        None
    };
    let can_edit_page = if pg.id != 0 {
        PolicyFlags::new(&req.ctx.app.flags)
            .settle(fenv, |fl| {
                let p = Policy::new(facts, fl, now);
                let wp = p.wiki_page(pg.id);
                p.grants(wp, me, "update") || p.grants(wp, me, "update_content")
            })
            .await?
    } else {
        false
    };
    let master_course_data = if can_edit_page {
        wiki_page_master_course_api_data(pool, course.id, pg, false)
            .await?
            .filter(|m| !m.is_empty())
    } else {
        None
    };
    let opts = PageJsonOpts {
        include_body: true,
        block_editor_flag: editor_feature == EditorFeature::BlockEditor,
        block_content_editor_enabled: editor_feature == EditorFeature::BlockContentEditor,
        permanent_page_links: perm_links,
        has_brand_overrides,

        deep_lock: Some(deep_lock),
        rewritten_body,
        master_course_data,
    };
    let cdn_origin = req.cdn_host.as_deref().map(|h| format!("{}://{h}", req.scheme));
    let ctx_wrap = PageContext::Course(course.clone());
    let zone = shell.zone()?;
    let mut page_json = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
            let p = Policy::new(facts, fl, now);
            build_wiki_page_json_raw(
                me.map(|u| u.0),
                shell.root.id,
                &shell.base_url,
                cdn_origin.as_deref(),
                &ctx_wrap,
                wiki,
                pg,
                lookup_slug.as_deref(),
                block_editor.as_ref(),
                &p,
                &rows,
                opts.clone(),
            )
        }))
        .await??;
    if let Some(aid) = pg.assignment_id {
        let asg_json =
            super::assignment_json::page_assignments_json_for_req(req, shell, course, &[aid])
                .await?;
        if let (Some(obj), Some(a)) = (page_json.as_object_mut(), asg_json.get(&aid)) {
            obj.insert("assignment".into(), a.clone());
        }
    }
    if course.horizon_course && flag_on(fenv, ContextRef::Account(course.account_id), "horizon_course_setting").await? {
        super::api_handlers::insert_estimated_duration(pool, &ctx_wrap, &mut page_json, pg.id).await?;
        if let Some(duration) = page_json.get_mut("estimated_duration").and_then(Value::as_object_mut) {
            crate::page::env_helpers::localize_times(duration, &["created_at", "updated_at"], &zone);
        }
    }
    Ok((page_json, effective_url))
}

fn can_manage_tags(ctx: &CourseShell) -> bool {
    ctx.can("manage_tags_add") || ctx.can("manage_tags_manage") || ctx.can("manage_tags_delete")
}

fn pages_crumb_for(locale: &str, ctx: &CourseShell, course_id: i64) -> Crumb {
    let label = crate::i18n::t(locale, "crumbs.wiki_pages", "Pages", &[]);
    if ctx.can("read") {
        Crumb::link(label, format!("/courses/{course_id}/pages"))
    } else {
        Crumb::text(label)
    }
}

pub(super) fn join_title(a: &str, b: &str) -> String {
    match (a.trim().is_empty(), b.trim().is_empty()) {
        (true, true) => String::new(),
        (true, false) => b.to_string(),
        (false, true) => a.to_string(),
        (false, false) => format!("{a}: {b}"),
    }
}

// ============================================================================
// PageCommentsController (`POST .../comments`, `DELETE .../comments/:id`)
// ============================================================================

pub(crate) async fn page_comment_create(
    State(app): State<AppState>,
    Path((ep_id, entry_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    api::serve_json(app, req, move |call| {
        page_comment_create_inner(call, ep_id, entry_id, accept, headers)
    })
    .await
}

async fn page_comment_create_inner(
    call: Call,
    raw_ep: String,
    raw_entry: String,
    accept: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    // `require_user` runs before the action's finds
    if !call.ctx.login.as_ref().is_some_and(|l| l.pseudonym.is_some()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let ep_id = parse_id(&raw_ep)?;
    let entry_id = parse_id(&raw_entry)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ep) = db::find_active_eportfolio(pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(entry) = db::find_eportfolio_entry(pool, ep.id, entry_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    // EportfolioEntry#set_policy: `given { |user| user && allow_comments } can :comment`
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if me.is_none() || !entry.allow_comments.unwrap_or(false) {
        // no `@context`: the 401 page has none either
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            no_context: true,
            ..crate::page::error_pages::ErrorAt::default()
        }));
    }
    if !call.params.has("page_comment") {
        // `params.require(:page_comment)`
        return Err(Fallback::PARAMETER_MISSING);
    }
    let wants_json = accept.contains("application/json") && !accept.contains("text/html");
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
    let message = call.params.get("page_comment[message]");
    if message.is_some_and(|m| m.chars().count() > 65535) {
        if wants_json {
            let mut res = call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": {
                        "message": [{
                            "attribute": "message",
                            "message": "is too long (maximum is 65,535 characters)",
                            "type": "too_long"
                        }]
                    }
                }),
            );
            set_no_store(&mut res);
            return Ok(res);
        }
        use crate::routes::auth::session_cookie::SessionHash;
        let key = &call.ctx.app.cookie_key;
        let ts = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers(key, &headers, ts);
        sess.flash_keep_set("error", "Comment creation failed");
        let cookie = sess.to_set_cookie(key, ts);
        let mut res = crate::routes::modules::redirect_302(&loc, true)?;
        res.headers_mut().append(header::SET_COOKIE, cookie);
        set_no_store(&mut res);
        return Ok(res);
    }
    let now = call.ctx.clock.now_naive();
    let comment = db::insert_page_comment(pool, entry.id, me, message, now).await?;

    if wants_json {
        let mut res = call.json(page_comment_json(&comment));
        set_no_store(&mut res);
        return Ok(res);
    }
    // HTML redirect matching PageCommentsController#create
    let mut res = crate::redirect::found(&loc);
    set_no_store(&mut res);
    Ok(res)
}

pub(crate) async fn page_comment_destroy(
    State(app): State<AppState>,
    Path((ep_id, entry_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr_request(&req);
    let strict_json = is_strict_json_request(&req);
    api::serve_json(app, req, move |call| {
        page_comment_destroy_inner(call, ep_id, entry_id, id, xhr, strict_json)
    })
    .await
}

/// `request.xhr?`, which skips `cache_buster`.
fn is_xhr_request(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

/// Pure JSON request (`*.json` or `Accept` with `application/json` and neither
/// `text/html` nor `*/*`), where Rails `authorized_action` renders 403 JSON
/// instead of an HTML 401 page.
fn is_strict_json_request(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json") && !a.contains("text/html") && !a.contains("*/*"))
}

/// `POST` with `_method=delete` (`Rack::MethodOverride`).
pub(crate) async fn page_comment_destroy_override(
    State(app): State<AppState>,
    Path((ep_id, entry_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr_request(&req);
    let strict_json = is_strict_json_request(&req);
    api::serve_json(app, req, move |call| async move {
        if !call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("delete")) {
            return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
        }
        page_comment_destroy_inner(call, ep_id, entry_id, id, xhr, strict_json).await
    })
    .await
}

async fn page_comment_destroy_inner(
    call: Call,
    raw_ep: String,
    raw_entry: String,
    raw_id: String,
    xhr: bool,
    strict_json: bool,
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
        if !strict_json {
            // no `@context`: the 401 page has none either
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                no_context: true,
                ..crate::page::error_pages::ErrorAt::default()
            }));
        }
        let mut res = call.error(ApiError::Unauthorized);
        if !xhr {
            set_no_store(&mut res);
        }
        return Ok(res);
    }
    db::delete_page_comment(pool, comment.id).await?;
    let mut res = call.json(page_comment_json(&comment));
    if !xhr {
        set_no_store(&mut res);
    }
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

/// `Canvas::LockExplanation#lock_explanation` adds `js_bundle :prerequisites_lookup`
/// whenever a page is locked by a non-unpublished context module.
pub(super) fn needs_prerequisites_lookup(page_json: &Value) -> bool {
    page_json
        .get("lock_info")
        .and_then(|l| l.get("context_module"))
        .and_then(|cm| cm.get("workflow_state"))
        .and_then(|s| s.as_str())
        .is_some_and(|s| s != "unpublished")
}

fn parse_id(raw: &str) -> Result<i64, Fallback> {
    api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)
}

/// MarkDonePresenter finds an explicit ContentTag before checking whether
/// the viewer can mark it done, even for groups and logged-out viewers.
pub(super) async fn module_item_exists(req: &Req) -> Result<bool, Fallback> {
    let Some(item) = req.params.get("module_item_id").map(api::paginate::ruby_to_i).filter(|v| *v != 0) else {
        return Ok(true);
    };
    Ok(canvas_db::lti_rows::find_content_tag(req.ctx.app.db.default_pool(), item).await?.is_some())
}
