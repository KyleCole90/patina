//! `GroupCategoriesController` handlers (`app/controllers/group_categories_controller.rb`).

use canvas_serializers::user::RosterContext;
use crate::page::error_pages::ErrorAt;
use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::groups_collab_store::{
    self as gdb, GroupCategoryRow, GroupRow, NewGroup, NewGroupCategory, UpdateGroup,
};
use canvas_db::feature_flags::ContextRef;
use canvas_db::serializer_rows as sdb;
use canvas_policy::ids::{AccountId, UserId};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};

use super::{
    ActionCat, ContextObj, GRANULAR_MANAGE_GROUPS, GRANULAR_MANAGE_TAGS, Outcome,
    account_allows_diff_tags, api_prologue, check_context_english, feature_enabled, find_account,
    find_course, find_group_category, generate_uuid, local_id, paginate_slice,
    params_array, random_u64, render_categories_json, render_groups_json, render_users_with_extras,
    strip_ext, viewer_id,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::{Perm, accept_language, unauthorized};

const MAX_BULK_ACTIONS: usize = 50;

pub async fn course_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(call, ContextInput::Course(course_id), lang)
    })
    .await
}

pub async fn account_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(call, ContextInput::Account(account_id), lang)
    })
    .await
}

enum ContextInput {
    Course(String),
    Account(String),
}

async fn index_action(call: Call, input: ContextInput, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let (ctx, raw_id) = match input {
        ContextInput::Course(raw) => match find_course(&call, &raw).await? {
            Ok(c) => (ContextObj::Course(c), raw),
            Err(res) => return Ok(res),
        },
        ContextInput::Account(raw) => match find_account(&call, &raw).await? {
            Ok(a) => (ContextObj::Account(a), raw),
            Err(res) => return Ok(res),
        },
    };
    check_context_english(&call, &ctx).await?;
    let me = viewer_id(&call);
    let pool = call.ctx.app.db.default_pool();

    let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
    let (can_view_groups, can_view_tags) = perm
        .ask(|p| {
            (
                ctx.grants_any(p, me.map(UserId), GRANULAR_MANAGE_GROUPS),
                ctx.grants_any(p, me.map(UserId), GRANULAR_MANAGE_TAGS),
            )
        })
        .await?;
    if !can_view_groups && !can_view_tags {
        return Ok(unauthorized(&call));
    }

    let state = match call.params.get("collaboration_state") {
        Some(s) if !s.is_empty() => s.to_ascii_lowercase(),
        _ => "collaborative".to_string(),
    };
    let non_collab_filter: Option<bool> = match state.as_str() {
        "collaborative" => {
            if !can_view_groups {
                return Ok(call.error(ApiError::Json(
                    StatusCode::FORBIDDEN,
                    json!({"error": "user not authorized to perform that action"}),
                )));
            }
            Some(false)
        }
        "non_collaborative" => {
            if !can_view_tags {
                return Ok(call.error(ApiError::Json(
                    StatusCode::FORBIDDEN,
                    json!({"error": "Unauthorized to view non-collaborative group categories"}),
                )));
            }
            Some(true)
        }
        "all" => {
            if can_view_groups && can_view_tags {
                None
            } else if can_view_groups {
                Some(false)
            } else {
                Some(true)
            }
        }
        _ => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"error": "Invalid collaboration_state parameter"}),
            )));
        }
    };

    let categories =
        gdb::list_context_group_categories(pool, ctx.kind(), ctx.id(), non_collab_filter).await?;
    let (stem, _) = strip_ext(&raw_id);
    let base_path = match &ctx {
        ContextObj::Course(_) => format!("/api/v1/courses/{stem}/group_categories"),
        ContextObj::Account(_) => format!("/api/v1/accounts/{stem}/group_categories"),
    };
    let (page_cats, link) = paginate_slice(&call, &base_path, &categories)?;

    let mut includes = vec!["progress_url".to_string()];
    includes.extend(params_array(&call, "includes"));

    let rendered = render_categories_json(&call, page_cats, &includes).await?;
    let arr = rendered.into_iter().map(Value::Object).collect();
    Ok(api::with_link(call.json(Value::Array(arr)), &link))
}

pub async fn show(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, cat_id, lang)).await
}

async fn show_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = super::category_context(&call, &cat).await?;
    check_context_english(&call, &ctx).await?;
    let me = viewer_id(&call);
    let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, me.map(UserId), ActionCat::View.rights(cat.non_collaborative)))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let mut includes = vec!["progress_url".to_string()];
    includes.extend(params_array(&call, "includes"));
    let mut rendered = render_categories_json(&call, &[cat], &includes).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

pub async fn groups(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| groups_action(call, cat_id, lang)).await
}

async fn groups_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = super::category_context(&call, &cat).await?;
    check_context_english(&call, &ctx).await?;
    let me = viewer_id(&call);
    let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, me.map(UserId), ActionCat::View.rights(cat.non_collaborative)))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let list = gdb::list_category_groups(pool, cat.id).await?;
    let (stem, _) = strip_ext(&raw_id);
    let base_path = format!("/api/v1/group_categories/{stem}/groups");
    let (page_groups, link) = paginate_slice(&call, &base_path, &list)?;
    let rendered = render_groups_json(&call, page_groups, &[], false, None).await?;
    let arr = rendered.into_iter().map(Value::Object).collect();
    Ok(api::with_link(call.json(Value::Array(arr)), &link))
}

pub async fn users(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| users_action(call, cat_id, lang)).await
}

async fn users_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let search_term = call.params.get("search_term").filter(|s| !s.is_empty());
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = super::category_context(&call, &cat).await?;
    check_context_english(&call, &ctx).await?;
    let me = viewer_id(&call);
    let pool = call.ctx.app.db.default_pool();

    let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
    let (base_ok, manage_tags_ok, read_roster, admin, include_login, include_email, include_sis) =
        perm.ask(|p| {
            let base_ok = match &ctx {
                ContextObj::Course(_) => ctx.grants(p, me.map(UserId), "read_roster"),
                ContextObj::Account(_) => ctx.grants(p, me.map(UserId), "read"),
            };
            let manage_tags_ok = !cat.non_collaborative
                || ctx.grants_any(p, me.map(UserId), ActionCat::Manage.rights(true));
            let read_roster = ctx.grants(p, me.map(UserId), "read_roster");
            let admin = [
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| ctx.grants(p, me.map(UserId), r));
            let include_login = ctx.grants(p, me.map(UserId), "view_user_logins");
            let include_email = ctx.grants(p, me.map(UserId), "read_email_addresses");
            let include_sis = ctx.grants_any(p, me.map(UserId), &["read_sis", "manage_sis"]);
            (
                base_ok,
                manage_tags_ok,
                read_roster,
                admin,
                include_login,
                include_email,
                include_sis,
            )
        })
        .await?;
    if !base_ok || !manage_tags_ok {
        return Ok(unauthorized(&call));
    }

    if let Some(term) = search_term {
        if !term.trim().is_empty() && term.chars().count() < 2 {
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
        }
    }

    let exclude_groups = if call.params.boolean("unassigned") {
        gdb::category_active_group_ids(pool, cat.id).await?
    } else {
        vec![]
    };

    let all_uids = if search_term.is_some_and(|t| t.trim().is_empty()) {
        vec![]
    } else {
        let scoped = match &ctx {
            ContextObj::Account(a) => {
                gdb::list_account_user_ids(pool, a.id, &exclude_groups).await?
            }
            ContextObj::Course(c) => {
                // Section visibility matching `Course#users_visible_to`
                let mut vis = match me {
                    Some(uid) => sdb::visibilities(pool, c.id, uid).await?,
                    None => vec![],
                };
                vis.retain(|(_, _, _, _, temporary, state)| {
                    !temporary || state.as_deref() == Some("active")
                });
                let limited_to_sections = !vis.is_empty() && vis.iter().all(|v| v.1);
                let sec_ids: Vec<i64> = vis.iter().map(|v| v.0).collect();

                let (vis_users, vis_sections, active_only) = if !read_roster && !admin {
                    let u: Vec<i64> = vis.iter().filter_map(|v| v.3).chain(me).collect();
                    (Some(u), None, true)
                } else if limited_to_sections {
                    (None, Some(sec_ids), !admin)
                } else {
                    (None, None, !admin)
                };
                gdb::list_course_category_user_ids(
                    pool,
                    c.id,
                    vis_users.as_deref(),
                    vis_sections.as_deref(),
                    active_only,
                    &exclude_groups,
                )
                .await?
            }
        };
        if let Some(term) = search_term {
            gdb::filter_user_ids_by_search(
                pool,
                &scoped,
                ctx.root_account_id(),
                term,
                include_login,
                include_email,
                include_sis,
            )
            .await?
        } else {
            scoped
        }
    };

    let (stem, _) = strip_ext(&raw_id);
    let base_path = format!("/api/v1/group_categories/{stem}/users");
    let (page_uids, link) = paginate_slice(&call, &base_path, &all_uids)?;

    let includes = params_array(&call, "include");
    let excludes = params_array(&call, "exclude");

    let group_subs = if includes.iter().any(|i| i == "group_submissions") {
        if let ContextObj::Course(c) = &ctx {
            let pairs = gdb::category_submission_ids_by_user(pool, c.id, cat.id, page_uids).await?;
            let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
            for (uid, sid) in pairs {
                map.entry(uid).or_default().push(sid);
            }
            Some(map)
        } else {
            None
        }
    } else {
        None
    };

    let body = render_users_with_extras(
        &call,
        page_uids,
        ctx.as_course().map(|c| c.id),
        matches!(ctx, ContextObj::Account(_)).then(|| RosterContext::Account(ctx.id())),
        &includes,
        &excludes,
        group_subs.as_ref(),
        None,
    )
    .await?;

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

fn req_wants_json(req: &Request) -> bool {
    let accept = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    req.uri().path().ends_with(".json") || accept.contains("application/json") || req_is_xhr(req)
}

fn req_is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn finish_web_resp(res: Response, xhr: bool) -> Response {
    if xhr {
        res
    } else {
        crate::routes::auth::login_redirect::no_cache(res)
    }
}

pub async fn web_index(State(app): State<AppState>, req: Request) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() && !xhr {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
            return Ok(res);
        }
        // `require_context`: `get_context` from the query, else `RecordNotFound`
        let ctx = if let Some(cid) = call.params.get("course_id") {
            match find_course(&call, cid).await? {
                Ok(c) => ContextObj::Course(c),
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            }
        } else if let Some(aid) = call.params.get("account_id") {
            match find_account(&call, aid).await? {
                Ok(a) => ContextObj::Account(a),
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            }
        } else if let Some(at) = super::before::other_context(&call.ctx, &call.params).await? {
            if !json_fmt {
                return Err(Fallback::unknown_format_at(at));
            }
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        } else {
            return Err(Fallback::not_found_at(ErrorAt::default()));
        };
        // `respond_to` with `format.json` only
        if !json_fmt {
            return Err(Fallback::unknown_format_at(ErrorAt::new(ctx.kind(), ctx.id(), None)));
        }
        let me = viewer_id(&call).expect("require_user");
        let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
        let (can_view_groups, can_view_tags) = perm
            .ask(|p| {
                let u = Some(UserId(me));
                (ctx.grants_any(p, u, super::GRANULAR_MANAGE_GROUPS), ctx.grants_any(p, u, super::GRANULAR_MANAGE_TAGS))
            })
            .await?;
        if !can_view_groups && !can_view_tags {
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        }
        let state = match call.params.get("collaboration_state") {
            Some(s) if !s.trim().is_empty() => s.to_lowercase(),
            _ => "collaborative".to_string(),
        };
        let refused = match state.as_str() {
            "collaborative" if !can_view_groups => {
                Some((StatusCode::FORBIDDEN, json!({"error": "user not authorized to perform that action"})))
            }
            "non_collaborative" if !can_view_tags => Some((
                StatusCode::FORBIDDEN,
                json!({"error": "Unauthorized to view non-collaborative group categories"}),
            )),
            "collaborative" | "non_collaborative" | "all" => None,
            _ => Some((StatusCode::BAD_REQUEST, json!({"error": "Invalid collaboration_state parameter"}))),
        };
        if let Some((status, body)) = refused {
            return Ok(finish_web_resp(call.error(ApiError::Json(status, body)), xhr));
        }
        // `api_v1_<context>_group_categories_url` needs a `course_id`/`account_id`
        // path parameter, which this route doesn't have
        let key = if matches!(ctx, ContextObj::Course(_)) { "course_id" } else { "account_id" };
        crate::after_write::note_context(ctx.kind(), ctx.id());
        Err(Fallback::raised(
            "ActionController::UrlGenerationError",
            format!(
                "No route matches {{action: \"index\", controller: \"group_categories\", format: \"json\"}}, missing required keys: [:{key}]"
            ),
        ))
    })
    .await
}

