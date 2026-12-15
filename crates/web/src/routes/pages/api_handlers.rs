//! All `WikiPagesApiController` handlers (course + group).

use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::pages_store::{self as db, BlockEditorRow, ListQuery, NewWikiPage, UpdateWikiPage, WikiPageRow, WikiRow};
use canvas_policy::ids::UserId;
use serde_json::{Map, Value, json};

use super::a11y_rules;
use super::json::{
    PageJsonOpts, build_revision_json, build_wiki_page_json, decode_version_yaml,
    has_mobile_brand_overrides, load_serializer_rows, lookup_map, opt_time,
    safe_incoming_html,
};
use super::{
    ContextKind, PageContext, WikiPerm, ensure_wiki, errors_json, find_wiki_page,
    is_pages_tab_enabled, iso8601, load_context, load_context_for, tab_disabled_response,
    unauthorized, value_to_bool,
};
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::routes::courses::ruby_array;

type Outcome = Result<Response, Fallback>;

const MAX_TITLE_LEN: usize = 255;
const MAX_A11Y_HTML_SIZE: usize = 125 * 1024;
const VALID_EDITING_ROLES: &[&str] = &["teachers", "students", "members", "public"];

const WIKI_PAGE_MC_LOCK_KEYS: &[&str] = &[
    "content",
    "settings",
    "state",
    "points",
    "due_dates",
    "availability_dates",
];

async fn load_pages_mc_api_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    pages: &[WikiPageRow],
) -> Result<HashMap<i64, Map<String, Value>>, Fallback> {
    use canvas_db::discussions_store as ddb;
    use canvas_db::page_env_store::{self as pedb, BlueprintStatus};
    use crate::routes::discussions::edit_page::parse_mc_restrictions;

    let mut out = HashMap::new();
    if pages.is_empty() {
        return Ok(out);
    }
    match pedb::course_blueprint_status(pool, course_id).await? {
        BlueprintStatus::Master => {
            let Some(tpl) = ddb::find_full_master_template(pool, course_id).await? else {
                return Ok(out);
            };
            let ids: Vec<i64> = pages.iter().map(|p| p.id).collect();
            let raw_map: HashMap<i64, Option<String>> = ddb::master_content_tag_restrictions_by_content(
                pool,
                tpl.id,
                "WikiPage",
                &ids,
            )
            .await?
            .into_iter()
            .collect();
            for pg in pages {
                let raw = raw_map.get(&pg.id).and_then(|o| o.as_deref());
                let restrictions = parse_mc_restrictions(raw);
                let is_restricted = restrictions.values().any(|v| v.as_bool() == Some(true));
                let mut m = Map::new();
                m.insert("is_master_course_master_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(is_restricted));
                if is_restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(restrictions));
                }
                out.insert(pg.id, m);
            }
        }
        BlueprintStatus::Child => {
            let mids: Vec<String> = pages
                .iter()
                .filter_map(|p| p.migration_id.as_deref())
                .filter(|m| m.starts_with("mastercourse_"))
                .map(str::to_string)
                .collect();
            if mids.is_empty() {
                return Ok(out);
            }
            let raw_map: HashMap<String, Option<String>> =
                ddb::child_content_restrictions_by_migration_ids(pool, &mids)
                    .await?
                    .into_iter()
                    .collect();
            for pg in pages {
                let Some(mid) = pg
                    .migration_id
                    .as_deref()
                    .filter(|m| m.starts_with("mastercourse_"))
                else {
                    continue;
                };
                let raw = raw_map.get(mid).and_then(|o| o.as_deref());
                let restrictions = parse_mc_restrictions(raw);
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
                out.insert(pg.id, m);
            }
        }
        BlueprintStatus::None => {}
    }
    Ok(out)
}

const GRANULAR_MANAGE_COURSE_CONTENT: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

// ============================================================================
// GET /api/v1/{courses,groups}/:id/pages  (wiki_pages_api#index)
// ============================================================================

pub(crate) async fn index(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context_for(&call, kind, &raw_id, lang.as_deref(), true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let (can_read, can_view_unpublished, can_update_wiki, read_as_admin, is_teacher_or_public) = perm
        .ask(|p| {
            let w = p.wiki(wiki.id);
            let can_read = p.grants(w, me, "read");
            let can_view_unpub = p.grants(w, me, "view_unpublished_items");
            let can_update = p.grants(w, me, "update");
            let (rad, teacher_or_pub) = match &ctx {
                PageContext::Course(c) => {
                    let cp = &p.facts.courses[&canvas_policy::ids::CourseId(c.id)];
                    let rad = p.grants(cp, me, "read_as_admin");
                    let enrolled = me.is_some_and(|u| {
                        p.facts.enrollments.iter().any(|e| {
                            e.course == cp.id && e.user == u && !e.deleted()
                        })
                    });
                    let tp = if !enrolled {
                        true
                    } else {
                        [
                            "read_as_admin",
                            "manage_grades",
                            "manage_assignments_add",
                            "manage_assignments_edit",
                            "manage_assignments_delete",
                            "manage_course_content_add",
                            "manage_course_content_edit",
                            "manage_course_content_delete",
                        ]
                        .iter()
                        .any(|r| p.grants(cp, me, r))
                    };
                    (rad, tp)
                }
                PageContext::Group(_) => (false, true),
            };
            (can_read, can_view_unpub, can_update, rad, teacher_or_pub)
        })
        .await?;

    if !can_read {
        return Ok(unauthorized(&call));
    }
    if !is_pages_tab_enabled(call.ctx.app.db.default_pool(), &ctx, read_as_admin).await? {
        return Ok(tab_disabled_response(&call, &ctx));
    }

    let pool = call.ctx.app.db.default_pool();
    let mc_course_id = if let Some(c) = ctx.course() {
        (can_update_wiki && read_as_admin).then_some(c.id)
    } else {
        None
    };
    let visible_ids = if let Some(c) = ctx.course() {
        if !is_teacher_or_public {
            compute_da_visible_page_ids(pool, c.id, me.map(|u| u.0)).await?
        } else {
            None
        }
    } else {
        None
    };

    // SearchTermHelper.validate_search_term
    let search_pattern = if let Some(term) = call.params.get("search_term") {
        if term.trim().is_empty() {
            None
        } else if term.chars().count() < 2 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": [{
                        "field": "search_term",
                        "code": "invalid",
                        "message": "2 or more characters is required"
                    }]
                }),
            )));
        } else {
            let esc = term
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            Some(format!("%{esc}%"))
        }
    } else {
        None
    };

    let published = if call.params.has("published") {
        Some(call.params.boolean("published"))
    } else {
        None
    };
    let sort = match call.params.get("sort") {
        Some(s @ ("title" | "updated_at" | "created_at" | "todo_date")) => Some(s),
        _ => None,
    };
    let desc = call.params.get("order") == Some("desc");
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let include_body = includes.iter().any(|i| i == "body");

    let lq = ListQuery {
        wiki_id: wiki.id,
        published,
        can_view_unpublished,
        search_pattern,
        visible_ids,
        sort,
        desc,
    };
    let total = db::count_pages(pool, &lq).await?;
    let Some(pager) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let range = pager.range();
    let pages = db::list_pages(pool, &lq, pager.per_page, range.start as i64).await?;

    let page_ids: Vec<i64> = pages.iter().map(|p| p.id).collect();
    let page_asg_ids: Vec<i64> = pages.iter().filter_map(|p| p.assignment_id).collect();
    let asg_json = super::assignment_json::page_assignments_json(&call, &ctx, &page_asg_ids).await?;
    let pages_with_tags = if include_body { db::pages_with_module_tags(pool, &page_ids).await? } else { vec![] };
    let bce_enabled = perm.block_content_editor_enabled(&ctx).await?;
    let be_flag = perm
        .feature_enabled(ContextRef::Account(ctx.account_id()), "block_editor")
        .await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;

    let lookup_ids: Vec<i64> = if permanent_links {
        pages.iter().filter_map(|p| p.current_lookup_id).collect()
    } else {
        vec![]
    };
    let lookups = lookup_map(db::lookup_slugs(pool, &lookup_ids).await?);
    let block_editors: HashMap<i64, BlockEditorRow> = if bce_enabled || be_flag {
        db::find_block_editors(pool, &page_ids)
            .await?
            .into_iter()
            .map(|b| (b.context_id, b))
            .collect()
    } else {
        HashMap::new()
    };

    let user_ids: Vec<i64> = pages.iter().filter_map(|p| p.user_id).collect();
    let rows = load_serializer_rows(&call, &ctx, user_ids).await?;
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &page_ids).await?;
    let has_brand = if include_body {
        has_mobile_brand_overrides(&call, &ctx).await?
    } else {
        false
    };
    let mc_by_page: HashMap<i64, Map<String, Value>> = if let Some(cid) = mc_course_id {
        load_pages_mc_api_data(pool, cid, &pages).await?
    } else {
        HashMap::new()
    };
    let mut rewritten_bodies: HashMap<i64, Option<String>> = HashMap::new();
    if include_body {
        for pg in &pages {
            let has_be = block_editors.contains_key(&pg.id);
            if (bce_enabled && has_be) || (be_flag && has_be) {
                continue;
            }
            let locked = perm
                .ask(|p| {
                    p.facts
                        .wiki
                        .wiki_pages
                        .get(&pg.id)
                        .is_some_and(|wp| {
                            !matches!(
                                p.wiki_page_lock_info(wp, me, true, false),
                                canvas_policy::wiki_page::WikiPageLockInfo::Unlocked
                            )
                        })
                })
                .await?;
            if locked {
                continue;
            }
            let rw = super::json::resolve_page_body(
                &crate::user_content::Req::from(&call),
                ctx.context_type(),
                ctx.id(),
                pg.id,
                me.map(|u| u.0),
                has_brand,
                pg.body.as_deref(),
            )
            .await?;
            rewritten_bodies.insert(pg.id, rw);
        }
    }

    // `wiki_page_json` runs `context_module_action(user, context, :read)` for each unlocked page
    if let (PageContext::Course(c), Some(uid)) = (&ctx, me) {
        for pg in pages.iter().filter(|p| pages_with_tags.contains(&p.id)) {
            let locked = perm
                .ask(|p| {
                    p.facts.wiki.wiki_pages.get(&pg.id).is_some_and(|wp| {
                        !matches!(
                            p.wiki_page_lock_info(wp, me, true, false),
                            canvas_policy::wiki_page::WikiPageLockInfo::Unlocked
                        )
                    })
                })
                .await?;
            if !locked {
                crate::routes::discussions::module_action::context_module_action(
                    &call.ctx,
                    c.id,
                    uid.0,
                    &[("WikiPage", pg.id)],
                    crate::routes::discussions::module_action::ModuleAction::Read,
                )
                .await?;
            }
        }
    }

    let opts = PageJsonOpts {
        include_body,
        block_editor_flag: be_flag,
        block_content_editor_enabled: bce_enabled,
        permanent_page_links: permanent_links,
        has_brand_overrides: has_brand,

        deep_lock: None,
        rewritten_body: None,
        master_course_data: None,
    };

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let items = perm
        .ask(|p| {
            let to_local = crate::time_parse::to_local(&zone);
            canvas_serializers::locked_for::in_zone(to_local, || pages
                .iter()
                .map(|pg| {
                    let slug = pg
                        .current_lookup_id
                        .and_then(|lid| lookups.get(&lid))
                        .map(String::as_str);
                    let mut pg_opts = opts.clone();
                    pg_opts.master_course_data = mc_by_page.get(&pg.id).cloned();
                    if let Some(rw) = rewritten_bodies.get(&pg.id) {
                        pg_opts.rewritten_body = Some(rw.clone());
                    }
                    build_wiki_page_json(
                        &call,
                        &ctx,
                        &wiki,
                        pg,
                        slug,
                        block_editors.get(&pg.id),
                        p,
                        &rows,
                        pg_opts,
                    )
                    .map(|mut v| {
                        insert_assignment(&mut v, pg.assignment_id.and_then(|a| asg_json.get(&a)));
                        v
                    })
                })
                .collect::<Result<Vec<_>, Fallback>>())
        })
        .await??;
    let mut items = items;
    for (v, pg) in items.iter_mut().zip(pages.iter()) {
        insert_estimated_duration(pool, &ctx, v, pg.id).await?;
    }

    let base_url = format!("{}/api/v1/{}/{}/pages", call.origin, ctx.path_prefix(), ctx.id());
    let link = pager.link_header(&base_url, &call.params);
    call.log_index_access("pages", ctx.context_type(), ctx.id(), ctx.root_account_id()).await?;
    Ok(api::with_link(call.json(Value::Array(items)), &link))
}

