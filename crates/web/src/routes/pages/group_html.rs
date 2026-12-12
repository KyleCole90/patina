//! `WikiPagesController` HTML pages for a group context:
//! `GET /groups/:group_id/pages` (`#index`).

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::discussions_store as ddb;
use canvas_db::page_env_store as pedb;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use serde_json::{Map, Value, json};

use super::html::{eval_wiki_and_page_rights, flag_env, flag_on, resolve_effective_url};
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    account_inherited_bool, insert_js_rights,
    insert_tutorial_js_env,
};
use crate::page::rce::{RceInputs, insert_rce_js_env};
use crate::page::{self, Crumb, GroupShell, Owner, Page, Req, Shell};

const RIGHTS: &[&str] = &[
    "read_as_admin",
    "manage_grades",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage",
    "manage_content",
    "manage_course_content_edit",
    "manage_files_add",
    "manage_files_edit",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
];

pub(crate) async fn group_index(
    State(app): State<AppState>,
    Path(group): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_index_inner(req, group, headers)).await
}

async fn group_index_inner(
    mut req: Req,
    raw_group: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `get_context`: `api_find(Group.active, params[:group_id])`
    let gid = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let ctx = GroupShell::load(&req, &shell, gid, RIGHTS).await?;
    // an account group has no course
    let course_id = ctx.parent_course.as_ref().map(|c| c.id);
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = UserId(shell.user.id);

    let gname = ctx.group.name.clone().unwrap_or_default();
    let wiki = canvas_db::pages_store::ensure_wiki_for_context(
        pool,
        "Group",
        gid,
        &gname,
        ctx.group.root_account_id,
        now,
    )
    .await?;
    let fenv = flag_env(&req, &shell);
    let facts = load_wiki(
        pool,
        &WikiScope {
            users: vec![me],
            accounts: vec![
                AccountId(shell.site_admin),
                AccountId(shell.root.id),
                AccountId(ctx.account_id),
                AccountId(ctx.group.root_account_id),
            ],
            courses: course_id.map(CourseId).into_iter().collect(),
            groups: vec![gid],
            wikis: vec![wiki.id],
            wiki_pages: vec![],
        },
    )
    .await?;
    let (wiki_rights, _, can_read_wiki) =
        eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, None, me, now).await?;
    if !can_read_wiki {
        // before_actions `set_js_rights`, `set_js_wiki_data` and `rce_js_env` already ran
        let account_chain = pedb::account_chain_settings(pool, ctx.account_id).await?;
        let mut env = Map::new();
        insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
        env.insert("WIKI_PAGES_PATH".into(), json!(format!("/groups/{gid}/pages")));
        insert_rce_js_env(
            &mut env,
            &RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: ctx.rce_context(),
                account_chain: Some(&account_chain),
            },
        )
        .await?;
        return crate::routes::discussions::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            Some("pages"),
            false,
            false,
        )
        .await;
    }
    let acct = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Account(ctx.account_id))
        .await?;
    let be_enabled = fenv.feature_enabled(&acct, "block_editor").await?;
    let bce_enabled = group_bce_enabled(&fenv, &ctx).await?;

    let account_chain = pedb::account_chain_settings(pool, ctx.account_id).await?;

    ddb::log_asset_access(
        pool,
        me.0,
        "Group",
        gid,
        ctx.group.root_account_id,
        &format!("pages:group_{gid}"),
        "pages",
        "other",
        Some("pages"),
        ctx.has_membership_row.then_some("GroupMembership"),
        now,
    )
    .await?;

    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    env.insert("WIKI_PAGES_PATH".into(), json!(format!("/groups/{gid}/pages")));
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: ctx.rce_context(),
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    // `ConditionalRelease::Service.env_for(@context)`: never enabled for a Group
    env.insert("CONDITIONAL_RELEASE_SERVICE_ENABLED".into(), json!(false));
    env.insert("wiki_page_menu_tools".into(), json!([]));
    env.insert("wiki_index_menu_tools".into(), json!([]));
    env.insert("DISPLAY_SHOW_ALL_LINK".into(), json!(true));
    env.insert(
        "CAN_SET_TODO_DATE".into(),
        json!(ctx.can("manage_content") || ctx.can("manage_course_content_edit")),
    );
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false)),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(ctx.can("manage_tags_add") || ctx.can("manage_tags_edit") || ctx.can("manage_tags_delete")),
    );
    insert_group_editor_feature(&mut env, bce_enabled, be_enabled, &shell);
    if shell.flag(Owner::SiteAdmin, "permanent_page_links") {
        env.insert(
            "TITLE_AVAILABILITY_PATH".into(),
            // `api_v1_group_page_title_availability_path` reuses `params[:group_id]` as given
            json!(format!("/api/v1/groups/{}/page_title_availability", super::json::escape_url_segment(&raw_group))),
        );
    }
    env.insert("ai_alt_text_generation_url".into(), Value::Null);
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let l = shell.locale.as_str();
    let pages_crumb_label = crate::i18n::t(l, "crumbs.wiki_pages", "Pages", &[]);
    let crumb = if ctx.can("read") {
        Crumb::link(pages_crumb_label, format!("/groups/{gid}/pages"))
    } else {
        Crumb::text(pages_crumb_label)
    };
    let pages_title = crate::i18n::t(l, "wiki_pages.index.titles.pages", "Pages", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&gname, &pages_title])),
        js_bundles: vec!["wiki_page_index"],
        css_bundles: vec!["wiki_page", "tinymce"],
        env,
        crumbs: vec![crumb],
        active_tab: Some("pages".into()),
        content: String::new(),
        padless: true,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