pub async fn web_show(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() && !xhr {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        if !json_fmt {
            // `get_category_context`, then `respond_to` with `format.json` only
            if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
                return Ok(res);
            }
            let cat = match find_group_category(&call, &cat_id).await? {
                Ok(c) => c,
                // the `before_action` renders and halts before `cache_buster`
                Err(res) => return Ok(res),
            };
            // `get_category_context` sets `@context` without `get_context`'s badge counts
            let at = match (cat.context_type.as_deref(), cat.context_id) {
                (Some(ct @ ("Course" | "Account")), Some(cid)) => ErrorAt {
                    no_badge: true,
                    ..ErrorAt::new(if ct == "Course" { "Course" } else { "Account" }, cid, None)
                },
                _ => ErrorAt::default(),
            };
            return Err(Fallback::unknown_format_at(at));
        }
        let res = show_action(call, cat_id, lang).await?;
        Ok(finish_web_resp(res, xhr))
    })
    .await
}

pub async fn course_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, ContextInput::Course(course_id), lang, None)
    })
    .await
}

pub async fn account_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, ContextInput::Account(account_id), lang, None)
    })
    .await
}

pub async fn web_course_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, ContextInput::Course(course_id), lang, Some((json_fmt, xhr)))
    })
    .await
}

pub async fn web_account_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, ContextInput::Account(account_id), lang, Some((json_fmt, xhr)))
    })
    .await
}

pub async fn web_root_create(State(app): State<AppState>, req: Request) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        if let Some(cid) = call.params.get("course_id").map(str::to_string) {
            create_action(call, ContextInput::Course(cid), lang, Some((json_fmt, xhr))).await
        } else if let Some(aid) = call.params.get("account_id").map(str::to_string) {
            create_action(call, ContextInput::Account(aid), lang, Some((json_fmt, xhr))).await
        } else if call.ctx.login.is_none() && !json_fmt && !xhr {
            Err(Fallback::LOGIN_REQUIRED)
        } else {
            // `require_context`: "Context is required, but none found"
            if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
                return Ok(res);
            }
            if let Some(at) = super::before::other_context(&call.ctx, &call.params).await? {
                if !json_fmt && !xhr {
                    return Err(Fallback::unauthorized_at(at));
                }
                return Ok(finish_web_resp(unauthorized(&call), xhr));
            }
            Err(Fallback::not_found_at(ErrorAt::default()))
        }
    })
    .await
}

struct ParsedCatParams {
    name: Option<String>,
    self_signup: Option<String>,
    self_signup_end_at: Option<NaiveDateTime>,
    auto_leader: Option<String>,
    group_limit: Option<i32>,
    non_collaborative: bool,
    /// `create_group_count=` (`auto_create_groups` after save).
    create_group_count: Option<i64>,
    /// `assign_unassigned_members` runs after `create_groups` (synchronously).
    assign_unassigned: bool,
    create_member_count: Option<i64>,
    by_section: bool,
}

async fn parse_cat_params(call: &Call, is_course: bool, deadline_enabled: bool, is_web: bool) -> Result<ParsedCatParams, Fallback> {
    let p = &call.params;
    let pget = |k: &str| -> Option<&str> {
        if is_web {
            p.get(&format!("category[{k}]"))
        } else {
            p.get(k)
        }
    };
    let phas = |k: &str| -> bool {
        if is_web {
            p.has(&format!("category[{k}]"))
        } else {
            p.has(k)
        }
    };
    let pbool = |k: &str| -> bool {
        if is_web {
            p.boolean(&format!("category[{k}]"))
        } else {
            p.boolean(k)
        }
    };
    let name = pget("name").map(str::to_string);
    let non_collaborative = if is_course {
        pbool("non_collaborative")
    } else {
        false
    };

    // self_signup
    let raw_ss = pget("self_signup").map(str::to_ascii_lowercase);
    let self_signup = match raw_ss.as_deref() {
        Some("enabled") => Some("enabled".to_string()),
        Some("restricted") => Some("restricted".to_string()),
        _ => {
            if pbool("enable_self_signup") {
                if pbool("restrict_self_signup") {
                    Some("restricted".to_string())
                } else {
                    Some("enabled".to_string())
                }
            } else {
                None
            }
        }
    };

    // self_signup_end_at
    let self_signup_end_at = if is_course && deadline_enabled && self_signup.as_deref() == Some("enabled") {
        match pget("self_signup_end_at").filter(|s| !s.is_empty()) {
            Some(raw) => DateTime::parse_from_rfc3339(raw)
                .map(|d| d.with_timezone(&Utc).naive_utc())
                .ok()
                .or_else(|| crate::time_parse::chrono_db_cast(raw).ok().flatten()),
            None => None,
        }
    } else {
        None
    };

    // auto_leader
    let auto_leader = if phas("enable_auto_leader") && !pbool("enable_auto_leader") {
        None
    } else if pbool("enable_auto_leader") {
        match pget("auto_leader_type").map(str::to_ascii_lowercase).as_deref() {
            Some("first") => Some("first".to_string()),
            Some("random") => Some("random".to_string()),
            _ => None,
        }
    } else {
        match pget("auto_leader").map(str::to_ascii_lowercase).as_deref() {
            Some("first") => Some("first".to_string()),
            Some("random") => Some("random".to_string()),
            _ => None,
        }
    };

    let group_limit = match pget("group_limit").filter(|s| !s.is_empty()) {
        Some(s) => Some(api::paginate::ruby_to_i(s) as i32),
        None => None,
    };

    let split_enabled = pget("split_groups") != Some("0");
    let split_by_member = pget("split_groups") == Some("2");
    let split_by_group = pget("split_groups") == Some("1");
    let raw_create_count = pget("create_group_count").map(api::paginate::ruby_to_i).unwrap_or(0);
    let raw_split_count = pget("split_group_count").map(api::paginate::ruby_to_i);
    let raw_member_count = pget("create_group_member_count").map(api::paginate::ruby_to_i).unwrap_or(0);

    let create_group_count = if !is_course {
        None
    } else if self_signup.is_some() {
        (raw_create_count > 0).then_some(raw_create_count)
    } else if !split_enabled || split_by_member {
        None
    } else {
        let c = raw_split_count.unwrap_or(raw_create_count);
        (c > 0).then_some(c)
    };

    let create_member_count = if !is_course || self_signup.is_some() || split_by_group || !split_enabled {
        None
    } else {
        (raw_member_count > 0).then_some(raw_member_count)
    };

    let assign_async = pbool("assign_async");
    let assign_unassigned = is_course
        && !assign_async
        && self_signup.is_none()
        && split_enabled
        && (create_group_count.is_some() || create_member_count.is_some());

    let create_group_count = if let Some(count) = create_group_count {
        let setting = gdb::setting_get(call.ctx.app.db.default_pool(), "max_groups_in_new_category").await?;
        Some(count.min(setting.as_deref().map(api::paginate::ruby_to_i).unwrap_or(200)))
    } else {
        None
    };

    Ok(ParsedCatParams {
        name,
        self_signup,
        self_signup_end_at,
        auto_leader,
        group_limit,
        non_collaborative,
        create_group_count,
        assign_unassigned,
        create_member_count,
        by_section: is_course && pbool("group_by_section"),
    })
}

impl ParsedCatParams {
    // GroupCategory#auto_create_groups computes a member-based count after
    // validation. Unlike the explicitly requested count this has no cap.
    async fn group_count(
        &self,
        pool: &canvas_db::PgPool,
        course_id: i64,
        category: Option<&GroupCategoryRow>,
    ) -> Result<Option<i64>, Fallback> {
        let Some(size) = self.create_member_count else {
            return Ok(self.create_group_count);
        };
        let count = if self.by_section {
            gdb::groups_needed_by_section(pool, course_id, size).await?
        } else {
            let exclude = category.filter(|c| !matches!(c.role.as_deref(), Some("student_organized" | "communities")));
            let n = gdb::course_students_not_in_category_groups(pool, course_id, exclude.map(|c| c.id)).await?;
            n / size + i64::from(n % size != 0)
        };
        Ok(Some(count))
    }
}

/// `distribute_members_among_groups(unassigned_users, groups.active)`. Members are shuffled (rule 3: only counts, sizes
/// and each member placed once are comparable with Rails).
/// `GroupBySectionCalculator#determine_group_distribution`. Preserve the
/// first enrollment order, including the first section of multi-section users.
fn section_allocation(students: &[(i64, i64)], group_count: usize) -> Vec<Vec<i64>> {
    let mut seen = HashSet::new();
    let mut sections: Vec<(i64, Vec<i64>)> = Vec::new();
    let mut indices = HashMap::new();
    for &(uid, sid) in students {
        if seen.insert(uid) {
            let index = *indices.entry(sid).or_insert_with(|| {
                sections.push((sid, Vec::new()));
                sections.len() - 1
            });
            sections[index].1.push(uid);
        }
    }
    if sections.is_empty() || sections.len() > group_count {
        return vec![];
    }
    let goal = ((seen.len() + group_count / 2) / group_count).max(1);
    let mut counts: Vec<usize> = sections.iter().map(|(_, ids)| (ids.len() / goal).max(1)).collect();
    let mut extra = vec![0; counts.len()];
    let mut total: usize = counts.iter().sum();
    while total > group_count {
        let i = (0..counts.len()).filter(|&i| counts[i] > 1)
            .max_by_key(|&i| (counts[i], std::cmp::Reverse(sections[i].1.len()), std::cmp::Reverse(i)))
            .expect("more groups than sections");
        counts[i] -= 1;
        total -= 1;
    }
    while total < group_count {
        let i = (0..counts.len()).max_by(|&i, &j| {
            extra[j].cmp(&extra[i])
                .then_with(|| (sections[i].1.len() * (counts[j] + 1)).cmp(&(sections[j].1.len() * (counts[i] + 1))))
                .then_with(|| sections[i].0.cmp(&sections[j].0))
        }).expect("nonempty sections");
        counts[i] += 1;
        extra[i] += 1;
        total += 1;
    }
    let mut result = Vec::with_capacity(group_count);
    for ((_, mut users), n) in sections.into_iter().zip(counts) {
        shuffle(&mut users);
        let len = users.len();
        for i in 0..n {
            let take = len / n + usize::from(i < len % n);
            result.push(users.split_off(users.len() - take));
        }
    }
    result
}

fn shuffle(members: &mut [i64]) {
    for i in (1..members.len()).rev() {
        members.swap(i, (random_u64() % (i as u64 + 1)) as usize);
    }
}