// ============================================================================
// GET /api/v1/{courses,groups}/:id/{pages/:url_or_id, front_page}
// ============================================================================

pub(crate) async fn show(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    url_or_id: Option<String>,
    lang: Option<String>,
) -> Outcome {
    // `show_front_page` isn't one of `allow_public_horizon_access`'s actions
    let ctx = match load_context_for(&call, kind, &raw_id, lang.as_deref(), url_or_id.is_some()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let page = match &url_or_id {
        None => match wiki.get_front_page_url() {
            Some(fu) => find_wiki_page(pool, wiki.id, fu, permanent_links).await?,
            None => None,
        },
        Some(param) => find_wiki_page(pool, wiki.id, param, permanent_links).await?,
    };
    let Some(page) = page else {
        let msg = if url_or_id.is_none() {
            "No front page has been set"
        } else {
            "page not found"
        };
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": msg }),
        )));
    };

    if let Some(res) = check_da_single(&call, &ctx, &page, &mut perm).await? {
        return Ok(res);
    }

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[page.id]).await?;
    let can_read = perm
        .ask(|p| p.grants(p.wiki_page(page.id), me, "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let res = render_single_page(&call, &ctx, &wiki, &page, &mut perm).await?;
    // `log_asset_access(@page, "wiki", @wiki)`
    if let Some(uid) = me {
        use canvas_db::discussions_store as ddb;
        let pool = call.ctx.app.db.default_pool();
        let membership = match &ctx {
            PageContext::Course(c) => ddb::user_course_enrollment_feed(pool, c.id, uid.0).await?.map(|(_, t)| t),
            PageContext::Group(g) => {
                ddb::user_group_membership_uuid(pool, g.id, uid.0).await?.map(|_| "GroupMembership".to_string())
            }
        };
        ddb::log_asset_access(
            pool,
            uid.0,
            ctx.context_type(),
            ctx.id(),
            ctx.root_account_id(),
            &format!("wiki_page_{}", page.id),
            "wiki",
            &format!("wiki_{}", wiki.id),
            page.title.as_deref(),
            membership.as_deref(),
            call.ctx.clock.now_naive(),
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    Ok(res)
}

// ============================================================================
// POST /api/v1/{courses,groups}/:id/pages  (wiki_pages_api#create)
// ============================================================================

pub(crate) async fn create(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    // `wiki_page[assignment]` isn't a permitted page field (`get_update_params`), and
    // `assignment_params` is never applied, so the API ignores it
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let (can_create, can_publish, can_update_wiki, can_edit_todo) = perm
        .ask(|p| {
            let w = p.wiki(wiki.id);
            let create = me.is_some() && p.grants(w, me, "create_page");
            let pub_p = p.grants(w, me, "publish_page");
            let upd = p.grants(w, me, "update");
            let todo = match &ctx {
                PageContext::Course(c) => {
                    p.grants(&p.facts.courses[&canvas_policy::ids::CourseId(c.id)], me, "manage_course_content_edit")
                }
                PageContext::Group(g) => {
                    p.grants(&p.facts.group_facts.groups[&g.id], me, "manage_course_content_edit")
                }
            };
            (create, pub_p, upd, todo)
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    let initial_title = call
        .params
        .get("wiki_page[title]")
        .map(str::to_string);

    let default_state = if can_publish { "unpublished" } else { "active" };
    let default_roles = ctx
        .default_wiki_editing_roles()
        .unwrap_or_else(|| ctx.default_roles())
        .to_string();

    let draft = DraftPage {
        title: initial_title,
        body: None,
        workflow_state: default_state.to_string(),
        editing_roles: Some(default_roles),
        was_front_page: false,
        is_new: true,
        is_front_page_action: false,
        set_front_page: false,
        set_as_front_page: false,
    };

    perform_save(
        &call,
        &ctx,
        &wiki,
        None,
        draft,
        &mut perm,
        can_update_wiki,
        false,
        can_edit_todo,
    )
    .await
}

// ============================================================================
// PUT /api/v1/{courses,groups}/:id/{pages/:url_or_id, front_page}
// ============================================================================

pub(crate) async fn update(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    url_or_id: Option<String>,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    // `wiki_page[assignment]` isn't a permitted page field (`get_update_params`), and
    // `assignment_params` is never applied, so the API ignores it
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let is_front_action = url_or_id.is_none();
    let existing = match &url_or_id {
        None => match wiki.get_front_page_url() {
            Some(fu) => find_wiki_page(pool, wiki.id, fu, permanent_links).await?,
            None => None,
        },
        Some(param) => find_wiki_page(pool, wiki.id, param, permanent_links).await?,
    };

    if let Some(ref pg) = existing {
        if let Some(res) = check_da_single(&call, &ctx, pg, &mut perm).await? {
            return Ok(res);
        }
    }

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let page_ids: Vec<i64> = existing.iter().map(|p| p.id).collect();
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &page_ids).await?;

    let (can_do, can_update_wiki, can_update_page, can_publish, can_edit_todo) = perm
        .ask(|p| {
            let w = p.wiki(wiki.id);
            let upd_wiki = p.grants(w, me, "update");
            let pub_p = p.grants(w, me, "publish_page");
            let todo = match &ctx {
                PageContext::Course(c) => {
                    p.grants(&p.facts.courses[&canvas_policy::ids::CourseId(c.id)], me, "manage_course_content_edit")
                }
                PageContext::Group(g) => {
                    p.grants(&p.facts.group_facts.groups[&g.id], me, "manage_course_content_edit")
                }
            };
            match &existing {
                None => {
                    let create = me.is_some() && p.grants(w, me, "create_page");
                    (create, upd_wiki, false, pub_p, todo)
                }
                Some(pg) => {
                    let wp = p.wiki_page(pg.id);
                    let upd = p.grants(wp, me, "update");
                    let upd_c = p.grants(wp, me, "update_content");
                    (upd || upd_c, upd_wiki, upd, pub_p, todo)
                }
            }
        })
        .await?;

    if !can_do {
        return Ok(unauthorized(&call));
    }

    let draft = match &existing {
        None => {
            let init_url = url_or_id.clone();
            let init_title = init_url
                .as_deref()
                .map(crate::inflector::titleize);
            let mut state = if can_publish { "unpublished" } else { "active" }.to_string();
            let mut set_fp = false;
            let mut set_as_fp = false;
            if is_front_action {
                state = "active".to_string();
                set_fp = true;
                set_as_fp = true;
            }
            let default_roles = ctx
                .default_wiki_editing_roles()
                .unwrap_or_else(|| ctx.default_roles())
                .to_string();
            DraftPage {
                title: init_title,
                body: None,
                workflow_state: state,
                editing_roles: Some(default_roles),
                was_front_page: false,
                is_new: true,
                is_front_page_action: is_front_action,
                set_front_page: set_fp,
                set_as_front_page: set_as_fp,
            }
        }
        Some(pg) => {
            let eff_url = pg.url.as_deref().unwrap_or("");
            let was_fp = pg.workflow_state != "deleted"
                && wiki.get_front_page_url().is_some_and(|fu| fu == eff_url);
            DraftPage {
                title: pg.title.clone(),
                body: pg.body.clone(),
                workflow_state: pg.workflow_state.clone(),
                editing_roles: pg.editing_roles.clone(),
                was_front_page: was_fp,
                is_new: false,
                is_front_page_action: is_front_action,
                set_front_page: false,
                set_as_front_page: false,
            }
        }
    };

    perform_save(
        &call,
        &ctx,
        &wiki,
        existing.as_ref(),
        draft,
        &mut perm,
        can_update_wiki,
        can_update_page,
        can_edit_todo,
    )
    .await
}

struct DraftPage {
    title: Option<String>,
    body: Option<String>,
    workflow_state: String,
    editing_roles: Option<String>,
    was_front_page: bool,
    is_new: bool,
    is_front_page_action: bool,
    set_front_page: bool,
    set_as_front_page: bool,
}

#[allow(clippy::too_many_arguments)]
async fn perform_save(
    call: &Call,
    ctx: &PageContext,
    wiki: &WikiRow,
    existing: Option<&WikiPageRow>,
    mut draft: DraftPage,
    perm: &mut WikiPerm<'_>,
    can_update_wiki: bool,
    can_update_page: bool,
    can_edit_todo: bool,
) -> Outcome {
    let params = &call.params;
    // Broadcast notifications on notify_of_update
    // only `:updated_wiki_page`'s broadcast reads it, which needs the notification row
    let notify_of_update = params.has("wiki_page[notify_of_update]") && params.boolean("wiki_page[notify_of_update]");

    // Check scheduled publication feature & publish_at param
    let scheduled_pub_enabled = perm
        .feature_enabled(
            ContextRef::Account(ctx.root_account_id()),
            "scheduled_page_publication",
        )
        .await?;
    let publish_at_param = params.has("wiki_page[publish_at]");
    // `publish_at=` and `todo_date=` with a param: the attribute cast in `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let cast = |s: &str| crate::time_parse::ar_cast(&zone, s, call.ctx.clock.now_naive());
    let publish_at_val = if publish_at_param {
        params.get("wiki_page[publish_at]").and_then(cast)
    } else {
        existing.and_then(|p| p.publish_at)
    };

    let bce_enabled = perm.block_content_editor_enabled(ctx).await?;
    let be_flag = perm
        .feature_enabled(ContextRef::Account(ctx.account_id()), "block_editor")
        .await?;
    let allow_be = bce_enabled || be_flag;

    let mut allowed_fields: HashSet<&str> = HashSet::new();
    if draft.is_new {
        allowed_fields.insert("title");
        allowed_fields.insert("body");
        if allow_be {
            allowed_fields.insert("block_editor_attributes");
        }
    }

    // Parse workflow_state from published param
    let mut workflow_state: Option<&'static str> = None;
    if params.has("wiki_page[published]") {
        match params.value("wiki_page[published]") {
            Some(Param::Str(s)) if s.is_empty() => {}
            Some(Param::Null) => {
                workflow_state = Some("unpublished");
            }
            Some(v) => {
                let b = v.text().is_some_and(value_to_bool);
                workflow_state = Some(if b { "active" } else { "unpublished" });
            }
            None => {}
        }
    }

    // Parse editing_roles
    let mut parsed_roles: Option<Vec<String>> = None;
    if params.has("wiki_page[editing_roles]") {
        let raw = params.get("wiki_page[editing_roles]").unwrap_or("");
        // a horizon course's pages are always teacher-edited
        let roles: Vec<String> = if horizon(ctx) {
            vec!["teachers".to_string()]
        } else if raw.is_empty() {
            vec![]
        } else {
            raw.split(',').map(|r| r.trim().to_string()).collect()
        };
        let invalid = roles.iter().any(|r| !VALID_EDITING_ROLES.contains(&r.as_str()));
        if invalid || roles.is_empty() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                errors_json(&[("editing_roles", "The provided editing roles are invalid")]),
            )));
        }
        parsed_roles = Some(roles);
    }

    // Parse front_page
    if params.has("wiki_page[front_page]") {
        draft.set_as_front_page = params.boolean("wiki_page[front_page]") && !horizon(ctx);
        if draft.was_front_page != draft.set_as_front_page {
            draft.set_front_page = true;
        }
    }
    let change_front_page = draft.set_front_page;

    // Permission checks on fields (`get_update_params`)
    let mut rejected: Vec<(&str, &str)> = Vec::new();
    if can_update_wiki {
        allowed_fields.clear();
    } else {
        if let Some(ws) = workflow_state {
            if ws != draft.workflow_state && !allowed_fields.contains("published") {
                rejected.push((
                    "published",
                    "You are not allowed to update the published state of this wiki page",
                ));
            }
        }
        if let Some(ref roles) = parsed_roles {
            let existing_str = draft.editing_roles.as_deref().unwrap_or("");
            let existing_roles: Vec<&str> = if existing_str.is_empty() {
                vec![]
            } else {
                existing_str.split(',').collect()
            };
            let changed = existing_roles.iter().any(|r| !roles.iter().any(|nr| nr == r))
                || roles.iter().any(|r| !existing_roles.contains(&r.as_str()));
            if changed && !allowed_fields.contains("editing_roles") {
                rejected.push((
                    "editing_roles",
                    "You are not allowed to update the editing roles of this wiki page",
                ));
            }
        }
        if !can_update_page {
            allowed_fields.insert("body");
            if allow_be {
                allowed_fields.insert("block_editor_attributes");
            }
            if params.has("wiki_page[title]") && !allowed_fields.contains("title") {
                let new_title = params.get("wiki_page[title]");
                if new_title != draft.title.as_deref() {
                    rejected.push((
                        "title",
                        "You are not allowed to update the title of this wiki page",
                    ));
                }
            }
            if change_front_page && !can_update_wiki && !allowed_fields.contains("front_page") {
                rejected.push((
                    "front_page",
                    "You are not allowed to change the wiki front page",
                ));
            }
        }
    }

    if !rejected.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            errors_json(&rejected),
        )));
    }

    // Check valid front page
    if change_front_page || workflow_state.is_some() {
        let new_front_page = if change_front_page {
            draft.set_as_front_page
        } else {
            draft.was_front_page && (!draft.is_new || draft.is_front_page_action)
        };
        let new_ws = workflow_state.unwrap_or(&draft.workflow_state);
        if new_front_page && new_ws != "active" {
            let mut errs = Vec::new();
            let msg = "The front page cannot be unpublished";
            if change_front_page {
                errs.push(("front_page", msg));
            }
            if workflow_state.is_some() {
                errs.push(("published", msg));
            }
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                errors_json(&errs),
            )));
        }
    }

    // Apply allowed fields
    let field_allowed = |name: &str| allowed_fields.is_empty() || allowed_fields.contains(name);

    let title_assigned = field_allowed("title") && params.has("wiki_page[title]");
    let body_assigned = field_allowed("body") && params.has("wiki_page[body]");
    let new_title = if title_assigned {
        params.get("wiki_page[title]").map(str::to_string)
    } else {
        draft.title.clone()
    };

    let new_body = if body_assigned {
        let raw_body = params.get("wiki_page[body]");
        safe_incoming_html(&crate::user_content::Req::from(call), raw_body).await?
    } else {
        draft.body.clone()
    };

    let new_roles: Option<String> = if field_allowed("editing_roles") {
        parsed_roles
            .map(|r| r.join(","))
            .or_else(|| draft.editing_roles.clone())
    } else {
        draft.editing_roles.clone()
    };

    let mut new_ws = workflow_state
        .map(str::to_string)
        .unwrap_or_else(|| draft.workflow_state.clone());

    let mut new_publish_at = publish_at_val;
    let mut schedule_publication_at: Option<chrono::NaiveDateTime> = None;
    let publish_at_changed = match existing {
        Some(p) => p.publish_at != new_publish_at,
        None => new_publish_at.is_some(),
    };
    if existing.is_some_and(|p| p.workflow_state != new_ws) {
        // ScheduledPublication#process_publish_at clears publish_at on explicit state change
        new_publish_at = None;
    } else if publish_at_param && scheduled_pub_enabled && publish_at_changed {
        match new_publish_at {
            None => new_ws = "unpublished".to_string(),
            Some(dt) if dt > call.ctx.clock.now_naive() => {
                new_ws = "unpublished".to_string();
                schedule_publication_at = Some(dt);
            }
            Some(_) => new_ws = "active".to_string(),
        }
    }

    // assign_todo_date
    let mut new_todo_date = existing.and_then(|p| p.todo_date);
    if can_edit_todo {
        if let Some(raw_todo) = params.get("wiki_page[student_todo_at]") {
            new_todo_date = cast(raw_todo);
        }
        if params.has("wiki_page[student_planner_checkbox]")
            && !params.boolean("wiki_page[student_planner_checkbox]")
        {
            new_todo_date = None;
        }
    }

    // Block editor attributes
    let block_editor_input =
        // `permit(block_editor_attributes: [...])` drops anything but a hash
        if let Some(Param::Hash(map)) = (allow_be && field_allowed("block_editor_attributes"))
            .then(|| params.value("wiki_page[block_editor_attributes]"))
            .flatten()
        {
            let blocks_json = map.get("blocks")
                .filter(|v| !matches!(v, Param::Null))
                .map(|v| v.to_json().to_string());
            let time = map
                .get("time")
                .and_then(Param::text)
                .and_then(|s| s.parse::<i64>().ok());
            let version = map
                .get("version")
                .and_then(Param::text)
                .map(str::to_string);
            Some((time, version, blocks_json))
        } else {
            None
        };

    // Validate title (`validates_each :title`)
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;

    let mut final_title = new_title.unwrap_or_default();
    if final_title.trim().is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            errors_json(&[("title", "Title can't be blank")]),
        )));
    }
    if final_title.chars().count() > MAX_TITLE_LEN {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            errors_json(&[("title", "Title can't exceed 255 characters")]),
        )));
    }
    let base_url = crate::stringex::url_for(&final_title);
    if base_url.trim().is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            errors_json(&[(
                "title",
                "Title must contain at least one letter or number",
            )]),
        )));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let ucreq = crate::user_content::Req::from(call);
    // The response renders `api_user_content(body)`; check it before the write.
    super::json::resolve_page_body(
        &ucreq,
        ctx.context_type(),
        ctx.id(),
        existing.map_or(0, |pg| pg.id),
        me_id,
        false,
        new_body.as_deref(),
    )
    .await?;
    let body_changed = existing.is_none_or(|pg| pg.body.as_deref() != new_body.as_deref());
    let associations = if body_changed {
        Some(
            crate::user_content::plan_associations(
                &ucreq,
                new_body.as_deref(),
                &crate::user_content::Owner {
                    class: "WikiPage",
                    id: existing.map(|pg| pg.id),
                    context: Some((ctx.context_type(), ctx.id())),
                    root_account_id: Some(ctx.root_account_id()),
                    concern: None,
                },
                me_id,
            )
            .await?,
        )
    } else {
        None
    };
    let default_shard_id = if schedule_publication_at.is_some() {
        Some(canvas_db::default_shard_id(pool).await?)
    } else {
        None
    };
    // Resolve recipients before checking out the transaction connection.
    let audience = if notify_of_update {
        plan_updated_wiki_page(call, ctx, existing, &new_ws, now).await?
    } else {
        None
    };
    let mut mc_changed_cols: Vec<&'static str> = Vec::new();
    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;

    let duration = if horizon(ctx) {
        plan_duration(&mut tx, existing.map(|p| p.id), params.value("wiki_page[estimated_duration_attributes]")).await?
    } else {
        None
    };

    // `ensure_unique_title` (when permanent_page_links is OFF)
    if !permanent_links {
        if draft.is_new && final_title == "Front Page" {
            let baddies = db::find_front_page_baddies(&mut tx, ctx.context_type(), ctx.id()).await?;
            for (bid, burl) in baddies {
                let cased = to_cased_title(burl.as_deref().unwrap_or("page"));
                db::update_wiki_page_title_only(&mut tx, bid, &cased, now).await?;
            }
        }
        let Some(title) = unique_page_title(
            &mut tx,
            ctx.context_type(),
            ctx.id(),
            final_title,
            existing.map(|p| p.id),
        )
        .await?
        else {
            tx.rollback().await.ok();
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                errors_json(&[(
                    "title",
                    "A page with this title already exists. Please choose a different title.",
                )]),
            )));
        };
        final_title = title;
    }

    // `ensure_unique_url`
    let base_url = crate::stringex::url_for(&final_title);
    let exclude = existing.map(|p| p.id);
    let existing_urls =
        db::existing_urls_with_prefix(&mut tx, ctx.context_type(), ctx.id(), &base_url, exclude)
            .await?;
    let final_url = if existing_urls.iter().any(|u| u == &base_url) {
        let mut n = 2u32;
        loop {
            let candidate = format!("{base_url}-{n}");
            if !existing_urls.iter().any(|u| u == &candidate) {
                break candidate;
            }
            n += 1;
        }
    } else {
        base_url
    };

    // Only an existing page can broadcast. Its title and URL are now
    // final, and no page, version, duration or notification has been saved.
    let broadcast = audience
        .map(|a| a.render(&final_title, &final_url, new_body.as_deref()))
        .transpose()?;

    if let Some(pg) = existing {
        if pg.title.as_deref() != Some(final_title.as_str()) {
            mc_changed_cols.push("title");
        }
        if pg.body.as_deref() != new_body.as_deref() {
            mc_changed_cols.push("body");
        }
        if pg.url.as_deref() != Some(final_url.as_str()) {
            mc_changed_cols.push("url");
        }
        if pg.editing_roles.as_deref() != new_roles.as_deref() {
            mc_changed_cols.push("editing_roles");
        }
        if pg.workflow_state != new_ws {
            mc_changed_cols.push("workflow_state");
        }
        if pg.todo_date != new_todo_date {
            mc_changed_cols.push("todo_date");
        }
        if pg.publish_at != new_publish_at {
            mc_changed_cols.push("publish_at");
        }
        if let Some(msg) = crate::master_courses::check_child_write_restrictions(
            pool,
            pg.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::WikiPage,
            &mc_changed_cols,
        )
        .await?
        {
            tx.rollback().await.ok();
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                crate::master_courses::locked_error_active_model_json(&msg),
            )));
        }
    }

    // Determine `revised_at` and whether to create a `versions` row
    let (mut saved, should_version, title_changed) = match existing {
        None => {
            let inserted = db::insert_wiki_page(
                &mut tx,
                &NewWikiPage {
                    wiki_id: wiki.id,
                    context_type: ctx.context_type(),
                    context_id: ctx.id(),
                    root_account_id: ctx.root_account_id(),
                    title: &final_title,
                    url: &final_url,
                    body: new_body.as_deref(),
                    workflow_state: &new_ws,
                    user_id: me_id,
                    editing_roles: Some(new_roles.as_deref().unwrap_or_else(|| ctx.default_roles())),
                    protected_editing: false,
                    todo_date: new_todo_date,
                    publish_at: new_publish_at,
                    now,
                },
            )
            .await?;
            (inserted, true, true)
        }
        Some(pg) => {
            let title_changed = pg.title.as_deref() != Some(final_title.as_str());
            let body_changed = pg.body.as_deref() != new_body.as_deref();
            let ws_changed = pg.workflow_state != new_ws;
            let url_changed = pg.url.as_deref() != Some(final_url.as_str());
            let todo_changed = pg.todo_date != new_todo_date;
            let pub_at_changed = pg.publish_at != new_publish_at;

            let revised_at = if title_changed || body_changed || ws_changed || pg.revised_at.is_none() {
                Some(now)
            } else {
                pg.revised_at
            };
            // `simply_versioned` excludes workflow_state, editing_roles, notify_of_update, user_id, updated_at
            let worth_versioning = title_changed
                || body_changed
                || url_changed
                || todo_changed
                || pub_at_changed
                || pg.revised_at != revised_at
                || (ws_changed && pg.workflow_state == "deleted");

            let updated = db::update_wiki_page(
                &mut tx,
                &UpdateWikiPage {
                    id: pg.id,
                    title: &final_title,
                    url: &final_url,
                    body: new_body.as_deref(),
                    workflow_state: &new_ws,
                    user_id: me_id.or(pg.user_id),
                    editing_roles: new_roles.as_deref(),
                    revised_at,
                    todo_date: new_todo_date,
                    publish_at: new_publish_at,
                    now,
                },
            )
            .await?;
            (updated, worth_versioning, title_changed)
        }
    };

    if let Some(run_at) = schedule_publication_at {
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record("WikiPage", saved.id, "publish_if_scheduled")
                .sender(canvas_jobs::ruby::Sender::SelfObject),
        );
        let opts = canvas_jobs::ruby::RubyOptions {
            run_at: Some(run_at),
            shard_id: default_shard_id.and_then(canvas_jobs::ruby::shard_id_from_default),
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    // `after_save :create_lookup` (runs on create or title change)
    if title_changed {
        let lid = db::create_lookup(
            &mut tx,
            saved.id,
            ctx.context_type(),
            ctx.id(),
            ctx.root_account_id(),
            &final_url,
            now,
        )
        .await?;
        saved.current_lookup_id = Some(lid);
    }

    // `LinkedAttachmentHandler`'s after_save runs before `simply_versioned`'s, which
    // captures the associations it left
    if let Some(a) = &associations {
        a.apply(&ucreq, saved.id).await?;
    }
    if should_version {
        // an update's `attributes` list what it read or assigned before the save first
        let assigned = [("title", title_assigned), ("body", body_assigned)];
        let mut leading = vec!["wiki_id", "context_id", "context_type"];
        leading.extend(assigned.iter().filter(|a| a.1).map(|a| a.0));
        leading.extend(["user_id", "url", "publish_at"]);
        leading.extend(assigned.iter().filter(|a| !a.1).map(|a| a.0));
        leading.push("revised_at");
        let leading = if existing.is_some() { leading } else { vec![] };
        let yaml = super::json::page_version_yaml(&mut tx, &saved, existing.is_none(), &leading, &zone).await?;
        db::insert_version(&mut tx, saved.id, &yaml, now).await?;
    }

    // `block_editor_attributes`
    if let Some((time, version, blocks)) = block_editor_input {
        db::upsert_block_editor(
            &mut tx,
            saved.id,
            ctx.root_account_id(),
            time,
            version.as_deref(),
            blocks.as_deref(),
            now,
        )
        .await.map_err(|err| {
            let (_, cause) = crate::after_write::describe(&err, &err);
            content_service_rescue(cause)
        })?;
    }

    // `process_front_page`
    let mut updated_wiki = wiki.clone();
    let is_now_front = updated_wiki
        .get_front_page_url()
        .is_some_and(|fu| fu == final_url);
    if draft.set_front_page {
        if draft.set_as_front_page && !is_now_front {
            db::set_wiki_front_page(&mut tx, wiki.id, &final_url, saved.id, now).await?;
            updated_wiki.has_no_front_page = Some(false);
            updated_wiki.front_page_url = Some(final_url.clone());
        } else if !draft.set_as_front_page {
            db::unset_wiki_front_page(&mut tx, wiki.id, ctx.context_type(), ctx.id(), now).await?;
            updated_wiki.has_no_front_page = Some(true);
            updated_wiki.front_page_url = None;
        }
    } else if draft.was_front_page && !is_now_front {
        db::set_wiki_front_page(&mut tx, wiki.id, &final_url, saved.id, now).await?;
        updated_wiki.has_no_front_page = Some(false);
        updated_wiki.front_page_url = Some(final_url.clone());
    }

    db::touch_wiki_and_context(&mut tx, wiki.id, ctx.context_type(), ctx.id(), now).await?;
    if !draft.is_new {
        db::touch_context_modules_for_page(&mut tx, saved.id, now).await?;
    }
    if let Some(change) = duration {
        change.apply(&mut tx, saved.id, ctx.root_account_id(), now).await?;
    }

    tx.commit().await?;
    if let Some(pg) = existing {
        crate::master_courses::mark_downstream_if_child(
            pool,
            "WikiPage",
            saved.id,
            pg.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::WikiPage,
            &mc_changed_cols,
            false,
            now,
        )
        .await?;
    }
    // `@page.context_module_action(@current_user, @context, :contributed)`
    if let (PageContext::Course(c), Some(uid)) = (ctx, call.ctx.login.as_ref().map(|l| l.user.id)) {
        crate::routes::discussions::module_action::context_module_action(
            &call.ctx,
            c.id,
            uid,
            &[("WikiPage", saved.id)],
            crate::routes::discussions::module_action::ModuleAction::Contributed,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }

    // `log_asset_access(@page, "wiki", @wiki, "participate")`
    if let Some(uid) = call.ctx.login.as_ref().map(|l| l.user.id) {
        use canvas_db::discussions_store as ddb;
        let membership = match ctx {
            PageContext::Course(c) => ddb::user_course_enrollment_feed(pool, c.id, uid)
                .await
                .map_err(Fallback::after_write)?
                .map(|(_, t)| t),
            PageContext::Group(g) => ddb::user_group_membership_uuid(pool, g.id, uid)
                .await
                .map_err(Fallback::after_write)?
                .map(|_| "GroupMembership".to_string()),
        };
        ddb::log_asset_participate(
            pool,
            uid,
            ctx.context_type(),
            ctx.id(),
            ctx.root_account_id(),
            &format!("wiki_page_{}", saved.id),
            "wiki",
            &format!("wiki_{}", wiki.id),
            saved.title.as_deref(),
            membership.as_deref(),
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    // `broadcast_notifications` after the commit
    if let Some((notification, plan, root, rendered)) = &broadcast {
        canvas_db::notify_store::write(pool, notification, plan, "WikiPage", saved.id, Some(*root), rendered, now)
            .await.map_err(Fallback::after_write)?;
    }

    let mut perm = WikiPerm::load(call, ctx, wiki.id, &[saved.id]).await.map_err(Fallback::after_write)?;
    render_single_page(call, ctx, &updated_wiki, &saved, &mut perm)
        .await
        .map_err(crate::api::Fallback::after_write)
}

type WikiBroadcast = (
    canvas_db::notify_store::Notification,
    canvas_db::notify_store::Plan,
    i64,
    Vec<canvas_db::notify_store::Rendered>,
);

/// `WikiPage#ensure_unique_title`'s `to_cased_title`:
/// `string.gsub(/[^\w]+/, " ").gsub(/\b('?[a-z])/) { $1.capitalize }.strip`
fn to_cased_title(s: &str) -> String {
    let mut spaced = String::with_capacity(s.len());
    let mut prev_nonword = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            spaced.push(c);
            prev_nonword = false;
        } else if !prev_nonword {
            spaced.push(' ');
            prev_nonword = true;
        }
    }
    let mut out = String::with_capacity(spaced.len());
    let mut at_boundary = true;
    let chars: Vec<char> = spaced.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if at_boundary && c.is_ascii_lowercase() {
            out.push(c.to_ascii_uppercase());
            at_boundary = false;
        } else {
            out.push(c);
            at_boundary = !(c.is_ascii_alphanumeric() || c == '_');
        }
        i += 1;
    }
    out.trim().to_string()
}

