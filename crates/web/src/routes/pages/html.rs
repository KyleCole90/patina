//! HTML routes (`WikiPagesController`: `index`, `show`, `front_page`, `edit`,
//! `revisions`, `show_redirect`) and `PageCommentsController` (`create`, `destroy`).

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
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
use super::{PageContext, find_wiki_page, iso8601, titleize_ascii, url_for_title, value_to_bool};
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

async fn show_redirect_inner(
    req: Req,
    raw_course: String,
    raw_id: String,
) -> Result<Response, Fallback> {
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
    let perm_links = flag_on(&fenv, ContextRef::Account(site_admin), "permanent_page_links").await?;
    let slug = match find_wiki_page(pool, wiki_id, &raw_id, perm_links).await? {
        Some(pg) => resolve_effective_url(pool, &pg, perm_links)
            .await?
            .filter(|s| !s.is_empty())
            .unwrap_or(raw_id),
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
    let mut res = crate::redirect::found(&loc);
    *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
    Ok(res)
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
    let wiki = ensure_course_wiki(pool, &course, req.ctx.clock.now_naive()).await?;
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
            return Err(Fallback("front_page not authorized"));
        }
        if !super::is_pages_tab_enabled(&PageContext::Course(course.clone()), rad)? {
            return Err(Fallback("pages tab disabled"));
        }
        let loc = format!("{}/courses/{}/pages", req.base_url(), course.id);
        return Ok(crate::redirect::found(&loc));
    };

    // Front page exists: render wiki_pages/show HTML
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    if !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
        return Err(Fallback("wiki_pages#front_page da unauthorized"));
    }
    guard_show_flags(&fenv, &shell, &course, false).await?;

    let me = UserId(shell.user.id);
    let facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wiki.id, &[pg.id]).await?;
    let now = req.ctx.clock.now_naive();
    let (wiki_rights, page_rights, can_read_wiki) = eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, Some(pg.id), me, now).await?;
    if !can_read_wiki || !ctx.tab_enabled(page::nav::TAB_PAGES) {
        return Err(Fallback("front_page not authorized or tab disabled"));
    }

    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback("course env row"))?;
    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let sections = pedb::active_course_sections(pool, cid).await?;
    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    if editor_feature == EditorFeature::BlockEditor {
        return Err(Fallback("block_editor feature flag"));
    }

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
            text_editor_preference: None,
            permanent_page_links: perm_links,
            ai_alt_text_enabled: false,
        },
        |r| ctx.try_can(r),
    )
    .await?;

    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(page::nav::TAB_PAGES))
        .then(|| format!("/courses/{cid}/student_view/1"));
    let pages_crumb = pages_crumb_for(&ctx, cid);
    let title = join_title(pg.title.as_deref().unwrap_or(""), course.name.as_deref().unwrap_or(""));
    let mut js_bundles = Vec::new();
    if needs_prereq_js {
        js_bundles.push("prerequisites_lookup");
    }
    js_bundles.push("wiki_page_show");
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles,
        css_bundles: vec!["wiki_page"],
        env,
        crumbs: vec![pages_crumb],
        active_tab: Some("pages"),
        content: "<div id=\"wiki_page_show\"></div>\n<div id=\"module_navigation_target\"></div>".into(),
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
    req: Req,
    raw_course: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = parse_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    let opts = LoadOpts { any_root: true, horizon: true, ..LoadOpts::default() };
    let ctx = CourseShell::load_opts(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS, opts).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.locale.is_some() {
        return Err(Fallback("course locale"));
    }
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
    if editor_feature == EditorFeature::BlockEditor {
        return Err(Fallback("block_editor feature flag"));
    }
    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback("course env row"))?;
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
            text_editor_preference: None,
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
    let pages_crumb = pages_crumb_for(&ctx, cid);
    let title = join_title(course.name.as_deref().unwrap_or(""), "Pages");
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["wiki_page_index"],
        css_bundles: vec!["wiki_page", "tinymce"],
        env,
        crumbs: vec![pages_crumb],
        active_tab: Some("pages"),
        content: String::new(),
        padless: true,
        student_view_button,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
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
    req: Req,
    raw_course: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    if raw_id == "new" {
        return Err(Fallback("wiki_pages#new"));
    }
    let cid = parse_id(&raw_course)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(mut course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.workflow_state == "deleted" || course.horizon_course || course.homeroom_course {
        return Err(Fallback("course state or horizon/homeroom"));
    }
    if course.locale.is_some() {
        return Err(Fallback("course locale"));
    }
    let now = req.ctx.clock.now_naive();
    let wiki = ensure_course_wiki(pool, &course, now).await?;
    let wid = wiki.id;
    course.wiki_id = Some(wid);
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
    let perm_links = flag_on(&fenv, ContextRef::Account(site_admin), "permanent_page_links").await?;
    let Some(pg) = find_wiki_page(pool, wid, &raw_id, perm_links).await? else {
        return handle_missing_page_redirect(&req, &headers, &course, &wiki, &raw_id, now).await;
    };
    let canonical = resolve_effective_url(pool, &pg, perm_links)
        .await?
        .unwrap_or_default();

    // Non-canonical URL redirect (e.g. /courses/:id/pages/:numeric_id -> /courses/:id/pages/:url)
    if raw_id != canonical && !canonical.is_empty() {
        let has_da = pg.only_visible_to_overrides
            || pg.assignment_id.is_some()
            || db::page_has_active_overrides(pool, pg.id).await?;
        if !has_da {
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
        }
        return Err(Fallback("wiki_pages#show non-canonical fallback"));
    }

    // Canonical HTML render
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let is_student = ctx.can("participate_as_student");
    guard_show_flags(&fenv, &shell, &course, is_student).await?;

    let me = UserId(shell.user.id);
    let facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wid, &[pg.id]).await?;
    let (wiki_rights, page_rights, _) = eval_wiki_and_page_rights(&req, &fenv, &facts, wid, Some(pg.id), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let can_read_page = page_rights.iter().any(|&(k, v)| k == "read" && v);
    if !can_read_page {
        return Err(Fallback("wiki_pages#show not authorized"));
    }
    if !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
        let loc = format!("{}/courses/{cid}/pages", shell.base_url);
        return redirect_with_flash(
            &req,
            &headers,
            &loc,
            "error",
            "You do not have access to the requested resource.",
        );
    }

    let page_is_locked = eval_page_locked_deep(&req, &fenv, &facts, pg.id, me, now).await?;

    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    if editor_feature == EditorFeature::BlockEditor {
        return Err(Fallback("block_editor feature flag"));
    }
    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback("course env row"))?;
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
            text_editor_preference: None,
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
    let content = format!(
        "{mark_done}<div id=\"wiki_page_show\"></div>\n<div id=\"module_navigation_target\"></div>"
    );

    let student_view_button = ctx
        .can("use_student_view")
        .then(|| format!("/courses/{cid}/student_view/1"));
    let pages_crumb = pages_crumb_for(&ctx, cid);
    let page_title = pg.title.as_deref().unwrap_or("");
    let title = join_title(page_title, course.name.as_deref().unwrap_or(""));
    let mut js_bundles = Vec::new();
    if needs_prereq_js {
        js_bundles.push("prerequisites_lookup");
    }
    js_bundles.push("wiki_page_show");
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles,
        css_bundles: vec!["wiki_page"],
        env,
        crumbs: vec![pages_crumb, Crumb::text(page_title)],
        active_tab: Some("pages"),
        content,
        padless: true,
        student_view_button,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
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
    req: Req,
    raw_course: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = parse_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(mut course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.locale.is_some() {
        return Err(Fallback("course locale"));
    }
    let bp_status = pedb::course_blueprint_status(pool, cid).await?;
    let now = req.ctx.clock.now_naive();
    let wiki = ensure_course_wiki(pool, &course, now).await?;
    let wid = wiki.id;
    course.wiki_id = Some(wid);
    let fenv = flag_env(&req, &shell);
    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let me = UserId(shell.user.id);

    let (pg, facts) = match find_wiki_page(pool, wid, &raw_id, perm_links).await? {
        Some(pg) => {
            guard_course_root_csp(&fenv, &shell, &course).await?;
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
                    let decoded = percent_decode_str(&raw_id);
                    let slug = url_for_title(&decoded)
                        .ok_or(Fallback("wiki_pages#edit non-ascii titleize=0"))?;
                    (decoded, slug)
                }
                _ => {
                    let t = titleize_for_url(&raw_id)
                        .ok_or(Fallback("wiki_pages#edit complex titleize"))?;
                    (t, raw_id.clone())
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
                Some("Welcome to your new course wiki!".to_string())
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
        // Rails redirects with flash[:warning] or renders 401
        return Err(Fallback("wiki_pages#edit not authorized"));
    }
    if pg.id != 0 && !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
        let loc = format!("{}/courses/{cid}/pages", shell.base_url);
        return redirect_with_flash(
            &req,
            &headers,
            &loc,
            "error",
            "You do not have access to the requested resource.",
        );
    }

    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    if editor_feature == EditorFeature::BlockEditor {
        return Err(Fallback("block_editor feature flag"));
    }
    let course_env = pedb::course_env(pool, cid).await?.ok_or(Fallback("course env row"))?;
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
            text_editor_preference: None,
            permanent_page_links: perm_links,
            ai_alt_text_enabled: false,
        },
        |r| ctx.try_can(r),
    )
    .await?;

    let pages_crumb = pages_crumb_for(&ctx, cid);
    let page_title = pg.title.as_deref().unwrap_or("");
    let title = join_title(page_title, course.name.as_deref().unwrap_or(""));
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["wiki_page_edit"],
        css_bundles: vec!["wiki_page", "tinymce"],
        env,
        crumbs: vec![pages_crumb, Crumb::text(page_title)],
        active_tab: Some("pages"),
        content: String::new(),
        padless: true,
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
    req: Req,
    raw_course: String,
    raw_page: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = parse_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.locale.is_some() {
        return Err(Fallback("course locale"));
    }
    let Some(wid) = course.wiki_id else {
        return Err(Fallback("wiki_pages#revisions missing wiki"));
    };
    let wiki = db::find_wiki(pool, wid).await?.ok_or(Fallback("wiki row"))?;
    let fenv = flag_env(&req, &shell);
    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let Some(pg) = find_wiki_page(pool, wid, &raw_page, perm_links).await? else {
        return Err(Fallback("wiki_pages#revisions page not found"));
    };
    guard_course_root_csp(&fenv, &shell, &course).await?;

    let me = UserId(shell.user.id);
    let facts = load_course_wiki_facts(pool, Some(me), shell.site_admin, shell.root.id, &course, wid, &[pg.id]).await?;
    let now = req.ctx.clock.now_naive();
    let (wiki_rights, page_rights, _) = eval_wiki_and_page_rights(&req, &fenv, &facts, wid, Some(pg.id), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let can_rev = page_rights.iter().any(|&(k, v)| k == "read_revisions" && v);
    if !can_rev {
        return Err(Fallback("wiki_pages#revisions not authorized"));
    }
    if !check_page_da_visible(pool, &ctx, cid, shell.user.id, &pg).await? {
        let loc = format!("{}/courses/{cid}/pages", shell.base_url);
        return redirect_with_flash(
            &req,
            &headers,
            &loc,
            "error",
            "You do not have access to the requested resource.",
        );
    }

    let editor_feature = determine_editor_feature(&fenv, &course).await?;
    if editor_feature == EditorFeature::BlockEditor {
        return Err(Fallback("block_editor feature flag"));
    }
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
    let latest_revision = pedb::wiki_page_max_version(pool, pg.id).await?;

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

    let pages_crumb = pages_crumb_for(&ctx, cid);
    let page_title = pg.title.as_deref().unwrap_or("");
    let page_url = format!(
        "{}/courses/{cid}/pages/{}",
        shell.base_url,
        escape_url_segment(&effective_url)
    );
    let title = format!(
        "{} revisions: {}",
        page_title,
        course.name.as_deref().unwrap_or("")
    );
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["wiki_page_revisions"],
        css_bundles: vec![],
        env,
        crumbs: vec![
            pages_crumb,
            Crumb::link(page_title, page_url),
            Crumb::text("Revisions"),
        ],
        active_tab: Some("pages"),
        content: "<div id=\"wiki_page_revisions\" class=\"clearfix\">\n</div>".into(),
        padless: true,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

pub(crate) async fn group_html_fallback(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, move |_req| async {
        Err(Fallback("group page shell not ported"))
    })
    .await
}