async fn distribute_unassigned(
    tx: &mut canvas_db::PgConnection,
    ctx: &ContextObj,
    cat_id: i64,
    allows_multiple: bool,
    by_section: bool,
    call: &Call,
    auto_leader: Option<&str>,
    serial: bool,
) -> Result<Distribution, Fallback> {
    use canvas_jobs::ruby;
    let clock = &call.ctx.clock;
    let groups = gdb::category_active_groups_with_sizes(tx, cat_id).await?;
    let mut assigned = Vec::new();
    let mut errors = Vec::new();
    if by_section {
        // `distribute_members_among_groups_by_section`: Rails records errors on
        // the category and still runs finish_group_member_assignment.
        if groups.iter().any(|g| g.2 > 0) {
            errors.push("Group by section Groups must be empty to assign by section");
        } else if groups.iter().any(|g| g.1.is_some()) {
            errors.push("Group by section Groups cannot have size restrictions to assign by section");
        } else {
            // `context.enrollments.active_or_pending`: an account's are its root account's
            let section_count = gdb::student_section_count(tx, ctx.kind(), ctx.id()).await?;
            if !groups.is_empty() && section_count > 0 {
                if (groups.len() as i64) < section_count {
                    errors.push("Create group count Must have at least as many groups as sections to assign by section");
                } else {
                    // `where(enrollments: { course_id: @category.context })`, an account's id too
                    let students = gdb::students_by_section(tx, ctx.id()).await?;
                    let allocation = section_allocation(&students, groups.len());
                    for (g, members) in groups.iter().rev().zip(allocation) {
                        assigned.push((g.0, members));
                    }
                }
            }
        }
    } else {
        let scope: Vec<_> = if allows_multiple { vec![] } else { groups.iter().map(|g| g.0).collect() };
        let mut members = match ctx {
            ContextObj::Course(_) => gdb::course_users_not_in_groups(tx, ctx.id(), &scope).await?,
            ContextObj::Account(_) => gdb::account_users_not_in_groups(tx, ctx.id(), &scope).await?,
        };
        if groups.is_empty() || members.is_empty() {
            return Ok(Distribution { assigned, errors, finished: false, raised: false });
        }
        let allocation = water_allocation(members.len() as i64, &groups);
        shuffle(&mut members);
        for (gid, _, _) in &groups {
            let count = allocation[gid] as usize;
            if count > 0 {
                assigned.push((*gid, members.split_off(members.len() - count)));
            }
        }
    }
    let pool = call.ctx.app.db.default_pool();
    let now = clock.now_naive();
    let available = crate::notifications_w21::group_context_available(pool, ctx.kind(), ctx.id(), now).await?;
    let notification = canvas_db::notify_store::notification_by_name(pool, "New Context Group Membership").await?;
    let shard = ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?);
    let mut jobs = Vec::new();
    // `account.users_not_in_groups` selects only `users.id, users.name`, so the
    // first group's `bulk_add_users_to_group` raises MissingAttributeError on
    // `updated_at` right after its insert; `assign_unassigned_members` rescues it.
    let raises = !by_section && matches!(ctx, ContextObj::Account(_));
    for (gid, members) in &mut assigned {
        let mut inserted = Vec::with_capacity(members.len());
        for &uid in members.iter() {
            let m = gdb::insert_group_membership(tx, *gid, uid, "accepted", false, ctx.root_account_id(), &generate_uuid(), now).await?;
            inserted.push((uid, m.id));
        }
        if raises {
            return Ok(Distribution { assigned: Vec::new(), errors, finished: false, raised: true });
        }
        members.sort_unstable();
        if available {
            inserted.sort_unstable();
            for (uid, id) in inserted {
                jobs.push(ruby::group_membership_notification(
                    id, uid, ctx.id(), ctx.root_account_id(), notification.as_ref().map(|n| n.id), shard,
                ));
            }
        }
    }
    // Inside the category save Rails flushes each delayed job after commit.
    // The standalone action instead enters Delayed::Batch.serial_batch.
    if serial {
        ruby::enqueue_serial_batch(tx, jobs, None, now, shard).await.map_err(Fallback::after_write)?;
    } else {
        for job in jobs {
            ruby::enqueue(tx, &job.job, &job.opts, now).await.map_err(Fallback::after_write)?;
        }
    }
    if auto_leader.is_some() {
        for &(gid, _, _) in &groups {
            gdb::sync_group_leadership(tx, gid, auto_leader, super::random_u64(), now).await?;
        }
    }
    gdb::touch_category_groups(tx, cat_id, clock.now_naive()).await?;
    Ok(Distribution { assigned, errors, finished: true, raised: false })
}

/// What `distribute_unassigned` did.
struct Distribution {
    /// The new members of each group.
    assigned: Vec<(i64, Vec<i64>)>,
    /// `errors.full_messages` the by-section distribution recorded.
    errors: Vec<&'static str>,
    /// `finish_group_member_assignment` ran (Rails skips it with no groups or
    /// nobody to place), so the category's assignments get recomputed.
    finished: bool,
    /// The distribution raised partway; `assign_unassigned_members` returned nil.
    raised: bool,
}

/// `finish_group_member_assignment`'s `SubmissionLifecycleManager.recompute_course(
/// context_id, assignments: Assignment.where(context:, group_category_id: self).pluck(:id))`,
/// inline in test mode. Its flags are read before the distribution's writes.
struct CategoryRecompute {
    course_id: i64,
    root_account_id: i64,
    ids: Vec<i64>,
    deprioritize: bool,
    checkpoints: bool,
}

impl CategoryRecompute {
    async fn plan(call: &Call, ctx: &ContextObj, cat_id: i64) -> Result<Option<CategoryRecompute>, Fallback> {
        let Some(course) = ctx.as_course() else { return Ok(None) };
        let pool = call.ctx.app.db.default_pool();
        let ids = gdb::category_course_assignment_ids(pool, course.id, cat_id).await?;
        if ids.is_empty() {
            return Ok(None);
        }
        let mut perm = Perm::load(call, &ctx.scope(None)).await?;
        let deprioritize = perm
            .ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?;
        let checkpoints = crate::routes::assignments::slm_checkpoints(call, course.id, &ids).await?;
        Ok(Some(CategoryRecompute { course_id: course.id, root_account_id: ctx.root_account_id(), ids, deprioritize, checkpoints }))
    }

    async fn run(&self, call: &Call, executing_user: Option<i64>) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        if !call.ctx.app.test_mode {
            return crate::routes::assignments::enqueue_slm_recompute(
                pool, self.course_id, self.ids.clone(), false, executing_user, "rust:group_categories#finish_group_member_assignment", now,
            )
            .await
            .map_err(Fallback::after_write);
        }
        let run = canvas_db::assignment_slm::SlmRun {
            course_id: self.course_id,
            root_account_id: self.root_account_id,
            assignment_ids: &self.ids,
            update_grades: false,
            deprioritize_nonactive: self.deprioritize,
            checkpoints: self.checkpoints,
            executing_user,
            late_policy: true,
        };
        canvas_db::assignment_slm::recompute(pool, &run, now).await.map_err(Fallback::after_write)
    }
}