/// `:updated_wiki_page`'s broadcast policy for a save with `notify_of_update`,
/// worked out before the write: `WikiPagePolicy#should_dispatch_updated_wiki_page?`,
/// `participants`, then each recipient's message.
async fn plan_updated_wiki_page(
    call: &Call,
    ctx: &PageContext,
    existing: Option<&WikiPageRow>,
    new_ws: &str,
    now: chrono::NaiveDateTime,
) -> Result<Option<WikiAudience>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // a new page or one created within the minute, or not published after the save
    let Some(page) = existing else { return Ok(None) };
    if new_ws != "active" || page.created_at >= now - chrono::Duration::minutes(1) {
        return Ok(None);
    }
    if canvas_db::notify_store::notification_by_name(pool, "Updated Wiki Page").await?.is_none() {
        return Ok(None);
    }
    let base = crate::notifications::base_url(&call.ctx);
    let (ctx_type, ctx_id, ctx_name, root_account_id, users, can_upd, locked_for_students) = match ctx {
        PageContext::Course(course) => {
            // `concluded?` and `unpublished?` stop the broadcast; `available?` gates participants
            if canvas_db::notify_store::course_concluded(pool, course.id, now).await?
                || course.workflow_state != "available"
            {
                return Ok(None);
            }
            let users = if page.only_visible_to_overrides || page.assignment_id.is_some() {
                canvas_db::notify_w21_rows::wiki_page_selective_participants(
                    pool,
                    course.id,
                    page.id,
                    page.assignment_id,
                )
                .await?
            } else {
                canvas_db::notify_store::course_participants_by_date(pool, course.id).await?
            };
            let can_upd = canvas_db::notify_w21_rows::wiki_can_update_user_ids(pool, course.id, &users).await?;
            let locked = canvas_db::notify_w21_rows::wiki_page_locked_for_students(
                pool,
                page.id,
                page.lock_at,
                page.unlock_at,
                page.publish_at,
                now,
            )
            .await?;
            (
                "Course",
                course.id,
                course.name.as_deref().unwrap_or("").to_string(),
                course.root_account_id,
                users,
                can_upd,
                locked,
            )
        }
        PageContext::Group(group) => {
            if group.workflow_state != "available" {
                return Ok(None);
            }
            if group.context_type.as_deref() == Some("Course")
                && let Some(cid) = group.context_id
                && (!canvas_db::notify_store::course_available(pool, cid).await?
                    || canvas_db::notify_store::course_concluded(pool, cid, now).await?)
            {
                return Ok(None);
            }
            let users = canvas_db::notify_w21_rows::group_accepted_user_ids(pool, group.id).await?;
            (
                "Group",
                group.id,
                group.name.as_deref().unwrap_or("").to_string(),
                group.root_account_id,
                users,
                std::collections::HashSet::new(),
                false,
            )
        }
    };
    let Some((n, plan)) = crate::notifications::plan(pool, "Updated Wiki Page", &users, root_account_id).await? else {
        return Ok(None);
    };
    Ok(Some(WikiAudience { n, plan, base, ctx_type, ctx_id, ctx_name, root_account_id, can_upd, locked_for_students }))
}