pub(crate) async fn group_show(
    State(app): State<AppState>,
    Path((group, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_page_inner(req, group, id, false, headers)).await
}

pub(crate) async fn group_edit(
    State(app): State<AppState>,
    Path((group, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_page_inner(req, group, id, true, headers)).await
}

/// `WikiPagesController#show` and `#edit` for an existing, canonical-URL group page.
async fn group_page_inner(
    mut req: Req,
    raw_group: String,
    raw_id: String,
    edit: bool,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    // `:id` is `[^/]+`: a dot is part of the page's url
    crate::api::format::segment(&raw_group)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `get_context`: `api_find(Group.active, params[:group_id])`
    let gid = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let ctx = GroupShell::load(&req, &shell, gid, RIGHTS).await?;
    // an account group has no course
    let course_id = ctx.parent_course.as_ref().map(|c| c.id);
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = UserId(shell.user.id);
    let gname = ctx.group.name.clone().unwrap_or_default();
    let wiki = canvas_db::pages_store::ensure_wiki_for_context(
        pool,
        "Group",
        gid,
        &gname,
        ctx.group.root_account_id,
        now,
    )
    .await?;
    let fenv = flag_env(&req, &shell);
    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let scope = |pages: Vec<i64>| WikiScope {
        users: vec![me],
        accounts: vec![
            AccountId(shell.site_admin),
            AccountId(shell.root.id),
            AccountId(ctx.account_id),
            AccountId(ctx.group.root_account_id),
        ],
        courses: course_id.map(CourseId).into_iter().collect(),
        groups: vec![gid],
        wikis: vec![wiki.id],
        wiki_pages: pages,
    };
    let found = super::find_wiki_page(pool, wiki.id, &raw_id, perm_links).await?;
    if found.is_none() && !edit {
        let facts = load_wiki(pool, &scope(vec![])).await?;
        let missing = super::html::MissingPage {
            shell: &shell,
            fenv: &fenv,
            wiki: &wiki,
            raw_id: &raw_id,
            context_path: format!("groups/{gid}"),
            page_context: canvas_policy::wiki_page::WikiContext::Group(gid),
            // groups have no `default_wiki_editing_roles`
            editing_roles: "members".into(),
        };
        return super::html::missing_page_redirect(&req, &headers, &missing, facts, now).await;
    }
    let (pg, facts) = match found {
        Some(pg) => {
            let facts = load_wiki(pool, &scope(vec![pg.id])).await?;
            (pg, facts)
        }
        // `get_wiki_page` builds the page `edit` renders
        None => {
            let mut facts = load_wiki(pool, &scope(vec![])).await?;
            let pg = new_group_page(&req, &shell.locale, &fenv, &mut facts, &wiki, &ctx, &raw_id, now).await?;
            (pg, facts)
        }
    };
    let effective_url = resolve_effective_url(pool, &pg, perm_links).await?.unwrap_or_default();
    let (wiki_rights, page_rights, _) =
        eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, Some(pg.id), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let has = |k: &str| page_rights.iter().any(|&(r, v)| r == k && v);
    // enforce_assignment_visible follows the action's authorization.
    let authorized = if edit { has("update") || has("update_content") } else { has("read") };
    if authorized && pg.id != 0 && ctx.has_membership_row
        && !["read_as_admin", "manage_grades", "manage_assignments_add",
            "manage_assignments_edit", "manage_assignments_delete"].iter().any(|r| ctx.can(r))
        && !canvas_db::pages_store::wiki_page_visible_to_everyone(
            pool, pg.id, pg.only_visible_to_overrides, pg.assignment_id,
        ).await?
    {
        // Visibility queries join Course enrollments, so only a linked
        // course assignment can give a member access to a restricted group page.
        let visible = if let Some(aid) = pg.assignment_id {
            if let Some(a) = canvas_db::serializer_assignment_rows::assignments(pool, &[aid]).await?.first() {
                a.context_type == "Course" && canvas_db::pages_store::is_wiki_page_visible_to_students(
                    pool, a.context_id, &[me.0], pg.id, Some(aid),
                ).await?
            } else {
                false
            }
        } else {
            false
        };
        if !visible {
            let loc = format!("{}/groups/{gid}/pages", shell.base_url);
            let msg = crate::i18n::t_inferred(&shell.locale, "You do not have access to the requested resource.", &[]);
            return super::html::redirect_with_flash(&req, &headers, &loc, "error", &msg);
        }
    }
    // MarkDonePresenter can raise before the access log's after_action.
    let missing_item = !edit && has("read") && !super::html::module_item_exists(&req).await?;
    if !edit && pg.id != 0 && has("read") && !missing_item {
        ddb::log_asset_access(
            pool,
            me.0,
            "Group",
            gid,
            ctx.group.root_account_id,
            &format!("wiki_page_{}", pg.id),
            "wiki",
            &format!("wiki_{}", wiki.id),
            pg.title.as_deref(),
            ctx.has_membership_row.then_some("GroupMembership"),
            now,
        )
        .await?;
        if effective_url != raw_id && !effective_url.is_empty() {
            let mut loc = format!("{}/groups/{gid}/pages/{}", shell.base_url, super::json::escape_url_segment(&effective_url));
            if let Some(t) = req.params.get("titleize") {
                loc.push_str(&format!("?titleize={}", crate::api::params::cgi_escape(t)));
            }
            return Ok(crate::routes::auth::login_redirect::no_cache(crate::redirect::found(&loc)));
        }
    }
    let acct = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Account(ctx.account_id))
        .await?;
    let be_enabled = fenv.feature_enabled(&acct, "block_editor").await?;
    // `locked_for?(deep_check_if_needed: true)`: a locked page shows its lock, not its body
    let deep_lock = super::html::eval_page_lock_deep_for(&req, &fenv, &facts, pg.id, Some(me), now).await?;
    let page_locked = deep_lock != canvas_policy::wiki_page::WikiPageLockInfo::Unlocked;

    // `wiki_page_json(@page, include_body: true, deep_check_if_needed: true)`
    let group_row = canvas_db::pages_store::find_group(pool, gid).await?.ok_or(Fallback::NOT_FOUND)?;
    let lookup_slug = if perm_links {
        match pg.current_lookup_id {
            Some(lid) => canvas_db::pages_store::lookup_slugs(pool, &[lid]).await?.pop().map(|(_, s)| s),
            None => None,
        }
    } else {
        None
    };
    let rows = canvas_serializers::Rows::load(
        pool,
        &canvas_serializers::Need { users: pg.user_id.into_iter().collect(), ..Default::default() },
        shell.root.id,
    )
    .await?;
    let has_brand_overrides =
        canvas_db::pages_store::account_has_brand_config(pool, ctx.group.root_account_id).await?;
    // `api_user_content(wiki_page.body, wiki_page.context, location: wiki_page.asset_string)`
    let ucreq = crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false };
    let rewritten_body = if page_locked {
        None
    } else {
        super::json::resolve_page_body(&ucreq, "Group", gid, pg.id, Some(me.0), has_brand_overrides, pg.body.as_deref())
            .await?
    };
    let bce_enabled = group_bce_enabled(&fenv, &ctx).await?;
    let opts = super::json::PageJsonOpts {
        include_body: true,
        block_editor_flag: !bce_enabled && be_enabled,
        block_content_editor_enabled: bce_enabled,
        permanent_page_links: perm_links,
        has_brand_overrides,

        deep_lock: Some(deep_lock),
        rewritten_body: Some(rewritten_body),
        master_course_data: None,
    };
    let cdn_origin = req.cdn_host.as_deref().map(|h| format!("{}://{h}", req.scheme));
    let pctx = super::PageContext::Group(group_row);
    let zone = shell.zone()?;
    let page_json = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |fl| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
            let p = canvas_policy::Policy::new(&facts, fl, now);
            super::json::build_wiki_page_json_raw(
                Some(me.0),
                shell.root.id,
                &shell.base_url,
                cdn_origin.as_deref(),
                &pctx,
                &wiki,
                &pg,
                lookup_slug.as_deref(),
                None,
                &p,
                &rows,
                opts.clone(),
            )
        }))
        .await??;
    let latest_revision =
        if pg.id == 0 { None } else { pedb::wiki_page_max_version(pool, pg.id).await? };

    let account_chain = pedb::account_chain_settings(pool, ctx.account_id).await?;

    let esc = super::json::escape_url_segment(&effective_url);
    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
    env.insert("WIKI_PAGES_PATH".into(), json!(format!("/groups/{gid}/pages")));
    let needs_prereq_js = super::html::needs_prerequisites_lookup(&page_json);
    env.insert("WIKI_PAGE".into(), page_json);
    env.insert(
        "WIKI_PAGE_REVISION".into(),
        latest_revision.map_or(Value::Null, |n| Value::String(n.to_string())),
    );
    env.insert("WIKI_PAGE_SHOW_PATH".into(), json!(format!("/groups/{gid}/pages/{esc}")));
    env.insert("WIKI_PAGE_EDIT_PATH".into(), json!(format!("/groups/{gid}/pages/{esc}/edit")));
    env.insert(
        "WIKI_PAGE_HISTORY_PATH".into(),
        json!(format!("/groups/{gid}/pages/{esc}/revisions")),
    );
    if edit {
        insert_rce_js_env(
            &mut env,
            &RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: ctx.rce_context(),
                account_chain: Some(&account_chain),
            },
        )
        .await?;
    }
    if edit && !(has("update") || has("update_content")) {
        if has("read") && pg.id != 0 && !effective_url.is_empty() {
            let title = pg.title.as_deref().unwrap_or("");
            let msg = format!("You are not allowed to edit the page \"{title}\".");
            let loc = format!("{}/groups/{gid}/pages/{effective_url}", shell.base_url);
            return super::html::redirect_with_flash(&req, &headers, &loc, "warning", &msg);
        }
        return crate::routes::discussions::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            Some("pages"),
            false,
            false,
        )
        .await;
    }
    if !edit && !has("read") {
        return crate::routes::discussions::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            Some("pages"),
            false,
            false,
        )
        .await;
    }

    if edit {
        // `ConditionalRelease::Service.env_for(@context)`: never enabled for a Group
        env.insert("CONDITIONAL_RELEASE_SERVICE_ENABLED".into(), json!(false));
    } else if let Some(course_id) = course_id {
        // `conditional_release_js_env` asks the group's course
        let course_env = pedb::course_env(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let course_chain = pedb::account_chain_settings(pool, course_env.account_id).await?;
        crate::page::env_helpers::insert_conditional_release_js_env(
            &mut env,
            pool,
            &course_env,
            &course_chain,
            true,
            &crate::page::env_helpers::ConditionalReleaseOpts::default(),
        )
        .await?;
    }
    env.insert("wiki_page_menu_tools".into(), json!([]));
    env.insert("wiki_index_menu_tools".into(), json!([]));
    env.insert("DISPLAY_SHOW_ALL_LINK".into(), json!(true));
    env.insert(
        "CAN_SET_TODO_DATE".into(),
        json!(ctx.can("manage_content") || ctx.can("manage_course_content_edit")),
    );
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false)),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(ctx.can("manage_tags_add") || ctx.can("manage_tags_edit") || ctx.can("manage_tags_delete")),
    );
    insert_group_editor_feature(&mut env, bce_enabled, be_enabled, &shell);
    if perm_links {
        env.insert(
            "TITLE_AVAILABILITY_PATH".into(),
            // `api_v1_group_page_title_availability_path` reuses `params[:group_id]` as given
            json!(format!("/api/v1/groups/{}/page_title_availability", super::json::escape_url_segment(&raw_group))),
        );
    }
    env.insert("ai_alt_text_generation_url".into(), Value::Null);

    if missing_item {
        let page = ctx.page(Page { env, active_tab: Some("pages".into()), ..Default::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
    }

    let l = shell.locale.as_str();
    let pages_crumb_label = crate::i18n::t(l, "crumbs.wiki_pages", "Pages", &[]);
    let crumb = if ctx.can("read") {
        Crumb::link(pages_crumb_label, format!("/groups/{gid}/pages"))
    } else {
        Crumb::text(pages_crumb_label)
    };
    let page_title = pg.title.clone().unwrap_or_default();
    let (js_bundles, css_bundles, content) = if edit {
        (vec!["wiki_page_edit"], vec!["wiki_page", "tinymce"], String::new())
    } else {
        let mut b = Vec::new();
        if needs_prereq_js {
            b.push("prerequisites_lookup");
        }
        b.push("wiki_page_show");
        let alignments = group_alignments(&req, l, &fenv, course_id, pg.id, &mut env, &mut b).await?;
        (
            b,
            vec!["wiki_page"],
            format!("<div id=\"wiki_page_show\"></div>\n{alignments}<div id=\"module_navigation_target\"></div>"),
        )
    };
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&page_title, &gname])),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![crumb, Crumb::text(page_title)],
        active_tab: Some("pages".into()),
        content,
        padless: true,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /groups/:group_id/new_page` (`wiki_pages#new`).