/// The end of `assign_unassigned_members`: the recompute
/// `finish_group_member_assignment` makes, then the category's
/// `current_progress` completes, or fails with the by-section errors.
/// Returns what the by-section branch evaluates to (`if current_progress`).
async fn finish_assignment(
    call: &Call,
    cat_id: i64,
    dist: &Distribution,
    recompute: Option<&CategoryRecompute>,
    executing_user: Option<i64>,
    by_section: bool,
) -> Result<SectionResult, Fallback> {
    if let Some(r) = recompute.filter(|_| dist.finished || by_section) {
        r.run(call, executing_user).await?;
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some((progress_id, _)) = gdb::category_current_progress(pool, cat_id).await.map_err(Fallback::after_write)? else {
        return Ok(SectionResult::Nil);
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    if dist.raised {
        // the rescue: `current_progress.message = "Error assigning members: ..."`, `fail`
        let message = "Error assigning members: missing attribute 'updated_at' for User";
        canvas_jobs::progress::cancel(&mut conn, progress_id, Some(message), now).await.map_err(Fallback::after_write)?;
        return Ok(SectionResult::Nil);
    }
    if by_section && !dist.errors.is_empty() {
        // `current_progress.message = errors.full_messages` (an Array cast to text), `fail`
        let message = format!("[{}]", dist.errors.iter().map(|e| format!("\"{e}\"")).collect::<Vec<_>>().join(", "));
        canvas_jobs::progress::cancel(&mut conn, progress_id, Some(&message), now).await.map_err(Fallback::after_write)?;
        return Ok(SectionResult::True);
    }
    // `complete_progress`: `complete` (only from running), `save!`, `reload`
    canvas_jobs::progress::fire(&mut conn, progress_id, canvas_jobs::progress::Event::Complete, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(SectionResult::Progress)
}

/// The by-section branch's value, which the sync action calls `group_by` on.
enum SectionResult {
    Nil,
    True,
    Progress,
}

/// `reserve_space_for_members_in_groups`: fill the emptiest groups level by
/// level, capped by `max_membership`.
fn water_allocation(member_count: i64, groups: &[(i64, Option<i32>, i64)]) -> HashMap<i64, i64> {
    let mut alloc: HashMap<i64, i64> = groups.iter().map(|g| (g.0, 0)).collect();
    let mut available: Vec<&(i64, Option<i32>, i64)> = groups.iter().collect();
    available.sort_by_key(|g| g.2);
    let level = |g: &(i64, Option<i32>, i64), a: &HashMap<i64, i64>| g.2 + a[&g.0];
    let mut remaining = member_count;
    while remaining > 0 {
        available.retain(|g| g.1.is_none_or(|m| level(g, &alloc) < m as i64));
        if available.is_empty() {
            break;
        }
        let low = level(available[0], &alloc);
        let lowest: Vec<i64> = available.iter().take_while(|g| level(g, &alloc) == low).map(|g| g.0).collect();
        let mut height = available.get(lowest.len()).map_or(i64::MAX, |g| level(g, &alloc) - low);
        for g in available.iter().take(lowest.len()) {
            if let Some(m) = g.1 {
                height = height.min(m as i64 - level(g, &alloc));
            }
        }
        if height == 0 {
            break;
        }
        let n = lowest.len() as i64;
        if height != i64::MAX && n * height < remaining {
            for id in &lowest {
                *alloc.get_mut(id).unwrap() += height;
            }
            remaining -= n * height;
        } else {
            for (i, id) in lowest.iter().enumerate() {
                *alloc.get_mut(id).unwrap() += remaining / n + i64::from((i as i64) < remaining % n);
            }
            remaining = 0;
        }
    }
    alloc
}

/// `GroupCategory#create_groups(num)` from the `auto_create_groups` after_save hook:
/// `groups.create(name: "#{name.singularize} #{idx + 1}", context:)`.
#[allow(clippy::too_many_arguments)]
async fn create_groups(
    tx: &mut canvas_db::PgConnection,
    ctx: &ContextObj,
    category_id: i64,
    category_name: &str,
    group_limit: Option<i32>,
    count: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let base = super::inflect::singularize(category_name);
    let mut ids = Vec::with_capacity(count.max(0) as usize);
    for idx in 0..count {
        let name = format!("{base} {}", idx + 1);
        let uuid = generate_uuid();
        let group = gdb::insert_group(
            tx,
            &NewGroup {
                name: &name,
                description: None,
                context_type: ctx.kind(),
                context_id: ctx.id(),
                account_id: ctx.account_id(),
                root_account_id: ctx.root_account_id(),
                group_category_id: Some(category_id),
                join_level: "invitation_only",
                is_public: false,
                max_membership: group_limit,
                storage_quota: None,
                sis_source_id: None,
                non_collaborative: false,
                uuid: &uuid,
                now,
            },
        )
        .await?;
        ids.push(group.id);
        gdb::touch_context(tx, ctx.kind(), ctx.id(), now).await?;
    }
    Ok(ids)
}

/// `Group#refresh_group_discussion_topics` (`after_create`) for `new_groups`,
/// created in id order: `group_category.discussion_topics.active` each
/// `refresh_subtopics` (inline in test mode) with the groups that existed
/// when that group was created. Child topics refresh to nothing.
pub(super) async fn refresh_group_discussion_topics(
    pool: &canvas_db::PgPool,
    category_id: i64,
    new_groups: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::discussions_store as ddb;
    for &gid in new_groups {
        for tid in gdb::category_active_topic_ids(pool, category_id).await.map_err(Fallback::after_write)? {
            let plan: Vec<(i64, String)> = ddb::subtopic_titles(pool, tid, None, None)
                .await
                .map_err(Fallback::after_write)?
                .into_iter()
                .filter(|(g, _)| *g <= gid)
                .map(|(g, title)| (g, crate::routes::inbox::serialize::truncate_text(&title, 250)))
                .collect();
            ddb::refresh_subtopics(pool, tid, &plan, now).await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

/// The name validation's `max_len -= create_group_count.to_s.length + 1`.
fn name_fits(name: &str, count: Option<i64>) -> bool {
    let max = 255 - count.map_or(0, |c| c.to_string().len() + 1);
    name.chars().count() <= max
}

const GROUP_LIMIT_ERROR: &str = "Must be greater than 1";
const SELF_SIGNUP_ERROR: &str = "Self-signup may only be enabled for course groups or communities";

/// `validates_each :name` for a changed (or blank) name; `exclude_id` is the
/// category itself (`other_than`), 0 for a new one.
async fn name_error(
    pool: &canvas_db::PgPool,
    ctx: &ContextObj,
    name: &str,
    non_collaborative: bool,
    create_group_count: Option<i64>,
    exclude_id: i64,
) -> Result<Option<String>, Fallback> {
    if name.trim().is_empty() {
        return Ok(Some("Name is required".into()));
    }
    if !non_collaborative {
        let reserved = match ctx {
            ContextObj::Course(_) => matches!(name, "Student Groups" | "Imported Groups"),
            ContextObj::Account(_) => matches!(name, "Communities" | "Imported Groups"),
        };
        if reserved {
            return Ok(Some(format!("{name} is a reserved name.")));
        }
        if gdb::category_name_in_use(pool, ctx.kind(), ctx.id(), name, exclude_id).await? {
            return Ok(Some(format!("{name} is already in use.")));
        }
    }
    if !name_fits(name, create_group_count) {
        return Ok(Some("Enter a shorter category name".into()));
    }
    Ok(None)
}

async fn create_action(
    call: Call,
    input: ContextInput,
    lang: Option<String>,
    web_mode: Option<(bool, bool)>,
) -> Outcome {
    if let Some((json_fmt, xhr)) = web_mode
        && call.ctx.login.is_none()
        && !json_fmt
        && !xhr
    {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let ctx = match input {
        ContextInput::Course(raw) => match find_course(&call, &raw).await? {
            Ok(c) => ContextObj::Course(c),
            Err(res) => {
                if web_mode.is_some_and(|(j, x)| !j || x) {
                    // `render_xhr_exception` for an XHR
                    return Err(Fallback::not_found_at(ErrorAt::default()));
                }
                return Ok(res);
            }
        },
        ContextInput::Account(raw) => match find_account(&call, &raw).await? {
            Ok(a) => ContextObj::Account(a),
            Err(res) => {
                if web_mode.is_some_and(|(j, x)| !j || x) {
                    // `render_xhr_exception` for an XHR
                    return Err(Fallback::not_found_at(ErrorAt::default()));
                }
                return Ok(res);
            }
        },
    };
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    // Matches `determine_non_collaborative_status_from_params`
    let auth_non_collab = matches!(
        call.params.get("category[non_collaborative]"),
        Some("1" | "true")
    );
    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (allowed, can_manage_sis) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            (
                ctx.grants_any(p, u, ActionCat::Add.rights(auth_non_collab)),
                p.grants(p.account(AccountId(ctx.root_account_id())), u, "manage_sis"),
            )
        })
        .await?;
    if !allowed {
        if let Some((json_fmt, xhr)) = web_mode {
            if !json_fmt && !xhr {
                return Err(Fallback::unauthorized_at(ErrorAt::new(ctx.kind(), ctx.id(), None)));
            }
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        }
        return Ok(unauthorized(&call));
    }

    let deadline_enabled = match &ctx {
        ContextObj::Course(c) => feature_enabled(&call, ContextRef::Account(c.account_id), "self_signup_deadline").await?,
        ContextObj::Account(_) => false,
    };
    let parsed = parse_cat_params(&call, ctx.as_course().is_some(), deadline_enabled, web_mode.is_some()).await?;

    // Validations of `app/models/group_category.rb`, in its order
    let name = parsed.name.as_deref().unwrap_or("");
    let mut errors = vec![];
    if parsed.non_collaborative && gdb::count_course_diff_tags(pool, ctx.id()).await? >= 40 {
        errors.push(("base", "You have reached the tag limit for this course".to_string()));
    }
    if let Some(e) = name_error(pool, &ctx, name, parsed.non_collaborative, parsed.create_group_count, 0).await? {
        errors.push(("name", e));
    }
    if parsed.group_limit.is_some_and(|l| l <= 1) {
        errors.push(("group_limit", GROUP_LIMIT_ERROR.to_string()));
    }
    if parsed.self_signup.is_some() && ctx.as_course().is_none() {
        errors.push(("enable_self_signup", SELF_SIGNUP_ERROR.to_string()));
    }
    if !errors.is_empty() {
        let res = super::validation_errors(&call, &errors);
        return Ok(match web_mode {
            Some((_, xhr)) => finish_web_resp(res, xhr),
            None => res,
        });
    }

    // `params[:sis_group_category_id]` (API only) is checked after the category saves:
    // without manage_sis the answer is a 401, and a taken id makes `save!` raise
    let sis_param = if web_mode.is_some() { None } else { call.params.get("sis_group_category_id") };
    let sis_refused = sis_param.is_some() && !can_manage_sis;
    let sis_id = sis_param.filter(|_| can_manage_sis);
    let sis_taken = match sis_id {
        Some(sis) => gdb::category_sis_id_exists(pool, ctx.root_account_id(), sis, None).await?,
        None => false,
    };

    let now = call.ctx.clock.now_naive();
    let group_count = parsed.group_count(pool, ctx.id(), None).await?;
    let mut tx = pool.begin().await?;
    let cat = gdb::insert_group_category(
        &mut tx,
        &NewGroupCategory {
            context_type: ctx.kind(),
            context_id: ctx.id(),
            name,
            role: None,
            self_signup: parsed.self_signup.as_deref(),
            self_signup_end_at: parsed.self_signup_end_at,
            group_limit: parsed.group_limit,
            auto_leader: parsed.auto_leader.as_deref(),
            root_account_id: ctx.root_account_id(),
            sis_source_id: sis_id.filter(|_| !sis_taken),
            non_collaborative: parsed.non_collaborative,
            now,
        },
    )
    .await?;
    if let Some(count) = group_count {
        // a new category has no discussion topics to refresh
        create_groups(&mut tx, &ctx, cat.id, name, parsed.group_limit, count, now).await?;
        if parsed.assign_unassigned {
            distribute_unassigned(&mut tx, &ctx, cat.id, false, parsed.by_section, &call, cat.auto_leader.as_deref(), false).await?;
        }
    }
    tx.commit().await?;
    if sis_refused {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({"message": "You must have manage_sis permission to set sis attributes"}),
        )));
    }
    if sis_taken {
        return Ok(crate::api::error::record_invalid(&call, &[("sis_source_id", "has already been taken", "taken")]));
    }

    if let Some((_json_fmt, xhr)) = web_mode {
        let mut groups = Vec::new();
        if group_count.is_some() {
            let mut rows = gdb::list_category_groups(pool, cat.id).await.map_err(Fallback::after_write)?;
            rows.sort_by_key(|g| g.id);
            for group in rows {
                let mut value = group_as_json(&group, cat.name.as_deref());
                let users = if parsed.assign_unassigned {
                    let ids = gdb::group_user_ids(pool, group.id).await.map_err(Fallback::after_write)?;
                    let rows = canvas_db::speedgrader_rows::full_users_by_ids(pool, &ids)
                        .await.map_err(Fallback::after_write)?;
                    rows.into_iter()
                        .map(|mut user| {
                            // User#short_name falls back to name. Never send OTP
                            // material to the browser with the legacy user record.
                            user.short_name = user.short_name.or_else(|| user.name.clone());
                            user.otp_secret_key_enc = None;
                            user.otp_secret_key_salt = None;
                            crate::routes::submissions::previews::full_user_json(&user)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                if let Some(group) = value["group"].as_object_mut() {
                    let category = group.shift_remove("group_category");
                    group.insert("users".into(), Value::Array(users));
                    if let Some(name) = category {
                        group.insert("group_category".into(), name);
                    }
                }
                groups.push(value);
            }
        }
        let body = json!([{ "group_category": category_attributes_json(&cat) }, groups]);
        return Ok(finish_web_resp(call.json(body), xhr));
    }
    let mut includes = vec![
        "unassigned_users_count".to_string(),
        "groups_count".to_string(),
    ];
    includes.extend(params_array(&call, "includes"));
    let mut rendered = render_categories_json(&call, &[cat], &includes).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

pub async fn update(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve_json(app, req, move |call| update_action(call, cat_id, lang, None, Some(facts))).await
}

pub async fn web_update(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(call, cat_id, lang, Some((json_fmt, xhr)), None)
    })
    .await
}

pub async fn web_ctx_update(
    State(app): State<AppState>,
    Path((_ctx_id, cat_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(call, cat_id, lang, Some((json_fmt, xhr)), None)
    })
    .await
}

async fn update_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
    web_mode: Option<(bool, bool)>,
    facts: Option<crate::rescue::RequestFacts>,
) -> Outcome {
    if let Some((json_fmt, xhr)) = web_mode
        && call.ctx.login.is_none()
        && !json_fmt
        && !xhr
    {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    // `params[:sis_group_category_id]` is saved after the response renders (API only)
    let sis_update = facts.as_ref().and_then(|facts| {
        call.params.value("sis_group_category_id")
            .filter(|p| !matches!(p, Param::Null | Param::Bool(false)))
            .map(|p| (facts, p.ruby_to_s()))
    });
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(if let Some((_, xhr)) = web_mode { finish_web_resp(res, xhr) } else { res }),
    };
    let ctx = super::category_context(&call, &cat).await?;
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (allowed, can_manage_sis) = perm
        .ask(|p| {
            (
                ctx.grants_any(p, Some(UserId(me)), ActionCat::Manage.rights(cat.non_collaborative)),
                p.grants(p.account(AccountId(ctx.root_account_id())), Some(UserId(me)), "manage_sis"),
            )
        })
        .await?;
    if !allowed {
        if let Some((json_fmt, xhr)) = web_mode {
            if !json_fmt && !xhr {
                // `get_category_context` sets `@context` without `get_context`'s badge counts
                return Err(Fallback::unauthorized_at(ErrorAt { no_badge: true, ..ErrorAt::new(ctx.kind(), ctx.id(), None) }));
            }
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        }
        return Ok(unauthorized(&call));
    }
    if web_mode.is_some()
        && cat.role.as_deref().is_some_and(|r| !r.is_empty() && r != "imported")
    {
        let res = call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({"status": "unauthorized"}),
        ));
        return Ok(finish_web_resp(res, web_mode.unwrap().1));
    }
    let sis_taken = match &sis_update {
        Some((_, sis)) if can_manage_sis => {
            gdb::category_sis_id_exists(pool, ctx.root_account_id(), sis, Some(cat.id)).await?
        }
        _ => false,
    };

    let deadline_enabled = match &ctx {
        ContextObj::Course(c) => feature_enabled(&call, ContextRef::Account(c.account_id), "self_signup_deadline").await?,
        ContextObj::Account(_) => false,
    };
    let parsed = parse_cat_params(&call, ctx.as_course().is_some(), deadline_enabled, web_mode.is_some()).await?;
    // `assign_unassigned_members` in the `after_save` recomputes the category's
    // assignments (under `with_executing_user(nil)`)
    let recompute = if parsed.assign_unassigned && ctx.as_course().is_some() {
        CategoryRecompute::plan(&call, &ctx, cat.id).await?
    } else {
        None
    };

    // Validations of `app/models/group_category.rb`, in its order
    let effective_name = parsed
        .name
        .as_deref()
        .or(cat.name.as_deref())
        .unwrap_or("");
    let name_changed = parsed.name.is_some() && parsed.name.as_deref() != cat.name.as_deref();
    let mut errors = vec![];
    if name_changed || effective_name.trim().is_empty() {
        let e = name_error(pool, &ctx, effective_name, cat.non_collaborative, parsed.create_group_count, cat.id).await?;
        errors.extend(e.map(|e| ("name", e)));
    }
    if parsed.group_limit.is_some_and(|l| l <= 1) {
        errors.push(("group_limit", GROUP_LIMIT_ERROR.to_string()));
    }
    if parsed.self_signup.is_some() && parsed.self_signup != cat.self_signup {
        if ctx.as_course().is_none() && cat.role.as_deref() != Some("communities") {
            errors.push(("enable_self_signup", SELF_SIGNUP_ERROR.to_string()));
        } else if let ContextObj::Course(course) = &ctx
            && parsed.self_signup.as_deref() == Some("restricted")
            && gdb::category_has_heterogenous_group(pool, cat.id, course.id).await?
        {
            errors.push((
                "restrict_self_signup",
                "Can't restrict self-signup while a mixed-section group exists in the category".to_string(),
            ));
        }
    }
    if !errors.is_empty() {
        let res = super::validation_errors(&call, &errors);
        return Ok(match web_mode {
            Some((_, xhr)) => finish_web_resp(res, xhr),
            None => res,
        });
    }

    let group_count = parsed.group_count(pool, ctx.id(), Some(&cat)).await?;

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let updated = gdb::update_group_category(
        &mut tx,
        cat.id,
        Some(effective_name),
        parsed.self_signup.as_deref(),
        parsed.self_signup_end_at,
        parsed.group_limit,
        parsed.auto_leader.as_deref(),
        None,
        now,
    )
    .await?;
    if parsed.group_limit != cat.group_limit {
        gdb::update_category_groups_max_membership(&mut tx, cat.id, parsed.group_limit).await?;
    }
    if let Some(count) = group_count {
        let new_groups = create_groups(&mut tx, &ctx, cat.id, effective_name, parsed.group_limit, count, now).await?;
        // each group's `after_create` refreshes the category's topics, before
        // `assign_unassigned_members`; both run in the category's `after_save`
        if gdb::category_has_active_group_discussions(pool, cat.id).await.map_err(Fallback::after_write)? {
            tx.commit().await.map_err(Fallback::after_write)?;
            refresh_group_discussion_topics(pool, cat.id, &new_groups, now).await?;
            tx = pool.begin().await.map_err(Fallback::after_write)?;
        }
        if parsed.assign_unassigned && ctx.as_course().is_some() {
            let multiple = matches!(cat.role.as_deref(), Some("student_organized" | "communities"));
            let dist = distribute_unassigned(&mut tx, &ctx, cat.id, multiple, parsed.by_section, &call, updated.auto_leader.as_deref(), false).await?;
            tx.commit().await.map_err(Fallback::after_write)?;
            finish_assignment(&call, cat.id, &dist, recompute.as_ref(), None, parsed.by_section).await?;
            tx = pool.begin().await.map_err(Fallback::after_write)?;
        }
    }
    tx.commit().await?;

    if let Some((_, xhr)) = web_mode {
        return Ok(finish_web_resp(
            call.json(json!({ "group_category": category_attributes_json(&updated) })),
            xhr,
        ));
    }
    let mut includes = vec!["progress_url".to_string()];
    includes.extend(params_array(&call, "includes"));
    let mut rendered = render_categories_json(&call, &[updated], &includes).await?;
    let res = call.json(Value::Object(rendered.pop().unwrap()));
    if let Some((facts, sis)) = sis_update {
        if !can_manage_sis {
            // Rails has already rendered the category. Its second render
            // creates a report and preserves that response and the first save.
            let action = crate::rescue::Action {
                controller: "group_categories",
                action: "update",
                path_params: &[("group_category_id", &raw_id)],
                format_json: true,
                context: Some((ctx.kind(), ctx.id())),
            };
            let raised = crate::rescue::Raised {
                class: "AbstractController::DoubleRenderError",
                message: crate::rescue::DOUBLE_RENDER,
            };
            crate::rescue::log_only(&call.ctx, facts, &action, &raised).await.map_err(Fallback::after_write)?;
        } else if !sis_taken {
            // A duplicate makes the second save fail validation. The original
            // render is already complete and the first save stays committed.
            gdb::set_group_category_sis_id(pool, cat.id, &sis, now).await?;
        }
    }
    Ok(res)
}

pub async fn destroy(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| destroy_action(call, cat_id, lang, None)).await
}