struct WikiAudience {
    n: canvas_db::notify_store::Notification,
    plan: canvas_db::notify_store::Plan,
    base: String,
    ctx_type: &'static str,
    ctx_id: i64,
    ctx_name: String,
    root_account_id: i64,
    can_upd: std::collections::HashSet<i64>,
    locked_for_students: bool,
}

impl WikiAudience {
    fn render(self, planned_title: &str, planned_url: &str, new_body: Option<&str>) -> Result<WikiBroadcast, Fallback> {
        let Self { n, plan, base, ctx_type, ctx_id, ctx_name, root_account_id, can_upd, locked_for_students } = self;
        // Render once for each audience before committing the page.
        let mut cache = [None, None];
        let mut rendered = Vec::with_capacity(plan.deliveries.len());
        for delivery in &plan.deliveries {
            let available = !locked_for_students || can_upd.contains(&delivery.user_id);
            let slot = &mut cache[usize::from(available)];
            if slot.is_none() {
                *slot = Some(crate::notifications_w21::updated_wiki_page_for_ctx(
                    &base, ctx_type, ctx_id, &ctx_name, planned_url, planned_title, new_body, available,
                )?);
            }
            rendered.push(slot.as_ref().expect("rendered for audience").clone());
        }
        Ok((n, plan, root_account_id, rendered))
    }
}