pub(crate) async fn group_new(
    State(app): State<AppState>,
    Path(group): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_new_inner(req, group, headers)).await
}

async fn group_new_inner(
    mut req: Req,
    raw_group: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `get_context`: `api_find(Group.active, params[:group_id])`
    let gid = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let ctx = GroupShell::load(&req, &shell, gid, RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = UserId(shell.user.id);
    let gname = ctx.group.name.clone().unwrap_or_default();
    let wiki = canvas_db::pages_store::ensure_wiki_for_context(
        pool,
        "Group",
        gid,
        &gname,
        ctx.group.root_account_id,
        now,
    )
    .await?;
    let fenv = flag_env(&req, &shell);
    let courses = ctx.parent_course.as_ref().map(|c| vec![CourseId(c.id)]).unwrap_or_default();
    let facts = load_wiki(
        pool,
        &WikiScope {
            users: vec![me],
            accounts: vec![
                AccountId(shell.site_admin),
                AccountId(shell.root.id),
                AccountId(ctx.account_id),
                AccountId(ctx.group.root_account_id),
            ],
            courses,
            groups: vec![gid],
            wikis: vec![wiki.id],
            wiki_pages: vec![],
        },
    )
    .await?;
    let (wiki_rights, _, _) = eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, None, me, now).await?;
    let can_update_wiki = wiki_rights.iter().any(|&(k, v)| k == "update" && v);
    let bce_enabled = if let Some(ref c) = ctx.parent_course {
        flag_on(&fenv, canvas_db::feature_flags::ContextRef::Account(c.account_id), "block_content_editor").await?
            && flag_on(&fenv, canvas_db::feature_flags::ContextRef::Course(c.id), "block_content_editor_eap").await?
    } else {
        false
    };

    let account_chain = pedb::account_chain_settings(pool, ctx.account_id).await?;
    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    env.insert("WIKI_PAGES_PATH".into(), json!(format!("/groups/{gid}/pages")));
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: ctx.rce_context(),
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    if !bce_enabled {
        return crate::routes::discussions::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            Some("pages"),
            false,
            false,
        )
        .await;
    }
    if !can_update_wiki {
        // Rails calls `render_unauthorized_action` twice here (DoubleRenderError + ErrorReport).
        return Err(super::double_render_error());
    }

    let l = shell.locale.as_str();
    let pages_crumb_label = crate::i18n::t(l, "crumbs.wiki_pages", "Pages", &[]);
    let crumb = if ctx.can("read") {
        Crumb::link(pages_crumb_label, format!("/groups/{gid}/pages"))
    } else {
        Crumb::text(pages_crumb_label)
    };
    let pages_t = crate::i18n::t(l, "wiki_pages.new.titles.pages", "Pages", &[]);
    let new_page_t = crate::i18n::t(l, "wiki_pages.new.titles.new_page", "New Page", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&pages_t, &new_page_t])),
        js_bundles: vec!["pages"],
        css_bundles: vec!["tinymce", "pages"],
        env,
        crumbs: vec![crumb, Crumb::text(new_page_t)],
        active_tab: Some("pages".into()),
        collapse_course_menu: true,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /groups/:group_id/wiki` (`wiki_pages#front_page`).