pub async fn web_destroy(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(call, cat_id, lang, Some((json_fmt, xhr)))
    })
    .await
}

pub async fn web_ctx_destroy(
    State(app): State<AppState>,
    Path((_ctx_id, cat_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(call, cat_id, lang, Some((json_fmt, xhr)))
    })
    .await
}

async fn destroy_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
    web_mode: Option<(bool, bool)>,
) -> Outcome {
    if let Some((json_fmt, xhr)) = web_mode
        && call.ctx.login.is_none()
        && !json_fmt
        && !xhr
    {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(if let Some((_, xhr)) = web_mode { finish_web_resp(res, xhr) } else { res }),
    };
    let ctx = super::category_context(&call, &cat).await?;
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, Some(UserId(me)), ActionCat::Delete.rights(cat.non_collaborative)))
        .await?;
    if !allowed {
        if let Some((json_fmt, xhr)) = web_mode {
            if !json_fmt && !xhr {
                // `get_category_context` sets `@context` without `get_context`'s badge counts
                return Err(Fallback::unauthorized_at(ErrorAt { no_badge: true, ..ErrorAt::new(ctx.kind(), ctx.id(), None) }));
            }
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        }
        return Ok(unauthorized(&call));
    }

    let protected = cat
        .role
        .as_deref()
        .is_some_and(|r| !r.is_empty() && r != "imported");
    if protected {
        let res = call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({"status": "unauthorized"}),
        ));
        return Ok(if let Some((_, xhr)) = web_mode { finish_web_resp(res, xhr) } else { res });
    }

    if cat.non_collaborative {
        let group_ids = gdb::category_active_group_ids(pool, cat.id).await?;
        destroy_tag_overrides(&call, &group_ids, ctx.id(), ctx.root_account_id()).await?;
    }

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let deleted = gdb::soft_delete_group_category(&mut tx, cat.id, now).await?;
    gdb::touch_context(&mut tx, ctx.kind(), ctx.id(), now).await?;
    tx.commit().await?;

    if let Some((_, xhr)) = web_mode {
        return Ok(finish_web_resp(call.json(json!({ "deleted": true })), xhr));
    }
    let mut rendered = render_categories_json(&call, &[deleted], &[]).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

/// Group#destroy runs AssignmentOverride#destroy before saving a tag.
/// Prepare the recomputes after validation and before the first write.
pub(super) async fn destroy_tag_overrides(
    call: &Call,
    groups: &[i64],
    course_id: i64,
    root_account_id: i64,
) -> Result<(), Fallback> {
    use crate::routes::assignments::{overrides, slm};
    if groups.is_empty() {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let rows = gdb::tag_overrides(pool, groups).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let mut runs = Vec::new();
    for &(_, aid, update_grades) in &rows {
        let Some(aid) = aid else { continue };
        if canvas_db::assignments_store::assignment_has_any_submissions(pool, aid).await? {
            let checkpoints = slm::checkpoints(call, course_id, &[aid]).await?;
            runs.push((aid, update_grades, checkpoints));
        }
    }
    let deprioritize_nonactive = if runs.is_empty() || !call.ctx.app.test_mode {
        false
    } else {
        let mut perm = Perm::load(call, &Default::default()).await?;
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments")).await?
    };
    for (id, aid, _) in rows {
        // Non-assignment targets have no assignment to touch.
        // Loading through Group#assignment_overrides assigns set_id first.
        let lead: &[&str] = if aid.is_some() {
            &["set_id", "workflow_state", "assignment_version", "quiz_id", "title"]
        } else {
            &["set_id", "workflow_state", "title"]
        };
        overrides::destroy_override_rows(pool, id, aid.unwrap_or_default(), lead, &zone, now)
            .await.map_err(Fallback::after_write)?;
    }
    for (aid, update_grades, checkpoints) in runs {
        if call.ctx.app.test_mode {
            slm::recompute(pool, &slm::SlmRun {
                course_id, root_account_id, assignment_ids: &[aid], update_grades,
                deprioritize_nonactive, checkpoints, executing_user: None, late_policy: true,
            }, now).await?;
        } else {
            crate::routes::assignments::enqueue_slm_recompute(
                pool, course_id, vec![aid], update_grades, None, "rust:group#destroy", now,
            ).await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

pub async fn bulk_manage_differentiation_tag(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bulk_manage_action(call, course_id, lang)
    })
    .await
}

async fn bulk_manage_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = ContextObj::Course(course);
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    // Bulk manage loads the course directly, without require_context.
    call.ctx.skip_context_enrollment();
    let Some(Param::Hash(ops)) = call.params.value("operations") else {
        return Ok(call.error(ApiError::param_missing("operations")));
    };
    let list_of = |key: &str| -> Vec<&Param> {
        match ops.get(key) {
            Some(Param::List(v)) => v.iter().collect(),
            _ => vec![],
        }
    };
    let create_ops = list_of("create");
    let update_ops = list_of("update");
    let delete_ops = list_of("delete");

    if create_ops.len() + update_ops.len() + delete_ops.len() > MAX_BULK_ACTIONS {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"errors": format!("You can only perform a maximum of {MAX_BULK_ACTIONS} operations at a time.")}),
        )));
    }

    let Some(Param::Hash(gc_map)) = call.params.value("group_category") else {
        return Ok(call.error(ApiError::param_missing("group_category")));
    };
    let gc_id_raw = gc_map.get("id").and_then(Param::text).filter(|s| !s.is_empty());
    let gc_name = gc_map.get("name").and_then(Param::text).filter(|s| !s.is_empty());

    let existing_cat = if let Some(raw_id) = gc_id_raw {
        let cat = match find_group_category(&call, raw_id).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        if !cat.non_collaborative {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": "This endpoint only works for Differentiation Tags"}),
            )));
        }
        if cat.context_type.as_deref() != Some("Course") || cat.context_id != Some(ctx.id()) {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": "GroupCategory not part of the course"}),
            )));
        }
        Some(cat)
    } else {
        None
    };

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (can_add, can_manage, can_delete) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            (
                ctx.grants(p, u, "manage_tags_add"),
                ctx.grants(p, u, "manage_tags_manage"),
                ctx.grants(p, u, "manage_tags_delete"),
            )
        })
        .await?;
    if (!create_ops.is_empty() && !can_add)
        || (!update_ops.is_empty() && !can_manage)
        || (!delete_ops.is_empty() && !can_delete)
    {
        return Ok(unauthorized(&call));
    }

    // Validate all ops up front matching Rails' exact `RecordInvalid` / `RecordNotFound` messages
    let bad_val = |msg: &str| {
        call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": format!("Validation failed: {msg}") }),
        ))
    };
    let not_found_grp = |id_opt: Option<&str>| {
        let msg = match id_opt {
            None => "Couldn't find Group without an ID".to_string(),
            Some(raw) => format!("Couldn't find Group with 'id'={raw} [WHERE \"groups\".\"group_category_id\" = $1]"),
        };
        call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "error": msg })))
    };
    if existing_cat.is_none() {
        match gc_name {
            None => return Ok(bad_val("Name Name is required")),
            Some(n) if n.trim().is_empty() => return Ok(bad_val("Name Name is required")),
            Some(n) if n.chars().count() > 255 => return Ok(bad_val("Name Enter a shorter category name")),
            Some(_) => {}
        }
    } else if let Some(n) = gc_name {
        if n.chars().count() > 255 {
            return Ok(bad_val("Name Enter a shorter category name"));
        }
    }
    let current_total_tags = gdb::count_course_diff_tags(pool, ctx.id()).await?;
    let current_cat_tags = match &existing_cat {
        Some(c) => gdb::count_active_non_collab_in_category(pool, c.id).await?,
        None => 0,
    };
    let limit_error: Option<String> = {
        let cat_after = current_cat_tags - delete_ops.len() as i64;
        let total_after = current_total_tags - delete_ops.len() as i64;
        if existing_cat.is_none() && current_total_tags >= 40 {
            Some("You have reached the tag limit for this course".to_string())
        } else {
            (0..create_ops.len() as i64).find_map(|k| {
                let mut msgs = Vec::new();
                if cat_after + k >= 10 {
                    msgs.push("Variant limit reached for tag");
                }
                if total_after + k >= 40 {
                    msgs.push("You have reached the tag limit for this course");
                }
                (!msgs.is_empty()).then(|| msgs.join(", "))
            })
        }
    };

    let cat_groups: HashSet<i64> = match &existing_cat {
        Some(cat) => gdb::list_category_groups(pool, cat.id)
            .await?
            .into_iter()
            .map(|g| g.id)
            .collect(),
        None => HashSet::new(),
    };

    let mut delete_ids = Vec::with_capacity(delete_ops.len());
    for op in &delete_ops {
        let Some(raw) = op.get("id").and_then(Param::text).filter(|s| !s.is_empty()) else {
            return Ok(not_found_grp(None));
        };
        let Ok(gid) = local_id(raw) else {
            return Ok(not_found_grp(Some(raw)));
        };
        if !cat_groups.contains(&gid) {
            return Ok(not_found_grp(Some(raw)));
        }
        delete_ids.push(gid);
    }

    let mut create_names = Vec::with_capacity(create_ops.len());
    for op in &create_ops {
        let name = op.get("name").and_then(Param::text).unwrap_or("");
        if name.trim().is_empty() {
            return Ok(bad_val("Name Name is required"));
        }
        if name.chars().count() > 255 {
            return Ok(bad_val("Name Enter a shorter group name"));
        }
        create_names.push(name.to_string());
    }

    let mut update_pairs = Vec::with_capacity(update_ops.len());
    for op in &update_ops {
        let Some(raw) = op.get("id").and_then(Param::text).filter(|s| !s.is_empty()) else {
            return Ok(not_found_grp(None));
        };
        let Ok(gid) = local_id(raw) else {
            return Ok(not_found_grp(Some(raw)));
        };
        if !cat_groups.contains(&gid) {
            return Ok(not_found_grp(Some(raw)));
        }
        let name = op.get("name").and_then(Param::text).unwrap_or("");
        if name.trim().is_empty() {
            return Ok(bad_val("Name Name is required"));
        }
        if name.chars().count() > 255 {
            return Ok(bad_val("Name Enter a shorter group name"));
        }
        update_pairs.push((gid, name.to_string()));
    }
    if let Some(msg) = limit_error {
        return Ok(bad_val(&msg));
    }

    destroy_tag_overrides(&call, &delete_ids, ctx.id(), ctx.root_account_id()).await?;
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let cat = match existing_cat {
        None => {
            gdb::insert_group_category(
                &mut tx,
                &NewGroupCategory {
                    context_type: "Course",
                    context_id: ctx.id(),
                    name: gc_name.unwrap(),
                    role: None,
                    self_signup: None,
                    self_signup_end_at: None,
                    group_limit: None,
                    auto_leader: None,
                    root_account_id: ctx.root_account_id(),
                    sis_source_id: None,
                    non_collaborative: true,
                    now,
                },
            )
            .await?
        }
        Some(c) => {
            if let Some(new_name) = gc_name {
                if Some(new_name) != c.name.as_deref() {
                    gdb::update_group_category(
                        &mut tx,
                        c.id,
                        Some(new_name),
                        c.self_signup.as_deref(),
                        c.self_signup_end_at,
                        c.group_limit,
                        c.auto_leader.as_deref(),
                        None,
                        now,
                    )
                    .await?
                } else {
                    c
                }
            } else {
                c
            }
        }
    };

    let mut deleted = Vec::with_capacity(delete_ids.len());
    for gid in delete_ids {
        deleted.push(gdb::soft_delete_group(&mut tx, gid, now).await?);
    }
    let mut created = Vec::with_capacity(create_names.len());
    for name in create_names {
        let uuid = generate_uuid();
        created.push(
            gdb::insert_group(
                &mut tx,
                &NewGroup {
                    name: &name,
                    description: None,
                    context_type: "Course",
                    context_id: ctx.id(),
                    account_id: ctx.account_id(),
                    root_account_id: ctx.root_account_id(),
                    group_category_id: Some(cat.id),
                    join_level: "invitation_only",
                    is_public: false,
                    max_membership: None,
                    storage_quota: None,
                    sis_source_id: None,
                    non_collaborative: true,
                    uuid: &uuid,
                    now,
                },
            )
            .await?,
        );
    }
    let mut updated = Vec::with_capacity(update_pairs.len());
    for (gid, name) in update_pairs {
        updated.push(
            gdb::update_group(
                &mut tx,
                &UpdateGroup {
                    id: gid,
                    name: Some(&name),
                    description: None,
                    join_level: None,
                    is_public: None,
                    max_membership: None,
                    storage_quota: None,
                    avatar_attachment_id: None,
                    leader_id: None,
                    group_category_id: None,
                    sis_source_id: None,
                    stuck_sis_fields: None,
                    now,
                },
            )
            .await?,
        );
    }
    tx.commit().await?;

    // Rails renders `{ created: [...group.as_json], updated: [...], deleted: [...], group_category: @group_category.attributes }`
    let cat_name = cat.name.as_deref();
    let mut res = Map::new();
    res.insert(
        "created".into(),
        Value::Array(created.iter().map(|g| group_as_json(g, cat_name)).collect()),
    );
    res.insert(
        "updated".into(),
        Value::Array(updated.iter().map(|g| group_as_json(g, cat_name)).collect()),
    );
    res.insert(
        "deleted".into(),
        Value::Array(deleted.iter().map(|g| group_as_json(g, cat_name)).collect()),
    );
    res.insert("group_category".into(), category_attributes_json(&cat));
    Ok(call.json(Value::Object(res)))
}