// ============================================================================
// DELETE /api/v1/{courses,groups}/:id/pages/:url_or_id  (wiki_pages_api#destroy)
// ============================================================================

pub(crate) async fn destroy(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    url_or_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let Some(page) = find_wiki_page(pool, wiki.id, &url_or_id, permanent_links).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "page not found" }),
        )));
    };
    if let Some(res) = check_da_single(&call, &ctx, &page, &mut perm).await? {
        return Ok(res);
    }

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[page.id]).await?;
    let can_delete = perm
        .ask(|p| p.grants(p.wiki_page(page.id), me, "delete"))
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }
    if crate::master_courses::is_editing_restricted(
        pool,
        page.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::WikiPage,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    let eff_url = page.url.as_deref().unwrap_or("");
    let was_front = page.workflow_state != "deleted"
        && wiki.get_front_page_url().is_some_and(|fu| fu == eff_url);
    if was_front {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            errors_json(&[("front_page", "The front page cannot be deleted")]),
        )));
    }

    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    // `has_many :versions, dependent: :destroy` runs in `before_destroy` inside `SoftDeletable#destroy`,
    // then `save!` runs `set_revised_at` + `simply_versioned_create_version` creating version #1.
    db::delete_versions_for_page(&mut tx, page.id).await?;
    let deleted = db::update_wiki_page(
        &mut tx,
        &UpdateWikiPage {
            id: page.id,
            title: page.title.as_deref().unwrap_or(""),
            url: page.url.as_deref().unwrap_or(""),
            body: page.body.as_deref(),
            workflow_state: "deleted",
            user_id: page.user_id,
            editing_roles: page.editing_roles.as_deref(),
            revised_at: Some(now),
            todo_date: page.todo_date,
            publish_at: page.publish_at,
            now,
        },
    )
    .await?;
    if !permanent_links {
        db::delete_lookups(&mut tx, deleted.id).await?;
    }
    let yaml = super::json::page_version_yaml(&mut tx, &deleted, false, &[], &zone).await?;
    db::insert_version(&mut tx, deleted.id, &yaml, now).await?;
    db::touch_wiki_and_context(&mut tx, wiki.id, ctx.context_type(), ctx.id(), now).await?;
    tx.commit().await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "WikiPage",
        deleted.id,
        page.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::WikiPage,
        &["workflow_state"],
        true,
        now,
    )
    .await?;

    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[deleted.id]).await.map_err(Fallback::after_write)?;
    render_single_page(&call, &ctx, &wiki, &deleted, &mut perm)
        .await
        .map_err(crate::api::Fallback::after_write)
}

// ============================================================================
// POST /api/v1/courses/:id/pages/:url_or_id/duplicate
// ============================================================================

pub(crate) async fn duplicate(
    call: Call,
    raw_id: String,
    url_or_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, ContextKind::Course, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let Some(page) = find_wiki_page(pool, wiki.id, &url_or_id, permanent_links).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "page not found" }),
        )));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[page.id]).await?;
    let can_create = perm
        .ask(|p| p.grants(p.wiki_page(page.id), me, "create"))
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }
    if page.workflow_state == "deleted" {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "cannot duplicate deleted page" }),
        )));
    }
    let now = call.ctx.clock.now_naive();
    let dup = duplicate_page_rows(&call, &ctx, &wiki, &page, None, now).await?;
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[dup.id]).await.map_err(Fallback::after_write)?;
    render_single_page(&call, &ctx, &wiki, &dup, &mut perm)
        .await
        .map_err(crate::api::Fallback::after_write)
}

/// `WikiPage#duplicate` and its `save!`: the copy (and its assignment's), its
/// lookup, block editor and version. Callers have authorized the copy.
pub(crate) async fn duplicate_page_rows(
    call: &Call,
    ctx: &PageContext,
    wiki: &WikiRow,
    page: &WikiPageRow,
    title: Option<String>,
    now: chrono::NaiveDateTime,
) -> Result<WikiPageRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let orig_title = page.title.as_deref().unwrap_or("");
    let copy_title = match title {
        Some(title) => title,
        None => compute_copy_title(pool, wiki.id, orig_title).await?,
    };
    let base_url = crate::stringex::url_for(&copy_title);

    // `result.assignment = assignment.duplicate(duplicate_wiki_page: false, copy_title:)`,
    // before the page is written so a fallback there leaves nothing behind
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let new_assignment = match page.assignment_id {
        Some(aid) => Some(
            crate::routes::assignments::duplicate_assignment(&call, ctx.id(), ctx.root_account_id(), aid, &copy_title, now).await?,
        ),
        None => None,
    };
    let mut tx = pool.begin().await.map_err(|e| Fallback::after_write(crate::api::raised::db_err(e)))?;
    let existing_urls =
        db::existing_urls_with_prefix(&mut tx, ctx.context_type(), ctx.id(), &base_url, None)
            .await?;
    let final_url = if existing_urls.iter().any(|u| u == &base_url) {
        let mut n = 2u32;
        loop {
            let cand = format!("{base_url}-{n}");
            if !existing_urls.iter().any(|u| u == &cand) {
                break cand;
            }
            n += 1;
        }
    } else {
        base_url
    };

    let mut dup = db::insert_wiki_page(
        &mut tx,
        &NewWikiPage {
            wiki_id: wiki.id,
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            root_account_id: ctx.root_account_id(),
            title: &copy_title,
            url: &final_url,
            body: page.body.as_deref(),
            workflow_state: "unpublished",
            user_id: page.user_id,
            editing_roles: page.editing_roles.as_deref(),
            protected_editing: page.protected_editing.unwrap_or(false),
            todo_date: page.todo_date,
            publish_at: None,
            now,
        },
    )
    .await?;

    let lid = db::create_lookup(
        &mut tx,
        dup.id,
        ctx.context_type(),
        ctx.id(),
        ctx.root_account_id(),
        &final_url,
        now,
    )
    .await?;
    dup.current_lookup_id = Some(lid);
    if let Some((aid, _)) = &new_assignment {
        db::set_wiki_page_assignment(&mut tx, dup.id, *aid).await?;
        dup.assignment_id = Some(*aid);
    }

    // Duplicate block_editor if present
    if let Some(be) = db::find_block_editors(pool, &[page.id]).await?.pop() {
        db::upsert_block_editor(
            &mut tx,
            dup.id,
            ctx.root_account_id(),
            be.time,
            be.editor_version.as_deref(),
            Some(&be.blocks),
            now,
        )
        .await?;
    }

    let yaml = super::json::page_version_yaml(&mut tx, &dup, true, &[], &zone).await?;
    db::insert_version(&mut tx, dup.id, &yaml, now).await?;
    if let Some((aid, Some(version))) = new_assignment {
        canvas_db::assignment_versions::insert_version(&mut tx, aid, &version, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    db::touch_wiki_and_context(&mut tx, wiki.id, ctx.context_type(), ctx.id(), now).await?;
    tx.commit().await?;
    Ok(dup)
}

/// `DuplicatingObjects#get_copy_title(self, "Copy", self.title)`.
async fn compute_copy_title(
    pool: &canvas_db::PgPool,
    wiki_id: i64,
    entity_title: &str,
) -> Result<String, Fallback> {
    let normalize = |s: &str| s.replace(' ', "-").to_lowercase();
    let norm = normalize(entity_title);
    let is_multiple_copy = if let Some(idx) = norm.rfind("copy-") {
        norm[idx + 5..].bytes().all(|b| b.is_ascii_digit())
    } else {
        false
    };
    let (potential_title, mut num_to_try) = if norm.ends_with("copy") || is_multiple_copy {
        let digits: String = norm
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let next = digits.parse::<u32>().map(|n| n + 1).unwrap_or(2);
        (entity_title.to_string(), next)
    } else {
        (format!("{entity_title} Copy"), 2)
    };
    let title_base = if is_multiple_copy {
        potential_title
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .to_string()
    } else {
        format!("{potential_title} ")
    };
    let search_prefix = &title_base[..title_base.len().saturating_sub(1)];
    let existing: HashSet<String> = db::titles_starting_with(pool, wiki_id, search_prefix)
        .await?
        .into_iter()
        .map(|t| normalize(&t))
        .collect();
    if !existing.contains(&normalize(&potential_title)) {
        return Ok(potential_title);
    }
    loop {
        let attempt = format!("{title_base}{num_to_try}");
        if !existing.contains(&normalize(&attempt)) {
            return Ok(attempt);
        }
        num_to_try += 1;
    }
}

// ============================================================================
// Revisions: GET .../revisions, GET .../revisions/{latest,:rev}, POST .../revisions/:rev
// ============================================================================

pub(crate) async fn revisions(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    url_or_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let Some(page) = find_wiki_page(pool, wiki.id, &url_or_id, permanent_links).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "page not found" }),
        )));
    };
    if let Some(res) = check_da_single(&call, &ctx, &page, &mut perm).await? {
        return Ok(res);
    }

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[page.id]).await?;
    let can_rev = perm
        .ask(|p| p.grants(p.wiki_page(page.id), me, "read_revisions"))
        .await?;
    if !can_rev {
        return Ok(unauthorized(&call));
    }

    let total = db::count_versions(pool, page.id).await?;
    let Some(pager) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let range = pager.range();
    let versions = db::list_versions(pool, page.id, pager.per_page, range.start as i64).await?;
    let latest = db::latest_version(pool, page.id).await?.and_then(|v| v.number);

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let mut decoded = Vec::with_capacity(versions.len());
    let mut user_ids = Vec::new();
    for v in &versions {
        let m = decode_version_yaml(v.yaml.as_deref(), &zone, call.ctx.clock.now_naive())?;
        if let Some(uid) = m.user_id {
            user_ids.push(uid);
        }
        decoded.push(m);
    }

    let rows = load_serializer_rows(&call, &ctx, user_ids).await?;
    let items = perm
        .ask(|p| {
            versions
                .iter()
                .zip(decoded.iter())
                .map(|(v, m)| build_revision_json(&call, &ctx, v, m, false, latest, p, &rows, None))
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;

    let eff_url = page.url.as_deref().unwrap_or(&url_or_id);
    let base_url = format!(
        "{}/api/v1/{}/{}/pages/{}/revisions",
        call.origin,
        ctx.path_prefix(),
        ctx.id(),
        eff_url
    );
    let link = pager.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(items)), &link))
}