pub(crate) async fn group_front_page(
    State(app): State<AppState>,
    Path(group): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_front_page_inner(req, group, headers)).await
}

async fn group_front_page_inner(
    mut req: Req,
    raw_group: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `get_context`: `api_find(Group.active, params[:group_id])`
    let gid = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let ctx = GroupShell::load(&req, &shell, gid, RIGHTS).await?;
    // an account group has no course
    let course_id = ctx.parent_course.as_ref().map(|c| c.id);
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = UserId(shell.user.id);
    let gname = ctx.group.name.clone().unwrap_or_default();
    let wiki = canvas_db::pages_store::ensure_wiki_for_context(
        pool,
        "Group",
        gid,
        &gname,
        ctx.group.root_account_id,
        now,
    )
    .await?;
    let fenv = flag_env(&req, &shell);
    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let front_page = match wiki.get_front_page_url() {
        Some(fu) => super::find_wiki_page(pool, wiki.id, fu, perm_links).await?,
        None => None,
    };
    let pages_vec = front_page.as_ref().map(|p| vec![p.id]).unwrap_or_default();
    let facts = load_wiki(
        pool,
        &WikiScope {
            users: vec![me],
            accounts: vec![
                AccountId(shell.site_admin),
                AccountId(shell.root.id),
                AccountId(ctx.account_id),
                AccountId(ctx.group.root_account_id),
            ],
            courses: course_id.map(CourseId).into_iter().collect(),
            groups: vec![gid],
            wikis: vec![wiki.id],
            wiki_pages: pages_vec,
        },
    )
    .await?;
    let (wiki_rights, page_rights, can_read_wiki) = eval_wiki_and_page_rights(
        &req,
        &fenv,
        &facts,
        wiki.id,
        front_page.as_ref().map(|p| p.id),
        me,
        now,
    )
    .await?;
    // `set_js_rights` and `set_js_wiki_data` run before `authorized_action`;
    // with a front page the denied render carries `WIKI_PAGE` (built below).
    if !can_read_wiki && front_page.is_none() {
        let mut env = Map::new();
        insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
        if let Some(ref pr) = page_rights {
            insert_js_rights(&mut env, "PAGE_RIGHTS", pr);
        }
        env.insert("WIKI_PAGES_PATH".into(), json!(format!("/groups/{gid}/pages")));
        return crate::routes::discussions::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            Some("pages"),
            false,
            false,
        )
        .await;
    }
    let Some(pg) = front_page else {
        let mut res = crate::redirect::found(&format!("{}/groups/{gid}/pages", shell.base_url));
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        return Ok(res);
    };
    let acct = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Account(ctx.account_id))
        .await?;
    let be_enabled = fenv.feature_enabled(&acct, "block_editor").await?;
    let effective_url = resolve_effective_url(pool, &pg, perm_links).await?.unwrap_or_default();
    let group_row = canvas_db::pages_store::find_group(pool, gid).await?.ok_or(Fallback::NOT_FOUND)?;
    let lookup_slug = if perm_links {
        match pg.current_lookup_id {
            Some(lid) => canvas_db::pages_store::lookup_slugs(pool, &[lid]).await?.pop().map(|(_, s)| s),
            None => None,
        }
    } else {
        None
    };
    let rows = canvas_serializers::Rows::load(
        pool,
        &canvas_serializers::Need { users: pg.user_id.into_iter().collect(), ..Default::default() },
        shell.root.id,
    )
    .await?;
    let has_brand_overrides =
        canvas_db::pages_store::account_has_brand_config(pool, ctx.group.root_account_id).await?;
    // `api_user_content(wiki_page.body, wiki_page.context, location: wiki_page.asset_string)`
    let ucreq = crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false };
    let deep_lock = super::html::eval_page_lock_deep_for(&req, &fenv, &facts, pg.id, Some(me), now).await?;
    let rewritten_body = if deep_lock != canvas_policy::wiki_page::WikiPageLockInfo::Unlocked {
        None
    } else {
        super::json::resolve_page_body(&ucreq, "Group", gid, pg.id, Some(me.0), has_brand_overrides, pg.body.as_deref())
            .await?
    };
    let bce_enabled = group_bce_enabled(&fenv, &ctx).await?;
    let opts = super::json::PageJsonOpts {
        include_body: true,
        block_editor_flag: !bce_enabled && be_enabled,
        block_content_editor_enabled: bce_enabled,
        permanent_page_links: perm_links,
        has_brand_overrides,

        deep_lock: Some(deep_lock),
        rewritten_body: Some(rewritten_body),
        master_course_data: None,
    };
    let cdn_origin = req.cdn_host.as_deref().map(|h| format!("{}://{h}", req.scheme));
    let pctx = super::PageContext::Group(group_row);
    let zone = shell.zone()?;
    let page_json = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |fl| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
            let p = canvas_policy::Policy::new(&facts, fl, now);
            super::json::build_wiki_page_json_raw(
                Some(me.0),
                shell.root.id,
                &shell.base_url,
                cdn_origin.as_deref(),
                &pctx,
                &wiki,
                &pg,
                lookup_slug.as_deref(),
                None,
                &p,
                &rows,
                opts.clone(),
            )
        }))
        .await??;
    let latest_revision = pedb::wiki_page_max_version(pool, pg.id).await?;
    let account_chain = pedb::account_chain_settings(pool, ctx.account_id).await?;
    let esc = super::json::escape_url_segment(&effective_url);
    let needs_prereq_js = super::html::needs_prerequisites_lookup(&page_json);
    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    if let Some(ref pr) = page_rights {
        insert_js_rights(&mut env, "PAGE_RIGHTS", pr);
    }
    env.insert("WIKI_PAGES_PATH".into(), json!(format!("/groups/{gid}/pages")));
    env.insert("WIKI_PAGE".into(), page_json);
    env.insert(
        "WIKI_PAGE_REVISION".into(),
        latest_revision.map_or(Value::Null, |n| Value::String(n.to_string())),
    );
    env.insert("WIKI_PAGE_SHOW_PATH".into(), json!(format!("/groups/{gid}/pages/{esc}")));
    env.insert("WIKI_PAGE_EDIT_PATH".into(), json!(format!("/groups/{gid}/pages/{esc}/edit")));
    env.insert(
        "WIKI_PAGE_HISTORY_PATH".into(),
        json!(format!("/groups/{gid}/pages/{esc}/revisions")),
    );
    if !can_read_wiki {
        return crate::routes::discussions::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            Some("pages"),
            false,
            false,
        )
        .await;
    }
    env.insert("wiki_page_menu_tools".into(), json!([]));
    env.insert("wiki_index_menu_tools".into(), json!([]));
    env.insert("DISPLAY_SHOW_ALL_LINK".into(), json!(true));
    env.insert(
        "CAN_SET_TODO_DATE".into(),
        json!(ctx.can("manage_content") || ctx.can("manage_course_content_edit")),
    );
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false)),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(ctx.can("manage_tags_add") || ctx.can("manage_tags_edit") || ctx.can("manage_tags_delete")),
    );
    insert_group_editor_feature(&mut env, bce_enabled, be_enabled, &shell);
    if perm_links {
        env.insert(
            "TITLE_AVAILABILITY_PATH".into(),
            // `api_v1_group_page_title_availability_path` reuses `params[:group_id]` as given
            json!(format!("/api/v1/groups/{}/page_title_availability", super::json::escape_url_segment(&raw_group))),
        );
    }
    env.insert("ai_alt_text_generation_url".into(), Value::Null);

    let l = shell.locale.as_str();
    let pages_crumb_label = crate::i18n::t(l, "crumbs.wiki_pages", "Pages", &[]);
    let crumb = if ctx.can("read") {
        Crumb::link(pages_crumb_label, format!("/groups/{gid}/pages"))
    } else {
        Crumb::text(pages_crumb_label)
    };
    let page_title = pg.title.clone().unwrap_or_default();
    let mut js_bundles = Vec::new();
    if needs_prereq_js {
        js_bundles.push("prerequisites_lookup");
    }
    js_bundles.push("wiki_page_show");
    let alignments = group_alignments(&req, l, &fenv, course_id, pg.id, &mut env, &mut js_bundles).await?;
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&page_title, &gname])),
        js_bundles,
        css_bundles: vec!["wiki_page"],
        env,
        crumbs: vec![crumb],
        active_tab: Some("pages".into()),
        content: format!("<div id=\"wiki_page_show\"></div>\n{alignments}<div id=\"module_navigation_target\"></div>"),
        padless: true,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /groups/:group_id/pages/:wiki_page_id/revisions` (`wiki_pages#revisions`).