fn group_as_json(g: &GroupRow, category_name: Option<&str>) -> Value {
    let mut inner = Map::new();
    inner.insert("id".into(), json!(g.id));
    inner.insert("name".into(), json!(g.name));
    inner.insert("workflow_state".into(), json!(g.workflow_state));
    inner.insert("created_at".into(), canvas_serializers::time(Some(g.created_at)));
    inner.insert("updated_at".into(), canvas_serializers::time(Some(g.updated_at)));
    inner.insert("context_id".into(), json!(g.context_id));
    inner.insert("context_type".into(), json!(g.context_type));
    inner.insert("max_membership".into(), json!(g.max_membership));
    inner.insert("is_public".into(), json!(g.is_public));
    inner.insert("account_id".into(), json!(g.account_id));
    inner.insert("wiki_id".into(), json!(g.wiki_id));
    inner.insert("deleted_at".into(), canvas_serializers::time(g.deleted_at));
    inner.insert("join_level".into(), json!(g.join_level));
    inner.insert("default_view".into(), json!(g.default_view));
    inner.insert("migration_id".into(), Value::Null);
    inner.insert("storage_quota".into(), json!(g.storage_quota));
    inner.insert("root_account_id".into(), json!(g.root_account_id));
    inner.insert("sis_source_id".into(), json!(g.sis_source_id));
    inner.insert("sis_batch_id".into(), json!(g.sis_batch_id));
    let stuck_val = match g.stuck_sis_fields.as_deref() {
        Some(s) if !s.is_empty() => Value::Array(
            s.split(',')
                .filter(|x| !x.is_empty())
                .map(|x| Value::String(x.to_string()))
                .collect(),
        ),
        _ => Value::Null,
    };
    inner.insert("stuck_sis_fields".into(), stuck_val);
    inner.insert("group_category_id".into(), json!(g.group_category_id));
    inner.insert("description".into(), json!(g.description));
    inner.insert("avatar_attachment_id".into(), json!(g.avatar_attachment_id));
    inner.insert("leader_id".into(), json!(g.leader_id));
    inner.insert("lti_context_id".into(), json!(g.lti_context_id));
    inner.insert("non_collaborative".into(), json!(g.non_collaborative));
    if let Some(cname) = category_name {
        inner.insert("group_category".into(), json!(cname));
    }
    json!({ "group": inner })
}

fn category_attributes_json(c: &GroupCategoryRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("name".into(), json!(c.name));
    m.insert("role".into(), json!(c.role));
    m.insert("deleted_at".into(), canvas_serializers::time(c.deleted_at));
    m.insert("self_signup".into(), json!(c.self_signup));
    m.insert("group_limit".into(), json!(c.group_limit));
    m.insert("auto_leader".into(), json!(c.auto_leader));
    m.insert("created_at".into(), canvas_serializers::time(c.created_at));
    m.insert("updated_at".into(), canvas_serializers::time(c.updated_at));
    m.insert("sis_source_id".into(), json!(c.sis_source_id));
    m.insert("root_account_id".into(), json!(c.root_account_id));
    m.insert("sis_batch_id".into(), json!(c.sis_batch_id));
    m.insert("non_collaborative".into(), json!(c.non_collaborative));
    m.insert("self_signup_end_at".into(), canvas_serializers::time(c.self_signup_end_at));
    Value::Object(m)
}

pub async fn clone_with_name(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = req_is_xhr(&req);
    api::serve_json(app, req, move |call| clone_with_name_action(call, cat_id, lang, xhr)).await
}

async fn clone_with_name_action(call: Call, raw_id: String, lang: Option<String>, xhr: bool) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = super::category_context(&call, &cat).await?;
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, Some(UserId(me)), ActionCat::Add.rights(cat.non_collaborative)))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let name = call.params.get("name").unwrap_or("");
    // `group_category.dup` saved: validations of a new record, in the model's order
    let mut errors = vec![];
    if cat.non_collaborative && gdb::count_course_diff_tags(pool, ctx.id()).await? >= 40 {
        errors.push(("base", "You have reached the tag limit for this course".to_string()));
    }
    if let Some(e) = name_error(pool, &ctx, name, cat.non_collaborative, None, 0).await? {
        errors.push(("name", e));
    }
    if cat.group_limit.is_some_and(|l| l <= 1) {
        errors.push(("group_limit", GROUP_LIMIT_ERROR.to_string()));
    }
    if ctx.as_course().is_none() && cat.self_signup.as_deref().is_some_and(|v| !v.trim().is_empty()) {
        // A dup has no id, so it cannot equal the account's communities
        // category, even when that category is the one being cloned.
        gdb::find_or_create_role_category(
            pool, ctx.kind(), ctx.id(), ctx.root_account_id(), "communities", "Communities", call.ctx.clock.now_naive(),
        ).await?;
        errors.push(("enable_self_signup", SELF_SIGNUP_ERROR.to_string()));
    }
    if !errors.is_empty() {
        return Ok(super::validation_errors(&call, &errors));
    }

    let groups = gdb::list_category_groups(pool, cat.id).await?;
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let new_cat = gdb::insert_group_category(
        &mut tx,
        &NewGroupCategory {
            context_type: ctx.kind(),
            context_id: ctx.id(),
            name,
            role: cat.role.as_deref(),
            self_signup: cat.self_signup.as_deref(),
            self_signup_end_at: cat.self_signup_end_at,
            group_limit: cat.group_limit,
            auto_leader: cat.auto_leader.as_deref(),
            root_account_id: cat.root_account_id,
            sis_source_id: None,
            non_collaborative: cat.non_collaborative,
            now,
        },
    )
    .await?;

    for g in &groups {
        let uuid = generate_uuid();
        let new_g = gdb::insert_group(
            &mut tx,
            &NewGroup {
                name: g.name.as_deref().unwrap_or(""),
                description: g.description.as_deref(),
                context_type: &g.context_type,
                context_id: g.context_id,
                account_id: g.account_id,
                root_account_id: g.root_account_id,
                group_category_id: Some(new_cat.id),
                join_level: g.join_level.as_deref().unwrap_or("invitation_only"),
                is_public: g.is_public.unwrap_or(false),
                max_membership: g.max_membership,
                storage_quota: g.storage_quota,
                sis_source_id: None,
                non_collaborative: g.non_collaborative,
                uuid: &uuid,
                now,
            },
        )
        .await?;
        let mems = gdb::list_group_memberships(pool, g.id, &["accepted", "invited", "requested"]).await?;
        for m in &mems {
            let gm_uuid = generate_uuid();
            let ws = if new_cat.role.as_deref() == Some("communities") {
                m.workflow_state.as_str()
            } else {
                "accepted"
            };
            gdb::insert_group_membership(
                &mut tx,
                new_g.id,
                m.user_id,
                ws,
                m.moderator.unwrap_or(false),
                new_g.root_account_id,
                &gm_uuid,
                now,
            )
            .await?;
        }
        if let Some(al) = new_cat.auto_leader.as_deref() {
            gdb::sync_group_leadership(&mut tx, new_g.id, Some(al), random_u64(), now).await?;
        } else if let Some(lid) = g.leader_id {
            gdb::update_group(
                &mut tx,
                &UpdateGroup {
                    id: new_g.id,
                    name: None,
                    description: None,
                    join_level: None,
                    is_public: None,
                    max_membership: None,
                    storage_quota: None,
                    avatar_attachment_id: None,
                    leader_id: Some(Some(lid)),
                    group_category_id: None,
                    sis_source_id: None,
                    stuck_sis_fields: None,
                    now,
                },
            )
            .await?;
        }
    }
    tx.commit().await?;

    // Rails `render json: new_group_category` wraps with `{"group_category": {...}}`
    let res = call.json(json!({ "group_category": category_attributes_json(&new_cat) }));
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}