// ============================================================================
// Shared HTML helpers for WikiPagesController
// ============================================================================

fn flag_env<'a>(req: &'a Req, shell: &Shell) -> Env<'a> {
    Env {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

async fn flag_on(fenv: &Env<'_>, target: ContextRef, name: &str) -> Result<bool, Fallback> {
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

async fn resolve_effective_url(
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

fn redirect_with_flash(
    req: &Req,
    headers: &header::HeaderMap,
    loc: &str,
    flash_key: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    if !req.ctx.app.test_mode {
        return Err(Fallback("wiki_pages flash redirect outside test mode"));
    }
    let Some(key) = req.ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("wiki_pages flash redirect without cookie key"));
    };
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let val = SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![(flash_key, val)])),
        ]),
    );
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(loc, true)?;
    res.headers_mut().append(header::SET_COOKIE, cookie);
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
    if raw_id.is_empty()
        || !raw_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(Fallback("wiki_pages#show non-existent complex slug"));
    }
    let shell = Shell::load(req).await?;
    let cid = course.id;
    let wid = wiki.id;
    let ctx = CourseShell::load_any_root(req, &shell, cid, WIKI_HTML_EXTRA_RIGHTS).await?;
    let _ = ctx;
    let pool = req.ctx.app.db.default_pool();
    let fenv = flag_env(req, &shell);
    let me = UserId(shell.user.id);

    let (title, url) = match req.params.get("titleize") {
        Some(t) if !t.is_empty() && !value_to_bool(t) => {
            let decoded = percent_decode_str(raw_id);
            let slug = url_for_title(&decoded)
                .ok_or(Fallback("wiki_pages#show non-ascii titleize=0"))?;
            (decoded, slug)
        }
        _ => {
            let t = titleize_for_url(raw_id)
                .ok_or(Fallback("wiki_pages#show complex titleize"))?;
            (t, raw_id.to_string())
        }
    };

    let mut facts = load_course_wiki_facts(
        pool,
        Some(me),
        shell.site_admin,
        shell.root.id,
        course,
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
            workflow_state,
            editing_roles: Some(editing_roles),
            unlock_at: None,
            lock_at: None,
            assignment_id: None,
            could_be_locked: false,
            only_visible_to_overrides: false,
        },
    );
    let (_, page_rights, _) =
        eval_wiki_and_page_rights(req, &fenv, &facts, wid, Some(0), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let can_edit = page_rights
        .iter()
        .any(|&(k, v)| (k == "update" || k == "update_content") && v);

    let existing_deleted = db::find_page_by_urls(pool, wid, &[url.clone()], true)
        .await?
        .is_some_and(|p| p.workflow_state == "deleted");

    if can_edit {
        let msg = format!(
            "The page \"{title}\" does not exist, but you can create it below"
        );
        let mut loc = format!("{}/courses/{cid}/pages/{raw_id}/edit", shell.base_url);
        if let Some(t) = req.params.get("titleize") {
            loc.push_str(&format!("?titleize={}", api::params::cgi_escape(t)));
        }
        redirect_with_flash(req, headers, &loc, "info", &msg)
    } else {
        let msg = if existing_deleted {
            format!("The page \"{title}\" has been deleted.")
        } else {
            format!("The page \"{title}\" does not exist.")
        };
        let loc = format!("{}/courses/{cid}/pages", shell.base_url);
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

/// ActiveSupport `String#titleize` for simple ASCII URL slugs (including `"Page1"`).
fn titleize_for_url(s: &str) -> Option<String> {
    if let Some(t) = titleize_ascii(s) {
        return Some(t);
    }
    let bytes = s.as_bytes();
    if !bytes.is_empty()
        && bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return Some(s.to_string());
    }
    None
}

fn percent_decode_str(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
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
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `lib/api/v1/wiki_page.rb:94` runs `wiki_page.context_module_action(user, context, :read)`
/// whenever `wiki_page_json(..., include_body: true)` runs. For students viewing a page with
/// a `must_view` module completion requirement, hand off to Rails so it updates
/// `ContextModuleProgression` and enqueues module re-evaluation.
async fn guard_context_module_read_action(
    pool: &canvas_db::PgPool,
    course_id: i64,
    page_id: i64,
    is_student: bool,
) -> Result<(), Fallback> {
    if !is_student {
        return Ok(());
    }
    let items = pedb::find_mark_done_items_for_asset(pool, course_id, "WikiPage", page_id, true).await?;
    for item in items {
        if completion_requirement_is_must_view(
            item.completion_requirements.as_deref(),
            item.content_tag_id,
        )? {
            return Err(Fallback("context_module_action must_view"));
        }
    }
    Ok(())
}

fn completion_requirement_is_must_view(
    yaml_str: Option<&str>,
    item_id: i64,
) -> Result<bool, Fallback> {
    let Some(raw) = yaml_str.filter(|s| !s.trim().is_empty()) else {
        return Ok(false);
    };
    let doc = canvas_core::yaml::decode(raw).map_err(|_| Fallback("completion_requirements yaml"))?;
    let canvas_core::yaml::Value::Array(entries) = doc else {
        return Err(Fallback("completion_requirements yaml"));
    };
    for entry in entries {
        let id = entry.get("id").and_then(|v| match v {
            canvas_core::yaml::Value::Int(i) => Some(*i),
            canvas_core::yaml::Value::Str(s) => s.parse::<i64>().ok(),
            _ => None,
        });
        let kind = entry.get("type").and_then(|v| match v {
            canvas_core::yaml::Value::Str(s) => Some(s.as_str()),
            _ => None,
        });
        if id == Some(item_id) && kind == Some("must_view") {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn guard_course_root_csp(
    fenv: &Env<'_>,
    shell: &Shell,
    course: &CourseRow,
) -> Result<(), Fallback> {
    if course.root_account_id != shell.root.id
        && flag_on(fenv, ContextRef::Account(course.root_account_id), "javascript_csp").await?
    {
        return Err(Fallback("javascript_csp on course root account"));
    }
    Ok(())
}

async fn guard_show_flags(
    fenv: &Env<'_>,
    shell: &Shell,
    course: &CourseRow,
    is_student: bool,
) -> Result<(), Fallback> {
    guard_course_root_csp(fenv, shell, course).await?;
    if flag_on(fenv, ContextRef::Account(course.root_account_id), "outcome_alignment_non_scoring_content").await? {
        return Err(Fallback("outcome_alignment_non_scoring_content"));
    }
    if flag_on(fenv, ContextRef::Account(course.root_account_id), "immersive_reader_wiki_pages").await?
        || flag_on(fenv, ContextRef::User(shell.user.id), "user_immersive_reader_wiki_pages").await?
    {
        return Err(Fallback("immersive_reader_wiki_pages"));
    }
    if is_student {
        if flag_on(fenv, ContextRef::Course(course.id), "study_assist").await?
            || flag_on(fenv, ContextRef::Account(course.account_id), "notebook").await?
        {
            return Err(Fallback("study_assist or notebook"));
        }
    }
    Ok(())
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

async fn eval_wiki_and_page_rights(
    req: &Req,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    wiki_id: i64,
    page_id: Option<i64>,
    me: UserId,
    now: chrono::NaiveDateTime,
) -> Result<(RightsVec, Option<RightsVec>, bool), Fallback> {
    let res = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = Policy::new(facts, fl, now);
            let w = p.wiki(wiki_id);
            let wr: RightsVec = WIKI_POLICY_RIGHTS
                .iter()
                .map(|&r| (r, p.grants(w, Some(me), r)))
                .collect();
            let can_read_wiki = wr.iter().any(|&(k, v)| k == "read" && v);
            let pr = page_id.map(|pid| {
                let wp = p.wiki_page(pid);
                PAGE_POLICY_RIGHTS
                    .iter()
                    .map(|&r| (r, p.grants(wp, Some(me), r)))
                    .collect()
            });
            (wr, pr, can_read_wiki)
        })
        .await?;
    Ok(res)
}

async fn eval_page_locked_deep(
    req: &Req,
    fenv: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    page_id: i64,
    me: UserId,
    now: chrono::NaiveDateTime,
) -> Result<bool, Fallback> {
    if page_id == 0 {
        return Ok(false);
    }
    let outcome = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = Policy::new(facts, fl, now);
            facts
                .wiki
                .wiki_pages
                .get(&page_id)
                .map(|wp| p.wiki_page_lock_info(wp, Some(me), true, true))
                .unwrap_or(WikiPageLockInfo::Unlocked)
        })
        .await?;
    match outcome {
        WikiPageLockInfo::Unlocked => Ok(false),
        WikiPageLockInfo::NeedsEvaluation => {
            Err(Fallback("wiki_page locked_for deep_check needs eval"))
        }
        _ => Ok(true),
    }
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
    is_student: bool,
) -> Result<(Value, String), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let page_is_locked =
        eval_page_locked_deep(req, fenv, facts, pg.id, UserId(shell.user.id), now).await?;
    if pg.id != 0 && !page_is_locked {
        guard_context_module_read_action(pool, course.id, pg.id, is_student).await?;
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
    let disable_verifiers = flag_on(
        fenv,
        ContextRef::Account(shell.root.id),
        "disable_adding_uuid_verifier_in_api",
    )
    .await?;
    let file_assoc_flag = flag_on(
        fenv,
        ContextRef::Account(shell.root.id),
        "file_association_access",
    )
    .await?;
    let is_file_admin = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = Policy::new(facts, fl, req.ctx.clock.now_naive());
            let cp = &facts.courses[&CourseId(course.id)];
            let u = Some(UserId(shell.user.id));
            ["read_as_admin", "manage_files_add", "manage_files_edit", "manage_files_delete"]
                .iter()
                .any(|r| p.grants(cp, u, r))
        })
        .await?;
    let rewritten_body = if !page_is_locked && !(editor_feature != EditorFeature::None && block_editor.is_some()) {
        Some(
            super::json::resolve_api_user_content(
                pool,
                &shell.base_url,
                "Course",
                course.id,
                Some(shell.user.id),
                is_file_admin,
                false,
                disable_verifiers,
                file_assoc_flag,
                has_brand_overrides,
                pg.body.as_deref(),
            )
            .await?,
        )
    } else {
        None
    };
    let can_edit_page = if pg.id != 0 {
        let me = Some(UserId(shell.user.id));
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
        deep_check_if_needed: true,
        rewritten_body,
        master_course_data,
    };
    let cdn_origin = req.cdn_host.as_deref().map(|h| format!("{}://{h}", req.scheme));
    let ctx_wrap = PageContext::Course(course.clone());
    let mut page_json = PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = Policy::new(facts, fl, now);
            build_wiki_page_json_raw(
                Some(shell.user.id),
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
        })
        .await??;
    if let Some(aid) = pg.assignment_id {
        let asg_json =
            super::assignment_json::page_assignments_json_for_req(req, shell, course, &[aid])
                .await?;
        if let (Some(obj), Some(a)) = (page_json.as_object_mut(), asg_json.get(&aid)) {
            obj.insert("assignment".into(), a.clone());
        }
    }
    Ok((page_json, effective_url))
}