pub(crate) async fn show_revision(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    url_or_id: String,
    revision_id: Option<String>,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let Some(page) = find_wiki_page(pool, wiki.id, &url_or_id, permanent_links).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "page not found" }),
        )));
    };
    if let Some(res) = check_da_single(&call, &ctx, &page, &mut perm).await? {
        return Ok(res);
    }

    let (permission, ver) = match &revision_id {
        Some(rev_str) => {
            let num = api::paginate::ruby_to_i(rev_str) as i32;
            let Some(v) = db::find_version(pool, page.id, num).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            ("read_revisions", v)
        }
        None => {
            let Some(v) = db::latest_version(pool, page.id).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            ("read", v)
        }
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[page.id]).await?;
    let allowed = perm
        .ask(|p| p.grants(p.wiki_page(page.id), me, permission))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let include_content = if call.params.has("summary") {
        !call.params.boolean("summary")
    } else {
        true
    };
    let latest = db::latest_version(pool, page.id).await?.and_then(|v| v.number);
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let model = decode_version_yaml(ver.yaml.as_deref(), &zone, call.ctx.clock.now_naive())?;
    let user_ids = model.user_id.into_iter().collect();
    let rows = load_serializer_rows(&call, &ctx, user_ids).await?;
    let content = if include_content {
        let has_brand = has_mobile_brand_overrides(&call, &ctx).await?;
        let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
        let ucreq = crate::user_content::Req::from(&call);
        super::json::resolve_page_body(&ucreq, ctx.context_type(), ctx.id(), page.id, viewer, has_brand, model.body.as_deref())
            .await?
    } else {
        None
    };
    let body = perm
        .ask(|p| {
            build_revision_json(
                &call,
                &ctx,
                &ver,
                &model,
                include_content,
                latest,
                p,
                &rows,
                content.clone(),
            )
        })
        .await??;
    Ok(call.json(body))
}

pub(crate) async fn revert(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    url_or_id: String,
    revision_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let Some(page) = find_wiki_page(pool, wiki.id, &url_or_id, permanent_links).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "page not found" }),
        )));
    };
    if let Some(res) = check_da_single(&call, &ctx, &page, &mut perm).await? {
        return Ok(res);
    }

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[page.id]).await?;
    let allowed = perm
        .ask(|p| {
            let wp = p.wiki_page(page.id);
            p.grants(wp, me, "read_revisions") && p.grants(wp, me, "update")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let rev_num = api::paginate::ruby_to_i(&revision_id) as i32;
    let Some(ver) = db::find_version(pool, page.id, rev_num).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let rev_model = decode_version_yaml(ver.yaml.as_deref(), &zone, call.ctx.clock.now_naive())?;
    let rev_title = rev_model.title.as_deref().unwrap_or("");
    let rev_url = crate::stringex::url_for(rev_title);
    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);

    let title_changed = page.title.as_deref() != Some(rev_title);
    let body_changed = page.body.as_deref() != rev_model.body.as_deref();
    let mut rev_changed_cols: Vec<&'static str> = Vec::new();
    if body_changed {
        rev_changed_cols.push("body");
    }
    if title_changed {
        rev_changed_cols.push("title");
    }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        page.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::WikiPage,
        &rev_changed_cols,
    )
    .await?
    {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_active_model_json(&msg),
        )));
    }

    let now = call.ctx.clock.now_naive();
    // `@page.saving_user = @current_user`: the save links the reverted body's files
    let ucreq = crate::user_content::Req::from(&call);
    let associations = if body_changed {
        let owner = crate::user_content::Owner {
            class: "WikiPage",
            id: Some(page.id),
            context: Some((ctx.context_type(), ctx.id())),
            root_account_id: Some(ctx.root_account_id()),
            concern: None,
        };
        Some(crate::user_content::plan_associations(&ucreq, rev_model.body.as_deref(), &owner, me_id).await?)
    } else {
        None
    };
    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    let existing_urls =
        db::existing_urls_with_prefix(&mut tx, ctx.context_type(), ctx.id(), &rev_url, Some(page.id))
            .await?;
    let final_url = if existing_urls.iter().any(|u| u == &rev_url) {
        let mut n = 2u32;
        loop {
            let cand = format!("{rev_url}-{n}");
            if !existing_urls.iter().any(|u| u == &cand) {
                break cand;
            }
            n += 1;
        }
    } else {
        rev_url
    };

    let title_changed = page.title.as_deref() != Some(rev_title);
    let body_changed = page.body.as_deref() != rev_model.body.as_deref();
    let revised_at = if title_changed || body_changed || page.revised_at.is_none() {
        Some(now)
    } else {
        page.revised_at
    };

    let mut saved = db::update_wiki_page(
        &mut tx,
        &UpdateWikiPage {
            id: page.id,
            title: rev_title,
            url: &final_url,
            body: rev_model.body.as_deref(),
            workflow_state: &page.workflow_state,
            user_id: me_id.or(page.user_id),
            editing_roles: page.editing_roles.as_deref(),
            revised_at,
            todo_date: page.todo_date,
            publish_at: page.publish_at,
            now,
        },
    )
    .await?;

    if title_changed {
        let lid = db::create_lookup(
            &mut tx,
            saved.id,
            ctx.context_type(),
            ctx.id(),
            ctx.root_account_id(),
            &final_url,
            now,
        )
        .await?;
        saved.current_lookup_id = Some(lid);
    }

    let worth_versioning = title_changed
        || body_changed
        || page.url.as_deref() != Some(final_url.as_str())
        || page.revised_at != revised_at;
    if let Some(a) = &associations {
        a.apply(&ucreq, saved.id).await?;
    }
    let new_ver = if worth_versioning {
        let yaml = super::json::page_version_yaml(&mut tx, &saved, false, &[], &zone).await?;
        db::insert_version(&mut tx, saved.id, &yaml, now).await?
    } else {
        db::latest_version(pool, saved.id)
            .await?
            .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'model' for nil".into()))?
    };

    db::touch_wiki_and_context(&mut tx, wiki.id, ctx.context_type(), ctx.id(), now).await?;
    tx.commit().await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "WikiPage",
        saved.id,
        page.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::WikiPage,
        &rev_changed_cols,
        false,
        now,
    )
    .await?;

    let model = decode_version_yaml(new_ver.yaml.as_deref(), &zone, now).map_err(Fallback::after_write)?;
    let user_ids = model.user_id.into_iter().collect();
    let rows = load_serializer_rows(&call, &ctx, user_ids).await?;
    let has_brand = has_mobile_brand_overrides(&call, &ctx).await?;
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let content = super::json::resolve_page_body(&ucreq, ctx.context_type(), ctx.id(), saved.id, viewer, has_brand, model.body.as_deref())
        .await
        .map_err(Fallback::after_write)?;
    let body = perm
        .ask(|p| {
            build_revision_json(
                &call,
                &ctx,
                &new_ver,
                &model,
                true,
                new_ver.number,
                p,
                &rows,
                content.clone(),
            ).map_err(Fallback::after_write)
        })
        .await??;
    Ok(call.json(body))
}

// ============================================================================
// GET /api/v1/{courses,groups}/:id/page_title_availability
// ============================================================================

pub(crate) async fn check_title_availability(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let wiki = ensure_wiki(&call, &ctx).await?;
    let mut perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    if !permanent_links {
        return Ok(call.error(ApiError::NotFound));
    }
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let (can_read, read_as_admin) = perm
        .ask(|p| {
            let can_read = p.grants(p.wiki(wiki.id), me, "read");
            let rad = ctx.course().is_some_and(|c| {
                p.grants(&p.facts.courses[&canvas_policy::ids::CourseId(c.id)], me, "read_as_admin")
            });
            (can_read, rad)
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    if !is_pages_tab_enabled(call.ctx.app.db.default_pool(), &ctx, read_as_admin).await? {
        return Ok(tab_disabled_response(&call, &ctx));
    }
    let Some(title) = call.params.get("title").filter(|t| !t.trim().is_empty()) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "title is missing" }] }),
        )));
    };
    // `where.not(id: params[:current_page_id].presence)`: an id no page has
    // (`abc`, past i64) excludes nothing
    let exclude_id = call
        .params
        .get("current_page_id")
        .filter(|s| !s.trim().is_empty())
        .and_then(crate::api::find::where_id);
    let pool = call.ctx.app.db.default_pool();
    let conflict = db::check_title_conflict(pool, wiki.id, title, exclude_id).await?;
    Ok(call.json(json!({ "conflict": conflict })))
}

// ============================================================================
// POST /api/v1/courses/:course_id/pages/:url_or_id/accessibility/scan
// ============================================================================