pub async fn assign_unassigned_members(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| assign_action(call, cat_id, lang)).await
}

async fn assign_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = super::category_context(&call, &cat).await?;
    check_context_english(&call, &ctx).await?;
    let me = viewer_id(&call).expect("require_user");

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, Some(UserId(me)), ActionCat::Manage.rights(cat.non_collaborative)))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if cat.role.as_deref() == Some("student_organized") {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
    }
    if ctx.as_course().is_some() && cat.self_signup.as_deref() == Some("restricted") {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
    }

    let by_section = call.params.boolean("group_by_section");
    if !call.params.boolean("sync") {
        // GroupCategory#assign_unassigned_members_in_background (`app/models/group_category.rb:539`)
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
        let mut progress = canvas_jobs::progress::create(
            &mut tx,
            "assign_unassigned_members",
            "GroupCategory",
            cat.id,
            None,
            now,
        )
        .await?;
        // `start_progress`: completion = 0, then `current_progress.start` -> workflow_state = 'running'
        gdb::set_progress_completion(&mut tx, progress.id, 0.0, now).await?;
        canvas_jobs::progress::fire(
            &mut tx,
            progress.id,
            canvas_jobs::progress::Event::Start,
            now,
        )
        .await?;
        progress.completion = Some(0.0);
        progress.workflow_state = "running".into();
        let (job, opts) = canvas_jobs::ruby::group_category_assign_unassigned_members(
            cat.id,
            by_section,
            Some(me),
            canvas_jobs::ruby::shard_id_from_default(default_shard),
        );
        canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        tx.commit().await?;
        return Ok(call.json(progress.json(None, &call.origin)));
    }
    // write-safety-reset: the background branch above returns
    // `distribute_members_among_groups(unassigned_users, groups.active)` with no
    // groups or nobody to place returns `[]` (and completes no progress here);
    // otherwise it shuffles members and broadcasts
    let pool = call.ctx.app.db.default_pool();
    let recompute = CategoryRecompute::plan(&call, &ctx, cat.id).await?;
    let mut tx = pool.begin().await?;
    crate::after_write::note_context(ctx.kind(), ctx.id());
    let dist = distribute_unassigned(&mut tx, &ctx, cat.id, cat.role.as_deref() == Some("communities"),
                                     by_section, &call, cat.auto_leader.as_deref(), true).await?;
    tx.commit().await?;
    // `with_executing_user(updating_user)`
    let result = finish_assignment(&call, cat.id, &dist, recompute.as_ref(), Some(me), by_section).await?;
    if dist.raised {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'group_by' for nil".into(),
        }));
    }
    if by_section {
        // The section branch returns the value of `if current_progress`;
        // the controller calls group_by on it.
        let on = match result {
            SectionResult::Nil => "nil",
            SectionResult::True => "true",
            SectionResult::Progress => "an instance of Progress",
        };
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: format!("undefined method 'group_by' for {on}"),
        }));
    }
    let added = dist.assigned;
    let mut changes = Vec::with_capacity(added.len());
    for (group_id, ids) in added {
        let rows = canvas_db::groups_web_rows::group_member_rows(pool, group_id)
            .await.map_err(Fallback::after_write)?;
        let mut rows: Vec<_> = rows.into_iter().filter(|r| ids.contains(&r.0)).collect();
        rows.sort_by_key(|r| r.0);
        let members = super::web_extra::group_member_json_list(pool, Some(ctx.id()), &rows)
            .await.map_err(Fallback::after_write)?;
        changes.push(json!({"id": group_id, "new_members": members}));
    }
    Ok(call.json(Value::Array(changes)))
}

pub async fn export(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| export_action(call, cat_id, lang)).await
}

async fn export_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if call.ctx.login.is_none() {
        return Ok(csv_text_error(StatusCode::UNAUTHORIZED, "Unauthenticated"));
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let cat = match find_group_category(&call, &raw_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = super::category_context(&call, &cat).await?;
    crate::after_write::note_context(ctx.kind(), ctx.id());
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (allowed, include_sis) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            (
                ctx.grants_any(p, u, ActionCat::Manage.rights(cat.non_collaborative)),
                ctx.grants_any(p, u, &["read_sis", "manage_sis"]),
            )
        })
        .await?;
    if !allowed {
        return Ok(csv_text_error(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }

    if ctx.as_course().is_none() {
        return Err(Fallback::raised(
            "NoMethodError", "undefined method 'participating_students' for an instance of Account".into(),
        ));
    }
    let sections: HashMap<i64, String> = gdb::course_section_names(pool, ctx.id())
        .await?
        .into_iter()
        .collect();
    let students = gdb::export_course_students(pool, ctx.id()).await?;
    let gms = gdb::export_category_memberships(pool, cat.id).await?;
    let groups_exist = !gms.is_empty();
    let gms_by_user: HashMap<i64, _> = gms.into_iter().map(|gm| (gm.user_id, gm)).collect();

    let uids: Vec<i64> = students.iter().map(|s| s.id).collect();
    let pseudonyms = load_trusted_pseudonyms(pool, &uids, ctx.root_account_id(), &students).await?;

    let mut csv = String::new();
    let mut header_row: Vec<&str> = vec!["name", "canvas_user_id"];
    if include_sis {
        header_row.push("user_id");
    }
    header_row.extend(["login_id", "sections", "group_name"]);
    if groups_exist {
        header_row.push("canvas_group_id");
        if include_sis {
            header_row.push("group_id");
        }
    }
    write_csv_row(&mut csv, &header_row);

    for s in &students {
        let mut row: Vec<String> = Vec::with_capacity(8);
        row.push(s.sortable_name.clone().unwrap_or_default());
        row.push(s.id.to_string());
        let p = pseudonyms.get(&s.id);
        if include_sis {
            row.push(p.and_then(|x| x.sis_user_id.clone()).unwrap_or_default());
        }
        row.push(p.map(|x| x.unique_id.clone()).unwrap_or_default());
        let sec_names: Vec<&str> = s
            .course_section_ids
            .iter()
            .filter_map(|sid| sections.get(sid).map(String::as_str))
            .collect();
        row.push(to_sentence(&sec_names));
        let gm = gms_by_user.get(&s.id);
        row.push(gm.and_then(|g| g.group_name.clone()).unwrap_or_default());
        if groups_exist {
            row.push(gm.map(|g| g.group_id.to_string()).unwrap_or_default());
            if include_sis {
                row.push(gm.and_then(|g| g.group_sis_source_id.clone()).unwrap_or_default());
            }
        }
        let refs: Vec<&str> = row.iter().map(String::as_str).collect();
        write_csv_row(&mut csv, &refs);
    }

    let filename = format!("{}.csv", cat.name.as_deref().unwrap_or("export"));
    Ok(csv_response(csv, &filename))
}

pub async fn export_tags(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| export_tags_action(call, course_id, lang)).await
}

async fn export_tags_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if call.ctx.login.is_none() {
        return Ok(csv_text_error(StatusCode::UNAUTHORIZED, "Unauthenticated"));
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = ContextObj::Course(course.clone());
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (allowed, include_sis) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            (
                ctx.grants_any(p, u, ActionCat::Manage.rights(true)),
                ctx.grants_any(p, u, &["read_sis", "manage_sis"]),
            )
        })
        .await?;
    if !allowed {
        return Ok(csv_text_error(StatusCode::UNAUTHORIZED, "Unauthorized"));
    }
    if !account_allows_diff_tags(&call, course.account_id).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({"status": "unauthorized"}),
        )));
    }

    let students = gdb::export_course_students(pool, course.id).await?;
    let gms = gdb::export_course_tag_memberships(pool, course.id).await?;
    let mut gms_by_user: HashMap<i64, Vec<_>> = HashMap::new();
    for gm in gms {
        gms_by_user.entry(gm.user_id).or_default().push(gm);
    }
    let uids: Vec<i64> = students.iter().map(|s| s.id).collect();
    let pseudonyms = load_trusted_pseudonyms(pool, &uids, ctx.root_account_id(), &students).await?;

    let mut csv = String::new();
    let mut header_row: Vec<&str> = vec!["name", "canvas_user_id"];
    if include_sis {
        header_row.push("user_id");
    }
    header_row.extend(["login_id", "tag_name", "canvas_tag_id"]);
    if include_sis {
        header_row.push("tag_id");
    }
    header_row.extend(["tag_set_name", "canvas_tag_set_id"]);
    if include_sis {
        header_row.push("tag_set_id");
    }
    write_csv_row(&mut csv, &header_row);

    for s in &students {
        let p = pseudonyms.get(&s.id);
        let list = gms_by_user.get(&s.id).map(Vec::as_slice).unwrap_or(&[]);
        if list.is_empty() {
            let mut row: Vec<String> = vec![
                s.sortable_name.clone().unwrap_or_default(),
                s.id.to_string(),
            ];
            if include_sis {
                row.push(p.and_then(|x| x.sis_user_id.clone()).unwrap_or_default());
            }
            row.push(p.map(|x| x.unique_id.clone()).unwrap_or_default());
            let refs: Vec<&str> = row.iter().map(String::as_str).collect();
            write_csv_row(&mut csv, &refs);
        } else {
            for gm in list {
                let mut row: Vec<String> = vec![
                    s.sortable_name.clone().unwrap_or_default(),
                    s.id.to_string(),
                ];
                if include_sis {
                    row.push(p.and_then(|x| x.sis_user_id.clone()).unwrap_or_default());
                }
                row.push(p.map(|x| x.unique_id.clone()).unwrap_or_default());
                row.push(gm.group_name.clone().unwrap_or_default());
                row.push(gm.group_id.to_string());
                if include_sis {
                    row.push(gm.group_sis_source_id.clone().unwrap_or_default());
                }
                row.push(gm.category_name.clone().unwrap_or_default());
                row.push(gm.category_id.to_string());
                if include_sis {
                    row.push(gm.category_sis_source_id.clone().unwrap_or_default());
                }
                let refs: Vec<&str> = row.iter().map(String::as_str).collect();
                write_csv_row(&mut csv, &refs);
            }
        }
    }

    let filename = format!("{} Tags.csv", course.name.as_deref().unwrap_or("Course"));
    Ok(csv_response(csv, &filename))
}

async fn load_trusted_pseudonyms(
    pool: &canvas_db::PgPool,
    user_ids: &[i64],
    root_account_id: i64,
    students: &[gdb::ExportStudentRow],
) -> Result<HashMap<i64, sdb::Pseudonym>, Fallback> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id)
        .unwrap_or(0);
    let logins = sdb::pseudonyms(pool, user_ids).await?;
    let mut by_id: HashMap<i64, sdb::Pseudonym> = HashMap::new();
    let mut by_user: HashMap<i64, Vec<sdb::Pseudonym>> = HashMap::new();
    for p in logins {
        by_id.insert(p.id, p.clone());
        by_user.entry(p.user_id).or_default().push(p);
    }

    let mut result = HashMap::new();
    for s in students {
        let mut chosen = s
            .sis_pseudonym_id
            .and_then(|pid| by_id.get(&pid))
            .filter(|p| p.workflow_state != "deleted")
            .cloned();
        if chosen.is_none() {
            if let Some(list) = by_user.get(&s.id) {
                let mut live: Vec<&sdb::Pseudonym> = list
                    .iter()
                    .filter(|p| p.workflow_state != "deleted")
                    .collect();
                live.sort_by_key(|p| (p.sis_user_id.is_none(), p.unique_id.to_lowercase(), p.position));
                chosen = live
                    .iter()
                    .find(|p| p.account_id == root_account_id)
                    .or_else(|| {
                        if root_account_id != site_admin {
                            live.iter().find(|p| p.account_id == site_admin)
                        } else {
                            None
                        }
                    })
                    .or_else(|| live.first())
                    .copied()
                    .cloned();
            }
        }
        if let Some(p) = chosen {
            result.insert(s.id, p);
        }
    }
    Ok(result)
}

fn to_sentence(items: &[&str]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].to_string(),
        2 => format!("{} and {}", items[0], items[1]),
        n => format!("{}, and {}", items[..n - 1].join(", "), items[n - 1]),
    }
}