fn can_manage_tags(ctx: &CourseShell) -> bool {
    ctx.can("manage_tags_add") || ctx.can("manage_tags_manage") || ctx.can("manage_tags_delete")
}

fn pages_crumb_for(ctx: &CourseShell, course_id: i64) -> Crumb {
    if ctx.can("read") {
        Crumb::link("Pages", format!("/courses/{course_id}/pages"))
    } else {
        Crumb::text("Pages")
    }
}

fn join_title(a: &str, b: &str) -> String {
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
    let mut res = crate::redirect::found(&loc);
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

/// `Canvas::LockExplanation#lock_explanation` adds `js_bundle :prerequisites_lookup`
/// whenever a page is locked by a non-unpublished context module.
fn needs_prerequisites_lookup(page_json: &Value) -> bool {
    page_json
        .get("lock_info")
        .and_then(|l| l.get("context_module"))
        .and_then(|cm| cm.get("workflow_state"))
        .and_then(|s| s.as_str())
        .is_some_and(|s| s != "unpublished")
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

#[cfg(test)]
mod tests {
    use super::completion_requirement_is_must_view;

    #[test]
    fn detects_must_view_requirement_only_for_matching_item() {
        let yaml = "---\n- :id: 42\n  :type: must_view\n- :id: 99\n  :type: must_mark_done\n";
        assert_eq!(completion_requirement_is_must_view(Some(yaml), 42).ok(), Some(true));
        assert_eq!(completion_requirement_is_must_view(Some(yaml), 99).ok(), Some(false));
        assert_eq!(completion_requirement_is_must_view(Some(yaml), 7).ok(), Some(false));
        assert_eq!(completion_requirement_is_must_view(None, 42).ok(), Some(false));
    }
}