pub(crate) async fn accessibility_scan(
    call: Call,
    raw_id: String,
    url_or_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, ContextKind::Course, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let Some(page) = find_wiki_page(pool, wiki.id, &url_or_id, permanent_links).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "page not found" }),
        )));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = perm;
    let can_manage = perm
        .ask(|p| {
            let c = &p.facts.courses[&canvas_policy::ids::CourseId(course.id)];
            GRANULAR_MANAGE_COURSE_CONTENT
                .iter()
                .any(|r| p.grants(c, me, r))
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    // @context.a11y_checker_enabled?
    let acct_a11y = perm
        .feature_enabled(ContextRef::Account(course.account_id), "a11y_checker")
        .await?;
    let eap = perm
        .feature_enabled(ContextRef::Course(course.id), "a11y_checker_eap")
        .await?;
    let ga1 = perm
        .feature_enabled(ContextRef::Account(course.account_id), "a11y_checker_ga1")
        .await?;
    if !((acct_a11y && eap) || ga1) {
        return Ok(unauthorized(&call));
    }

    let body_html = page.body.as_deref().unwrap_or("");
    let now = call.ctx.clock.now_naive();
    let checked = if body_html.len() > MAX_A11Y_HTML_SIZE {
        Vec::new()
    } else {
        match canvas_a11y::check_content(body_html) {
            Ok(c) => c,
            Err(u) => {
                let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
                db::upsert_page_a11y_scan(&mut tx, course.id, course.root_account_id, &page, now).await?;
                tx.commit().await.map_err(Fallback::after_write)?;
                return Err(crate::routes::accessibility::check_raised(u));
            }
        }
    };
    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    let scan = db::upsert_page_a11y_scan(&mut tx, course.id, course.root_account_id, &page, now).await?;

    let (final_scan, issues) = if body_html.len() > MAX_A11Y_HTML_SIZE {
        let msg = "This content is too large to check. HTML body must not be greater than 125 KB.";
        let s = db::finish_page_a11y_scan(&mut tx, scan.id, "failed", 0, Some(msg), now).await?;
        (s, vec![])
    } else {
        db::delete_rescannable_issues(&mut tx, scan.id).await?;
        let ga2 = perm
            .feature_enabled(ContextRef::Account(perm.site_admin), "a11y_checker_ga2_features")
            .await?;
        if ga2 && !checked.is_empty() {
            let limit: i64 = canvas_db::settings::get(pool, "a11y_checker_course_issue_limit")
                .await?
                .and_then(|v| v.parse().ok())
                .unwrap_or(2500);
            let active = db::count_active_course_a11y_issues(&mut tx, course.id).await?;
            if active + (checked.len() as i64) > limit {
                let s = db::finish_page_a11y_scan(
                    &mut tx,
                    scan.id,
                    "failed",
                    0,
                    Some("issue_limit_reached"),
                    now,
                )
                .await?;
                tx.commit().await?;
                return Ok(call.json(a11y_scan_json(&s, &page, &[]).map_err(Fallback::after_write)?));
            }
        }
        if let Some(report) = crate::routes::accessibility::path_error(pool, course.id, scan.id, &checked, now).await? {
            let s = db::finish_page_a11y_scan(
                &mut tx,
                scan.id,
                "failed",
                0,
                Some(&report),
                now,
            )
            .await?;
            tx.commit().await?;
            return Ok(call.json(a11y_scan_json(&s, &page, &[]).map_err(Fallback::after_write)?));
        }
        for iss in &checked {
            let meta = json!({ "element": iss.element, "form": iss.form }).to_string();
            db::insert_page_a11y_issue(
                &mut tx,
                scan.id,
                course.id,
                course.root_account_id,
                page.id,
                iss.rule_id,
                &iss.path,
                &meta,
                now,
            )
            .await?;
        }
        let s = db::finish_page_a11y_scan(
            &mut tx,
            scan.id,
            "completed",
            checked.len() as i32,
            None,
            now,
        )
        .await?;
        let active_issues = db::list_active_scan_issues(&mut tx, scan.id).await?;
        (s, active_issues)
    };

    tx.commit().await?;
    Ok(call.json(a11y_scan_json(&final_scan, &page, &issues).map_err(Fallback::after_write)?))
}

// ============================================================================
// POST /api/v1/courses/:course_id/pages/:url_or_id/accessibility/queue_scan
// ============================================================================

pub(crate) async fn accessibility_queue_scan(
    call: Call,
    raw_id: String,
    url_or_id: String,
    lang: Option<String>,
) -> Outcome {
    let ctx = match load_context(&call, ContextKind::Course, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let wiki = ensure_wiki(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let perm = WikiPerm::load(&call, &ctx, wiki.id, &[]).await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;
    let Some(page) = find_wiki_page(pool, wiki.id, &url_or_id, permanent_links).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "page not found" }),
        )));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = perm;
    let can_manage = perm
        .ask(|p| {
            let c = &p.facts.courses[&canvas_policy::ids::CourseId(course.id)];
            GRANULAR_MANAGE_COURSE_CONTENT
                .iter()
                .any(|r| p.grants(c, me, r))
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let acct_a11y = perm
        .feature_enabled(ContextRef::Account(course.account_id), "a11y_checker")
        .await?;
    let eap = perm
        .feature_enabled(ContextRef::Course(course.id), "a11y_checker_eap")
        .await?;
    let ga1 = perm
        .feature_enabled(ContextRef::Account(course.account_id), "a11y_checker_ga1")
        .await?;
    if !((acct_a11y && eap) || ga1) {
        return Ok(unauthorized(&call));
    }

    // `find_queued_or_in_progress_scan`
    if let Some(scan) = db::find_queued_or_in_progress_a11y_scan(pool, page.id).await? {
        return Ok(call.json(a11y_scan_json(&scan, &page, &[])?));
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let mut conn = pool.acquire().await?;
    let scan = db::upsert_queued_page_a11y_scan(
        &mut conn,
        course.id,
        course.root_account_id,
        &page,
        now,
    )
    .await?;

    let acct_gid = default_shard * canvas_core::id::IDS_PER_SHARD + course.account_id;
    let page_gid = default_shard * canvas_core::id::IDS_PER_SHARD + page.id;
    let pm = canvas_jobs::ruby::PerformableMethod::on_object(
        "Accessibility::ResourceScannerService",
        vec![(
            canvas_core::yaml::RubyValue::Str("resource".into()),
            canvas_core::yaml::RubyValue::ActiveRecord {
                class: "WikiPage".into(),
                id: page.id,
            },
        )],
        "scan_resource",
    )
    .kwarg(
        "scan",
        canvas_core::yaml::RubyValue::ActiveRecord {
            class: "AccessibilityResourceScan".into(),
            id: scan.id,
        },
    )
    .sender(if call.ctx.app.test_mode {
        canvas_jobs::ruby::Sender::SelfObject
    } else {
        canvas_jobs::ruby::Sender::Bypass
    });
    let opts = canvas_jobs::ruby::RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        strand: canvas_jobs::queue::Strand::N(
            "resource_accessibility_scan".into(),
            Some(acct_gid.to_string()),
        ),
        singleton: Some(format!("resource_accessibility_scan_{page_gid}_wiki_page")),
        shard_id,
        ..Default::default()
    };
    canvas_jobs::ruby::enqueue(
        &mut conn,
        &canvas_jobs::ruby::RubyJob::PerformableMethod(pm),
        &opts,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    Ok(call.json(a11y_scan_json(&scan, &page, &[]).map_err(Fallback::after_write)?))
}

// ============================================================================
// POST /api/v1/{courses,groups}/:id/pages_ai/alt_text
// ============================================================================

pub(crate) async fn ai_generate_alt_text(
    call: Call,
    kind: ContextKind,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = crate::routes::courses::require_user(&call)? {
        return Ok(res);
    }
    let ctx = match load_context(&call, kind, &raw_id, lang.as_deref()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = WikiPerm::load(&call, &ctx, 0, &[]).await?;
    let can_manage = perm
        .ask(|p| match &ctx {
            PageContext::Course(c) => {
                let c = &p.facts.courses[&canvas_policy::ids::CourseId(c.id)];
                GRANULAR_MANAGE_COURSE_CONTENT.iter().any(|r| p.grants(c, me, r))
            }
            PageContext::Group(g) => {
                let g = &p.facts.group_facts.groups[&g.id];
                GRANULAR_MANAGE_COURSE_CONTENT.iter().any(|r| p.grants(g, me, r))
            }
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let site_flag = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "block_content_editor_ai_alt_text")
        .await?;
    let bce_enabled = if site_flag {
        match &ctx {
            PageContext::Course(c) => {
                perm.feature_enabled(ContextRef::Account(c.account_id), "block_content_editor").await?
                    && perm.feature_enabled(ContextRef::Course(c.id), "block_content_editor_eap").await?
            }
            PageContext::Group(g) => {
                if g.context_type.as_deref() == Some("Course") {
                    if let Some(cid) = g.context_id {
                        if let Some(c) = db::find_course(call.ctx.app.db.default_pool(), cid).await? {
                            perm.feature_enabled(ContextRef::Account(c.account_id), "block_content_editor").await?
                                && perm.feature_enabled(ContextRef::Course(c.id), "block_content_editor_eap").await?
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
        }
    } else {
        false
    };
    if !bce_enabled {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "error": "The feature is not available" }),
        )));
    }
    // `CedarClient.enabled?` is unconditionally `false` in OSS Canvas (`lib/cedar_client.rb`).
    Ok(call.error(ApiError::Json(
        StatusCode::FORBIDDEN,
        json!({ "error": "AI client is not available" }),
    )))
}

fn a11y_scan_json(
    scan: &db::A11yScanRow,
    page: &WikiPageRow,
    issues: &[db::A11yIssueRow],
) -> Result<Value, Fallback> {
    let completed = scan.workflow_state == "completed";
    let mut issue_vals = Vec::new();
    if completed {
        for iss in issues {
            let meta = super::json::stored_json(&iss.metadata)?;
            let rule = a11y_rules::RULES.iter().find(|r| r.id == iss.rule_type);
            let why = match rule.and_then(|r| r.why.as_ref()) {
                None => Value::Null,
                Some(a11y_rules::Text::One(s)) => json!(s),
                Some(a11y_rules::Text::Many(v)) => json!(v),
            };
            issue_vals.push(json!({
                "id": iss.id,
                "rule_id": iss.rule_type,
                "element": meta.get("element").cloned().unwrap_or(Value::Null),
                "display_name": rule.and_then(|r| r.display_name),
                "message": rule.and_then(|r| r.message),
                "why": why,
                "path": iss.node_path,
                "issue_url": rule.and_then(|r| r.link),
                "form": meta.get("form").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    let mut h = Map::new();
    h.insert("id".into(), json!(scan.id));
    h.insert("resource_id".into(), json!(page.id));
    h.insert("resource_type".into(), json!("WikiPage"));
    h.insert("resource_name".into(), json!(scan.resource_name));
    h.insert("resource_workflow_state".into(), json!(scan.resource_workflow_state));
    h.insert(
        "resource_updated_at".into(),
        json!(scan.resource_updated_at.map(iso8601).unwrap_or_default()),
    );
    h.insert(
        "resource_url".into(),
        json!(format!("/courses/{}/pages/{}", scan.course_id, page.id)),
    );
    h.insert("resource_scan_path".into(), Value::Null);
    h.insert("workflow_state".into(), json!(scan.workflow_state));
    h.insert(
        "error_message".into(),
        json!(scan.error_message.as_deref().unwrap_or("")),
    );
    h.insert("issue_count".into(), json!(if completed { scan.issue_count } else { 0 }));
    h.insert("issues".into(), Value::Array(issue_vals));
    Ok(Value::Object(h))
}

// ============================================================================
// Helpers
// ============================================================================

/// Compute student/observer visible wiki page IDs for `WikiPages::ScopedToUser`.
/// Returns `Ok(None)` when no filtering applies (public user or observer with no observees).
async fn compute_da_visible_page_ids(
    pool: &canvas_db::PgPool,
    course_id: i64,
    user_id: Option<i64>,
) -> Result<Option<Vec<i64>>, Fallback> {
    let Some(uid) = user_id else {
        return Ok(None);
    };
    let user_ids = if db::user_has_been_observer(pool, course_id, uid).await? {
        let obs = db::observed_student_ids(pool, course_id, uid).await?;
        if obs.is_empty() {
            return Ok(None);
        }
        let mut ids = Vec::with_capacity(obs.len() + 1);
        ids.push(uid);
        ids.extend(obs);
        ids
    } else {
        vec![uid]
    };
    Ok(Some(
        db::visible_wiki_page_ids_for_students(pool, course_id, &user_ids).await?,
    ))
}

async fn check_da_single(
    call: &Call,
    ctx: &PageContext,
    page: &WikiPageRow,
    perm: &mut WikiPerm<'_>,
) -> Result<Option<Response>, Fallback> {
    let Some(c) = ctx.course() else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    if db::wiki_page_visible_to_everyone(
        pool,
        page.id,
        page.only_visible_to_overrides,
        page.assignment_id,
    )
    .await?
    {
        return Ok(None);
    }
    let Some(me) = call.ctx.login.as_ref().map(|l| UserId(l.user.id)) else {
        return Ok(Some(unauthorized(call)));
    };
    let is_teacher_or_pub = perm
        .ask(|p| {
            let cp = &p.facts.courses[&canvas_policy::ids::CourseId(c.id)];
            let enrolled = p
                .facts
                .enrollments
                .iter()
                .any(|e| e.course == cp.id && e.user == me && !e.deleted());
            if !enrolled {
                return true;
            }
            [
                "read_as_admin",
                "manage_grades",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
                "manage_course_content_add",
                "manage_course_content_edit",
                "manage_course_content_delete",
            ]
            .iter()
            .any(|r| p.grants(cp, Some(me), r))
        })
        .await?;
    if is_teacher_or_pub {
        return Ok(None);
    }
    let user_ids = if db::user_has_been_observer(pool, c.id, me.0).await? {
        let obs = db::observed_student_ids(pool, c.id, me.0).await?;
        if obs.is_empty() {
            return Ok(None);
        }
        let mut ids = Vec::with_capacity(obs.len() + 1);
        ids.push(me.0);
        ids.extend(obs);
        ids
    } else {
        vec![me.0]
    };
    let visible = db::is_wiki_page_visible_to_students(
        pool,
        c.id,
        &user_ids,
        page.id,
        page.assignment_id,
    )
    .await?;
    if !visible {
        return Ok(Some(unauthorized(call)));
    }
    Ok(None)
}

async fn render_single_page(
    call: &Call,
    ctx: &PageContext,
    wiki: &WikiRow,
    page: &WikiPageRow,
    perm: &mut WikiPerm<'_>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let page_asg_ids: Vec<i64> = page.assignment_id.into_iter().collect();
    let asg_json = super::assignment_json::page_assignments_json(call, ctx, &page_asg_ids).await?;
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let lock = perm
        .ask(|p| p.facts.wiki.wiki_pages.get(&page.id).map(|wp| p.wiki_page_lock_info(wp, me, true, false)))
        .await?
        .unwrap_or(canvas_policy::wiki_page::WikiPageLockInfo::Unlocked);
    let page_is_locked = lock != canvas_policy::wiki_page::WikiPageLockInfo::Unlocked;
    // `available_for?` creates the user's progression even without a deep check
    use canvas_policy::wiki_page::WikiPageLockInfo as L;
    if let (L::Module { .. } | L::NeedsEvaluation, Some(uid)) = (&lock, me) {
        let lf = &perm.facts.wiki.module_locks;
        crate::routes::modules::progression::item_locked(&call.ctx, lf, "WikiPage", page.id, uid.0, false).await?;
    }
    if !page_is_locked {
        if let PageContext::Course(c) = ctx {
            if let Some(uid) = call.ctx.login.as_ref().map(|l| l.user.id) {
                crate::routes::discussions::module_action::context_module_action(
                    &call.ctx,
                    c.id,
                    uid,
                    &[("WikiPage", page.id)],
                    crate::routes::discussions::module_action::ModuleAction::Read,
                )
                .await?;
            }
        }
    }
    // `@context.account.horizon_block_content_editor?` needs `ContentServiceClient.enabled?`,
    // which is false in this Canvas, so `block_editor_data` is never read
    let bce_enabled = perm.block_content_editor_enabled(ctx).await?;
    let be_flag = perm
        .feature_enabled(ContextRef::Account(ctx.account_id()), "block_editor")
        .await?;
    let permanent_links = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "permanent_page_links")
        .await?;

    let lookup_slug = if permanent_links {
        if let Some(lid) = page.current_lookup_id {
            db::lookup_slugs(pool, &[lid]).await?.pop().map(|(_, s)| s)
        } else {
            None
        }
    } else {
        None
    };
    let be = if bce_enabled || be_flag {
        db::find_block_editors(pool, &[page.id]).await?.pop()
    } else {
        None
    };

    let user_ids = page.user_id.into_iter().collect();
    let rows = load_serializer_rows(call, ctx, user_ids).await?;
    let has_brand = has_mobile_brand_overrides(call, ctx).await?;
    let rewritten_body = if !page_is_locked && !(bce_enabled && be.is_some()) && !(be_flag && be.is_some()) {
        Some(
            super::json::resolve_page_body(
                &crate::user_content::Req::from(call),
                ctx.context_type(),
                ctx.id(),
                page.id,
                me.map(|u| u.0),
                has_brand,
                page.body.as_deref(),
            )
            .await?,
        )
    } else {
        None
    };
    let opts = PageJsonOpts {
        include_body: true,
        block_editor_flag: be_flag,
        block_content_editor_enabled: bce_enabled,
        permanent_page_links: permanent_links,
        has_brand_overrides: has_brand,

        deep_lock: None,
        rewritten_body,
        master_course_data: None,
    };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let body = perm
        .ask(|p| {
            canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
                build_wiki_page_json(
                    call,
                    ctx,
                    wiki,
                    page,
                    lookup_slug.as_deref(),
                    be.as_ref(),
                    p,
                    &rows,
                    opts.clone(),
                )
            })
        })
        .await??;
    let mut body = body;
    insert_assignment(&mut body, page.assignment_id.and_then(|a| asg_json.get(&a)));
    insert_estimated_duration(pool, ctx, &mut body, page.id).await?;
    Ok(call.json(body))
}

fn horizon(ctx: &PageContext) -> bool {
    ctx.course().is_some_and(|c| c.horizon_course)
}

/// `hash["estimated_duration"]` for a horizon course page, last in `wiki_page_json`.
pub(super) async fn insert_estimated_duration(pool: &canvas_db::PgPool, ctx: &PageContext, page_json: &mut Value, page_id: i64) -> Result<(), Fallback> {
    if !horizon(ctx) {
        return Ok(());
    }
    if let (Some(obj), Some((id, secs, created, updated))) =
        (page_json.as_object_mut(), db::wiki_page_estimated_duration(pool, page_id).await?)
    {
        obj.insert(
            "estimated_duration".into(),
            json!({ "id": id, "duration": secs, "created_at": opt_time(Some(created)), "updated_at": opt_time(Some(updated)) }),
        );
    }
    Ok(())
}

/// `hash["assignment"] = ...` in `wiki_page_json`.
fn insert_assignment(page_json: &mut Value, assignment: Option<&Value>) {
    if let (Some(obj), Some(a)) = (page_json.as_object_mut(), assignment) {
        obj.insert("assignment".into(), a.clone());
    }
}

/// `WikiPage#ensure_unique_title`. A duplicate title ending in -digits fails validation.
pub(crate) async fn unique_page_title(
    conn: &mut canvas_db::PgConnection,
    context_type: &str,
    context_id: i64,
    title: String,
    exclude: Option<i64>,
) -> Result<Option<String>, canvas_db::Error> {
    if !db::existing_title_match(conn, context_type, context_id, &title, exclude).await? {
        return Ok(Some(title));
    }
    if ends_with_dash_digits(&title) {
        return Ok(None);
    }
    let mut n = 2u32;
    loop {
        let suffix = format!("-{n}");
        let prefix: String = title.chars().take(MAX_TITLE_LEN.saturating_sub(suffix.len())).collect();
        let candidate = format!("{prefix}{suffix}");
        if !db::existing_title_match(conn, context_type, context_id, &candidate, exclude).await? {
            return Ok(Some(candidate));
        }
        n += 1;
    }
}

fn ends_with_dash_digits(s: &str) -> bool {
    let Some(pos) = s.rfind('-') else {
        return false;
    };
    let tail = &s[pos + 1..];
    !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())
}

/// The OSS controller's create/update rescue refers to an exception in a
/// plugin that isn't shipped. Ruby raises NameError with the original cause.
fn content_service_rescue(cause: String) -> Fallback {
    Fallback::raised("NameError", format!(
        "uninitialized constant WikiPagesApiController::InstructureMiscPlugin caused by {cause}"
    ))
}

enum DurationChange {
    Delete(i64),
    Update(i64, Option<f64>),
    Replace(Option<i64>, Option<f64>),
}

impl DurationChange {
    async fn apply(
        self,
        tx: &mut canvas_db::PgConnection,
        page_id: i64,
        root: i64,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        match self {
            Self::Delete(id) => db::delete_wiki_page_estimated_duration(tx, id).await,
            Self::Update(id, seconds) => db::update_wiki_page_estimated_duration(tx, id, seconds, now).await,
            Self::Replace(old, seconds) => {
                if let Some(id) = old {
                    db::delete_wiki_page_estimated_duration(tx, id).await.map_err(api::raised::db_err)?;
                }
                db::insert_wiki_page_estimated_duration(tx, page_id, seconds, root, now).await
            }
        }.map_err(api::raised::db_err)
    }
}

/// accepts_nested_attributes_for :estimated_duration, allow_destroy: true.
/// Match the association's id as a string before allocating a wiki page id.
async fn plan_duration(
    tx: &mut canvas_db::PgConnection,
    page: Option<i64>,
    attrs: Option<&Param>,
) -> Result<Option<DurationChange>, Fallback> {
    let Some(Param::Hash(attrs)) = attrs else { return Ok(None) };
    let existing = match page {
        Some(id) => db::wiki_page_estimated_duration_id(tx, id).await.map_err(api::raised::db_err)?,
        None => None,
    };
    let destroy = attrs.get("_destroy").and_then(Param::ar_bool) == Some(true);
    // EstimatedDuration#minutes= assigns PT<minutes>M to an interval.
    // Invalid ISO durations cast to nil, while fractions are retained.
    let seconds = attrs.get("minutes").and_then(Param::text).and_then(|v| {
        let v = v.replace(',', ".");
        let number = v.strip_prefix(['+', '-']).unwrap_or(&v);
        if !number.starts_with(|c: char| c.is_ascii_digit()) || number.ends_with('.')
            || !number.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        {
            return None;
        }
        v.parse::<f64>().ok().map(|minutes| minutes * 60.0)
    });
    if let Some(raw) = attrs.get("id").filter(|v| !v.blank()).and_then(Param::text) {
        let Some(id) = existing.filter(|id| id.to_string() == raw) else {
            return Err(content_service_rescue(format!(
                "Couldn't find EstimatedDuration with ID={raw} for WikiPage with ID={}",
                page.map(|id| id.to_string()).unwrap_or_default(),
            )));
        };
        return Ok(if destroy {
            Some(DurationChange::Delete(id))
        } else {
            attrs.contains_key("minutes").then_some(DurationChange::Update(id, seconds))
        });
    }
    Ok((!destroy).then_some(DurationChange::Replace(existing, seconds)))
}