fn write_csv_row(out: &mut String, fields: &[&str]) {
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if field.contains([',', '"', '\n', '\r']) {
            out.push('"');
            for ch in field.chars() {
                if ch == '"' {
                    out.push_str("\"\"");
                } else {
                    out.push(ch);
                }
            }
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out.push('\n');
}

fn csv_text_error(status: StatusCode, body: &'static str) -> Response {
    let mut res = (status, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if body == "Unauthenticated" {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    } else {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    res
}

fn rfc5987_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(b, b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn csv_response(body: String, filename: &str) -> Response {
    let mut res = (StatusCode::OK, body).into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
    let escaped = filename.replace('\\', "\\\\").replace('"', "\\\"");
    let encoded = rfc5987_encode(filename);
    if let Ok(v) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{escaped}\"; filename*=UTF-8''{encoded}"
    )) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    res
}

pub async fn import(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    serve_import(app, req, ImportTarget::Category(cat_id)).await
}

pub async fn import_tags(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    serve_import(app, req, ImportTarget::CourseTags(course_id)).await
}

enum ImportTarget {
    Category(String),
    CourseTags(String),
}

async fn serve_import(app: AppState, req: Request, target: ImportTarget) -> Response {
    let lang = accept_language(&req);
    let content_type_hdr = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let is_multipart = content_type_hdr
        .to_ascii_lowercase()
        .starts_with("multipart/form-data");
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    if is_multipart {
        let req = Request::from_parts(parts, axum::body::Body::from(bytes.clone()));
        api::serve_json_upload(app, req, "attachment", move |call, upload| {
            import_action(call, target, lang, upload, bytes, content_type_hdr)
        })
        .await
    } else {
        let raw_bytes = bytes.clone();
        // Only a form body is params (as in Rails); a CSV body is not.
        let form = content_type_hdr
            .to_ascii_lowercase()
            .starts_with("application/x-www-form-urlencoded");
        let body = if form { axum::body::Body::from(bytes) } else { axum::body::Body::empty() };
        let req = Request::from_parts(parts, body);
        api::serve(app, req, move |call| {
            import_action(call, target, lang, None, raw_bytes, content_type_hdr)
        })
        .await
    }
}

async fn import_action(
    call: Call,
    target: ImportTarget,
    lang: Option<String>,
    upload: Option<crate::file_store::UploadedFile>,
    raw_body: axum::body::Bytes,
    content_type_hdr: String,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let (is_tag_import, ctx, cat_opt, strand_ctx_id) = match target {
        ImportTarget::Category(raw_id) => {
            let cat = match find_group_category(&call, &raw_id).await? {
                Ok(c) => c,
                Err(res) => return Ok(res),
            };
            let ctx = super::category_context(&call, &cat).await?;
            check_context_english(&call, &ctx).await?;
            let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
            let allowed = perm
                .ask(|p| ctx.grants_any(p, Some(UserId(me)), ActionCat::Add.rights(cat.non_collaborative)))
                .await?;
            if !allowed {
                return Ok(unauthorized(&call));
            }
            let protected = cat
                .role
                .as_deref()
                .is_some_and(|r| !r.is_empty() && r != "imported");
            let student_organized = cat.role.as_deref() == Some("student_organized");
            if protected && !student_organized {
                return Ok(call.error(ApiError::Json(
                    StatusCode::UNAUTHORIZED,
                    json!({"status": "unauthorized"}),
                )));
            }
            let strand_id = ctx.id();
            (false, ctx, Some(cat), strand_id)
        }
        ImportTarget::CourseTags(raw_course) => {
            let course = match find_course(&call, &raw_course).await? {
                Ok(c) => c,
                Err(res) => return Ok(res),
            };
            let ctx = ContextObj::Course(course.clone());
            check_context_english(&call, &ctx).await?;
            let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
            let allowed = perm
                .ask(|p| ctx.grants_any(p, Some(UserId(me)), ActionCat::Add.rights(true)))
                .await?;
            if !allowed {
                return Ok(unauthorized(&call));
            }
            if !account_allows_diff_tags(&call, course.account_id).await? {
                return Ok(call.error(ApiError::Json(
                    StatusCode::UNAUTHORIZED,
                    json!({"status": "unauthorized"}),
                )));
            }
            let strand_id = course.id;
            (true, ctx, None, strand_id)
        }
    };

    crate::after_write::note_context(ctx.kind(), ctx.id());
    // With an explicit extension, body_file returns set_file_attributes'
    // last assignment (a MIME string), not the request IO. The importer is
    // persisted before Attachment#uploaded_data= attempts to rewind it.
    let now = call.ctx.clock.now_naive();
    let category_id = cat_opt.as_ref().map(|c| c.id);
    let course_id = is_tag_import.then_some(ctx.id());
    if upload.is_none() && call.params.get("extension").is_some() {
        canvas_db::groups_web_rows::insert_group_importer(pool, category_id, course_id, now).await?;
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'rewind' for an instance of String".into(),
        }));
    }
    // write-safety-reset: the MIME-string branch returns above
    let (file_bytes, raw_filename, mime): (Vec<u8>, String, String) = if let Some(u) = upload {
        let fname = u
            .filename
            .unwrap_or_else(|| "course_group_import.csv".to_string());
        let ct = u.content_type.unwrap_or_else(|| "text/csv".to_string());
        (u.bytes, fname, ct)
    } else {
        let mut parts = content_type_hdr.split(';');
        let media = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        for p in parts {
            if let Some((k, v)) = p.trim().split_once('=')
                && k.trim().eq_ignore_ascii_case("charset")
            {
                let cs = v.trim().trim_matches('"');
                if !cs.is_empty() && !cs.eq_ignore_ascii_case("utf-8") {
                    // `InvalidContentType` is defined on OutcomeImportsApiController only.
                    return Err(Fallback::raised(
                        "NameError", "uninitialized constant GroupCategoriesController::InvalidContentType".into(),
                    ));
                }
            }
        }
        let ct = if media.is_empty() {
            "text/csv".to_string()
        } else {
            media
        };
        (raw_body.to_vec(), "course_group_import.csv".to_string(), ct)
    };

    let store = crate::file_store::LocalStore::from_env(call.ctx.app.test_mode)?;
    let root_account_id = ctx.root_account_id();
    let import_id = canvas_db::groups_web_rows::insert_group_importer(pool, category_id, course_id, now).await?;

    let display_name = if is_tag_import {
        format!("diff_tag_import_{import_id}.csv")
    } else {
        format!("category_import_{import_id}.csv")
    };
    let sanitized = crate::file_store::sanitize_filename(&raw_filename);
    let uuid = crate::file_store::generate_uuid();
    let md5 = crate::file_store::md5_hex(&file_bytes);
    let ns = format!("account_{root_account_id}");
    let att = canvas_db::files_store::insert_attachment_at_position(
        pool,
        &canvas_db::files_store::NewAttachment {
            context_type: "GroupAndMembershipImporter",
            context_id: import_id,
            root_account_id,
            folder_id: None,
            user_id: None,
            filename: &sanitized,
            display_name: &display_name,
            content_type: &mime,
            uuid: &uuid,
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&ns),
            size: Some(file_bytes.len() as i64),
            md5: (!file_bytes.is_empty()).then_some(md5.as_str()),
            now,
        },
        (!file_bytes.is_empty()).then_some(1),
    )
    .await?;
    store
        .write(att.id, &sanitized, &file_bytes)
        .map_err(crate::api::Fallback::after_write)?;

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    if !file_bytes.is_empty() {
        let mut tx = pool.begin().await?;
        let infer_job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record("Attachment", att.id, "infer_encoding")
                .sender(canvas_jobs::ruby::Sender::SelfObject),
        );
        let infer_opts = canvas_jobs::ruby::RubyOptions {
            shard_id: shard_opt,
            ..Default::default()
        };
        canvas_jobs::ruby::enqueue(&mut tx, &infer_job, &infer_opts, now)
            .await
            .map_err(Fallback::after_write)?;
        tx.commit().await?;
    }

    canvas_db::groups_web_rows::set_group_importer_attachment(pool, import_id, att.id, now).await?;

    let (prog_ctx_type, prog_ctx_id) = match &cat_opt {
        Some(c) => ("GroupCategory", c.id),
        None => ("Course", ctx.id()),
    };
    let mut tx = pool.begin().await?;
    let mut progress = canvas_jobs::progress::create(
        &mut tx,
        "course_group_import",
        prog_ctx_type,
        prog_ctx_id,
        None,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    canvas_db::groups_web_rows::set_progress_completion(&mut tx, progress.id, 0.0).await?;
    progress.completion = Some(0.0);
    let strand = format!(r#"["import_groups_from_attachment", {strand_ctx_id}]"#);
    let job_opts = canvas_jobs::ruby::RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        strand: canvas_jobs::queue::Strand::One(strand),
        shard_id: shard_opt,
        ..Default::default()
    };
    canvas_jobs::ruby::progress_process_job(
        &mut tx,
        &progress,
        canvas_jobs::ruby::Target::ActiveRecord {
            class: "GroupAndMembershipImporter".into(),
            id: import_id,
        },
        "import_groups_from_attachment",
        Vec::new(),
        Vec::new(),
        job_opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await?;

    Ok(call.json(progress.json(None, &call.origin)))
}

#[cfg(test)]
mod water_tests {
    use super::{section_allocation, water_allocation};

    #[test]
    fn sections_keep_students_together_and_drop_second_enrollments() {
        let rows = [(1, 2), (1, 1), (2, 1), (3, 1), (4, 1), (5, 1)];
        let groups = section_allocation(&rows, 3);
        assert_eq!(groups[0], [1]);
        assert_eq!(groups[1].len(), 2);
        assert_eq!(groups[2].len(), 2);
        let mut placed = groups.concat();
        placed.sort_unstable();
        assert_eq!(placed, [1, 2, 3, 4, 5]);
        assert!(section_allocation(&rows, 1).is_empty());
    }

    #[test]
    fn sections_distribute_remainders_and_reclaim_overallocation() {
        let rows = [(1, 2), (2, 1), (3, 1), (4, 1), (5, 1), (6, 1)];
        let sizes = |n| section_allocation(&rows, n).iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(sizes(3), [1, 3, 2]);
        assert_eq!(sizes(5), [1, 2, 1, 1, 1]);
        assert_eq!(sizes(7), [1, 1, 1, 1, 1, 1, 0]);
    }

    fn sizes(n: i64, groups: &[(i64, Option<i32>, i64)]) -> Vec<i64> {
        let a = water_allocation(n, groups);
        groups.iter().map(|g| a[&g.0]).collect()
    }

    #[test]
    fn splits_evenly_into_empty_groups() {
        assert_eq!(sizes(6, &[(1, None, 0), (2, None, 0), (3, None, 0)]), [2, 2, 2]);
        assert_eq!(sizes(7, &[(1, None, 0), (2, None, 0), (3, None, 0)]), [3, 2, 2]);
    }

    #[test]
    fn fills_the_emptiest_groups_first() {
        // the header example in group_category.rb: levels 0,1,3 with 5 members
        assert_eq!(sizes(5, &[(1, None, 3), (2, None, 1), (3, None, 0)]), [0, 2, 3]);
    }

    #[test]
    fn respects_max_membership() {
        assert_eq!(sizes(10, &[(1, Some(2), 0), (2, None, 0)]), [2, 8]);
        assert_eq!(sizes(10, &[(1, Some(2), 0), (2, Some(3), 0)]), [2, 3]);
    }
}

/// The background path already has a running progress record. Use the
/// same membership saves, broadcasts and score recomputation as the API.
pub async fn assign_queued(
    call: &Call,
    cat: &GroupCategoryRow,
    by_section: bool,
    actor: Option<i64>,
) -> Result<(), Fallback> {
    let ctx = super::category_context(call, cat).await?;
    let pool = call.ctx.app.db.default_pool();
    let recompute = CategoryRecompute::plan(call, &ctx, cat.id).await?;
    let mut tx = pool.begin().await?;
    let dist = distribute_unassigned(
        &mut tx,
        &ctx,
        cat.id,
        cat.role.as_deref() == Some("communities"),
        by_section,
        call,
        cat.auto_leader.as_deref(),
        true,
    )
    .await?;
    tx.commit().await?;
    finish_assignment(call, cat.id, &dist, recompute.as_ref(), actor, by_section).await?;
    Ok(())
}