pub(crate) async fn group_revisions(
    State(app): State<AppState>,
    Path((group, page_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_revisions_inner(req, group, page_id, headers)).await
}

async fn group_revisions_inner(
    mut req: Req,
    raw_group: String,
    raw_page: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    // `:wiki_page_id` is `[^/]+` like the page's `:id`
    crate::api::format::segment(&raw_group)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `get_context`: `api_find(Group.active, params[:group_id])`
    let gid = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let ctx = GroupShell::load(&req, &shell, gid, RIGHTS).await?;
    // an account group has no course
    let course_id = ctx.parent_course.as_ref().map(|c| c.id);
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = UserId(shell.user.id);
    let gname = ctx.group.name.clone().unwrap_or_default();
    let wiki = canvas_db::pages_store::ensure_wiki_for_context(
        pool,
        "Group",
        gid,
        &gname,
        ctx.group.root_account_id,
        now,
    )
    .await?;
    let fenv = flag_env(&req, &shell);
    let perm_links = shell.flag(Owner::SiteAdmin, "permanent_page_links");
    let scope = |pages: Vec<i64>| WikiScope {
        users: vec![me],
        accounts: vec![
            AccountId(shell.site_admin),
            AccountId(shell.root.id),
            AccountId(ctx.account_id),
            AccountId(ctx.group.root_account_id),
        ],
        courses: course_id.map(CourseId).into_iter().collect(),
        groups: vec![gid],
        wikis: vec![wiki.id],
        wiki_pages: pages,
    };
    let (pg, facts) = match super::find_wiki_page(pool, wiki.id, &raw_page, perm_links).await? {
        Some(pg) => {
            let facts = load_wiki(pool, &scope(vec![pg.id])).await?;
            (pg, facts)
        }
        None => {
            let mut facts = load_wiki(pool, &scope(vec![])).await?;
            let pg = new_group_page(&req, &shell.locale, &fenv, &mut facts, &wiki, &ctx, &raw_page, now).await?;
            (pg, facts)
        }
    };
    let (wiki_rights, page_rights, _) =
        eval_wiki_and_page_rights(&req, &fenv, &facts, wiki.id, Some(pg.id), me, now).await?;
    let page_rights = page_rights.expect("page rights");
    let has = |k: &str| page_rights.iter().any(|&(r, v)| r == k && v);
    let can_rev = has("read_revisions");
    let acct = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Account(ctx.account_id))
        .await?;
    let be_enabled = fenv.feature_enabled(&acct, "block_editor").await?;

    let effective_url = resolve_effective_url(pool, &pg, perm_links).await?.unwrap_or_default();
    let group_row = canvas_db::pages_store::find_group(pool, gid).await?.ok_or(Fallback::NOT_FOUND)?;
    let lookup_slug = if perm_links {
        match pg.current_lookup_id {
            Some(lid) => canvas_db::pages_store::lookup_slugs(pool, &[lid]).await?.pop().map(|(_, s)| s),
            None => None,
        }
    } else {
        None
    };
    let rows = canvas_serializers::Rows::load(
        pool,
        &canvas_serializers::Need { users: pg.user_id.into_iter().collect(), ..Default::default() },
        shell.root.id,
    )
    .await?;
    let has_brand_overrides =
        canvas_db::pages_store::account_has_brand_config(pool, ctx.group.root_account_id).await?;
    // `api_user_content(wiki_page.body, wiki_page.context, location: wiki_page.asset_string)`
    let ucreq = crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false };
    let rewritten_body =
        super::json::resolve_page_body(&ucreq, "Group", gid, pg.id, Some(me.0), has_brand_overrides, pg.body.as_deref())
            .await?;
    let bce_enabled = group_bce_enabled(&fenv, &ctx).await?;
    let opts = super::json::PageJsonOpts {
        include_body: true,
        block_editor_flag: !bce_enabled && be_enabled,
        block_content_editor_enabled: bce_enabled,
        permanent_page_links: perm_links,
        has_brand_overrides,

        deep_lock: Some(super::html::eval_page_lock_deep_for(&req, &fenv, &facts, pg.id, Some(me), now).await?),
        rewritten_body: Some(rewritten_body),
        master_course_data: None,
    };
    let cdn_origin = req.cdn_host.as_deref().map(|h| format!("{}://{h}", req.scheme));
    let pctx = super::PageContext::Group(group_row);
    let zone = shell.zone()?;
    let page_json = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |fl| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
            let p = canvas_policy::Policy::new(&facts, fl, now);
            super::json::build_wiki_page_json_raw(
                Some(me.0),
                shell.root.id,
                &shell.base_url,
                cdn_origin.as_deref(),
                &pctx,
                &wiki,
                &pg,
                lookup_slug.as_deref(),
                None,
                &p,
                &rows,
                opts.clone(),
            )
        }))
        .await??;
    let latest_revision = if pg.id == 0 { None } else { pedb::wiki_page_max_version(pool, pg.id).await? };
    let esc = super::json::escape_url_segment(&effective_url);
    let mut env = Map::new();
    insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
    insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
    env.insert("WIKI_PAGES_PATH".into(), json!(format!("/groups/{gid}/pages")));
    env.insert("WIKI_PAGE".into(), page_json);
    env.insert(
        "WIKI_PAGE_REVISION".into(),
        latest_revision.map_or(Value::Null, |n| Value::String(n.to_string())),
    );
    env.insert("WIKI_PAGE_SHOW_PATH".into(), json!(format!("/groups/{gid}/pages/{esc}")));
    env.insert("WIKI_PAGE_EDIT_PATH".into(), json!(format!("/groups/{gid}/pages/{esc}/edit")));
    env.insert(
        "WIKI_PAGE_HISTORY_PATH".into(),
        json!(format!("/groups/{gid}/pages/{esc}/revisions")),
    );
    if !can_rev {
        if has("read") && pg.id != 0 && !effective_url.is_empty() {
            let title = pg.title.as_deref().unwrap_or("");
            let msg = format!("You are not allowed to review the historical revisions of \"{title}\".");
            let loc = format!("{}/groups/{gid}/pages/{effective_url}", shell.base_url);
            return super::html::redirect_with_flash(&req, &headers, &loc, "warning", &msg);
        }
        return crate::routes::discussions::pages::render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            Some("pages"),
            false,
            false,
        )
        .await;
    }

    let l = shell.locale.as_str();
    let pages_crumb_label = crate::i18n::t(l, "crumbs.wiki_pages", "Pages", &[]);
    let pages_crumb = if ctx.can("read") {
        Crumb::link(pages_crumb_label, format!("/groups/{gid}/pages"))
    } else {
        Crumb::text(pages_crumb_label)
    };
    let page_title = pg.title.as_deref().unwrap_or("");
    let page_url = if pg.id == 0 {
        format!("{}/groups/{gid}/pages", shell.base_url)
    } else {
        format!("{}/groups/{gid}/pages/{esc}", shell.base_url)
    };
    let title = crate::i18n::t(
        l,
        "wiki_pages.revisions.page_revisions_title",
        "%{title} revisions: %{context_name}",
        &[("title", page_title), ("context_name", &gname)],
    );
    let page = ctx.page(Page {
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

/// `Wiki#build_wiki_page(user, url:)` with `initialize_wiki_page` for a group.
async fn new_group_page(
    req: &Req,
    locale: &str,
    fenv: &canvas_flags::Env<'_>,
    facts: &mut canvas_policy::facts::Facts,
    wiki: &canvas_db::pages_store::WikiRow,
    ctx: &GroupShell,
    raw_id: &str,
    now: chrono::NaiveDateTime,
) -> Result<canvas_db::pages_store::WikiPageRow, Fallback> {
    let me = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let title = match req.params.get("titleize") {
        Some(t) if !t.is_empty() && !super::value_to_bool(t) => super::html::cgi_unescape(raw_id)?,
        _ => crate::inflector::titleize(raw_id),
    };
    // `opts[:url] = WikiPage.url_for(opts[:title])`
    let url = crate::stringex::url_for(&title);
    let wid = wiki.id;
    let can_publish = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
        .settle(fenv, |fl| {
            let p = canvas_policy::Policy::new(facts, fl, now);
            p.grants(p.wiki(wid), me, "publish_page")
        })
        .await?;
    let is_front_page = wiki.get_front_page_url().is_some_and(|fu| fu == url);
    let workflow_state = if is_front_page || !can_publish { "active" } else { "unpublished" }.to_string();
    // groups have no `default_wiki_editing_roles`: `default_roles`
    let editing_roles = "members".to_string();
    facts.wiki.wiki_pages.insert(
        0,
        canvas_policy::wiki_page::WikiPage {
            id: 0,
            wiki_id: wid,
            context: canvas_policy::wiki_page::WikiContext::Group(ctx.group.id),
            workflow_state: workflow_state.clone(),
            editing_roles: Some(editing_roles.clone()),
            unlock_at: None,
            lock_at: None,
            assignment_id: None,
            could_be_locked: false,
            only_visible_to_overrides: false,
        },
    );
    Ok(canvas_db::pages_store::WikiPageRow {
        id: 0,
        wiki_id: wid,
        title: Some(title),
        body: is_front_page.then(|| {
            crate::i18n::t(locale, "application.wiki_front_page_default_content_group", "Welcome to your new group wiki!", &[])
        }),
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
        context_id: ctx.group.id,
        context_type: "Group".to_string(),
        root_account_id: Some(ctx.group.root_account_id),
        publish_at: None,
        current_lookup_id: None,
        unlock_at: None,
        lock_at: None,
        only_visible_to_overrides: false,
    })
}

async fn group_bce_enabled(
    fenv: &canvas_flags::Env<'_>,
    ctx: &GroupShell,
) -> Result<bool, Fallback> {
    if let Some(ref c) = ctx.parent_course {
        Ok(
            flag_on(fenv, canvas_db::feature_flags::ContextRef::Account(c.account_id), "block_content_editor").await?
                && flag_on(fenv, canvas_db::feature_flags::ContextRef::Course(c.id), "block_content_editor_eap").await?,
        )
    } else {
        Ok(false)
    }
}

fn insert_group_editor_feature(
    env: &mut Map<String, Value>,
    bce_enabled: bool,
    be_enabled: bool,
    shell: &Shell,
) {
    if bce_enabled {
        env.insert("EDITOR_FEATURE".into(), json!("block_content_editor"));
    } else if be_enabled {
        env.insert("EDITOR_FEATURE".into(), json!("block_editor"));
        env.insert(
            "text_editor_preference".into(),
            super::html::user_text_editor_pref(shell).map_or(Value::Null, Value::String),
        );
    } else {
        env.insert("EDITOR_FEATURE".into(), Value::Null);
    }
}

async fn group_alignments(
    req: &Req, locale: &str, fenv: &canvas_flags::Env<'_>, course: Option<i64>, page: i64,
    env: &mut Map<String, Value>, bundles: &mut Vec<&'static str>,
) -> Result<&'static str, Fallback> {
    let Some(id) = course else { return Ok("") };
    let Some(course) = canvas_db::pages_store::find_course(fenv.pool, id).await? else { return Ok("") };
    super::html::outcome_alignments(req, locale, fenv, &course, page, env, bundles).await
}
