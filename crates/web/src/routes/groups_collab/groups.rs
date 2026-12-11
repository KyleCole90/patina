//! `GroupsController` API handlers (`app/controllers/groups_controller.rb`).

use crate::page::error_pages::ErrorAt;
use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::groups_collab_store::{self as gdb, DECIMAL_MEGABYTE, NewGroup, UpdateGroup};
use canvas_policy::Model;
use canvas_policy::enrollment_facts::{Group as PolicyGroup, GroupScope};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{
    ActionCat, ContextObj, Outcome, api_prologue, check_context_english, find_account, find_course,
    find_group, generate_uuid, load_context_obj, local_id, paginate_slice, params_array,
    render_groups_json, render_memberships_json, render_users_with_extras, strip_ext, viewer_id,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::{Perm, accept_language, unauthorized};

pub async fn course_context_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        context_index(call, ContextKind::Course(course_id), lang)
    })
    .await
}

pub async fn account_context_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        context_index(call, ContextKind::Account(account_id), lang)
    })
    .await
}

enum ContextKind {
    Course(String),
    Account(String),
}

async fn context_index(call: Call, kind: ContextKind, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let (ctx, raw_id) = match kind {
        ContextKind::Course(raw) => match find_course(&call, &raw).await? {
            Ok(c) => (ContextObj::Course(c), raw),
            Err(res) => return Ok(res),
        },
        ContextKind::Account(raw) => match find_account(&call, &raw).await? {
            Ok(a) => (ContextObj::Account(a), raw),
            Err(res) => return Ok(res),
        },
    };
    check_context_english(&call, &ctx).await?;
    let me = viewer_id(&call);
    let pool = call.ctx.app.db.default_pool();

    let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
    let (can_read_roster, can_manage_tags) = perm
        .ask(|p| {
            (
                ctx.grants(p, me.map(UserId), "read_roster"),
                ctx.grants_any(p, me.map(UserId), super::GRANULAR_MANAGE_TAGS),
            )
        })
        .await?;
    if !can_read_roster {
        return Ok(unauthorized(&call));
    }

    let collab_state = match call.params.get("collaboration_state") {
        Some(s) if !s.is_empty() => s,
        _ => "collaborative",
    };
    let non_collab_filter: Option<bool> = match collab_state {
        "collaborative" => Some(false),
        "non_collaborative" => {
            if !can_manage_tags {
                return Ok(unauthorized(&call));
            }
            Some(true)
        }
        "all" => {
            if can_manage_tags {
                None
            } else {
                Some(false)
            }
        }
        _ => None,
    };

    let filter = call.params.get("filter");
    let user_id_filter: Option<i64> = match call.params.get("user_id") {
        Some(raw) => Some(local_id(raw)?),
        None => None,
    };

    // Check `only_own_groups` or disabled People tab (for Course)
    let mut only_own = call.params.boolean("only_own_groups");
    if !only_own {
        if let ContextObj::Course(c) = &ctx {
            if super::course_tab_hidden(c, "people")? {
                // Hidden people tab means students see only own groups (admins still see people tab)
                let is_admin = perm
                    .ask(|p| ctx.grants_any(p, me.map(UserId), &["read_as_admin", "manage_groups_manage", "manage_groups_add", "manage_groups_delete"]))
                    .await?;
                if !is_admin {
                    only_own = true;
                }
            }
        }
    }

    let only_own_uid = if only_own { me } else { None };
    let mut groups = gdb::list_context_groups(
        pool,
        ctx.kind(),
        ctx.id(),
        non_collab_filter,
        filter,
        user_id_filter,
        only_own_uid,
    )
    .await?;

    // Section restriction filtering when `params[:section_restricted]` is truthy
    if call.params.get("section_restricted").is_some_and(|s| !s.is_empty()) {
        if let (ContextObj::Course(c), Some(uid)) = (&ctx, me) {
            let is_student = gdb::user_is_student_in_course(pool, c.id, uid).await?;
            let restricted = is_student && gdb::user_has_section_restrictions(pool, c.id, uid).await?;
            if restricted && !groups.is_empty() {
                let cat_ids: Vec<i64> = groups.iter().filter_map(|g| g.group_category_id).collect();
                let cats: HashMap<i64, _> = gdb::group_categories_by_ids(pool, &cat_ids)
                    .await?
                    .into_iter()
                    .map(|cat| (cat.id, cat))
                    .collect();
                let candidate_ids: Vec<i64> = groups
                    .iter()
                    .filter(|g| {
                        g.group_category_id
                            .and_then(|cid| cats.get(&cid))
                            .is_some_and(|cat| {
                                matches!(cat.self_signup.as_deref(), None | Some("restricted"))
                            })
                    })
                    .map(|g| g.id)
                    .collect();
                let hidden: HashSet<i64> =
                    gdb::ids_hidden_by_section_restriction(pool, &candidate_ids, uid, c.id)
                        .await?
                        .into_iter()
                        .collect();
                groups.retain(|g| !hidden.contains(&g.id));
            }
        }
    }

    let (stem, _) = strip_ext(&raw_id);
    let base_path = match &ctx {
        ContextObj::Course(_) => format!("/api/v1/courses/{stem}/groups"),
        ContextObj::Account(_) => format!("/api/v1/accounts/{stem}/groups"),
    };
    let (page_groups, link) = paginate_slice(&call, &base_path, &groups)?;

    let includes = call.params.array("include");
    let include_inactive_users = call.params.boolean("include_inactive_users");
    let context_course = ctx.as_course().map(|c| c.id);

    let mut rendered = render_groups_json(
        &call,
        page_groups,
        &includes,
        include_inactive_users,
        context_course,
    )
    .await?;

    // Extra fields when `collaboration_state == "non_collaborative" && params[:user_id]`
    if collab_state == "non_collaborative" && user_id_filter.is_some() && !page_groups.is_empty() {
        let cat_ids: Vec<i64> = page_groups.iter().filter_map(|g| g.group_category_id).collect();
        let cats: HashMap<i64, _> = gdb::group_categories_by_ids(pool, &cat_ids)
            .await?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();
        let single_tags: HashSet<i64> = gdb::single_tag_category_ids(pool, &cat_ids)
            .await?
            .into_iter()
            .collect();
        for (g, map) in page_groups.iter().zip(rendered.iter_mut()) {
            if let Some(cid) = g.group_category_id {
                if let Some(cat) = cats.get(&cid) {
                    map.insert(
                        "group_category_name".into(),
                        cat.name.clone().map_or(Value::Null, Value::String),
                    );
                    map.insert("is_single_tag".into(), Value::Bool(single_tags.contains(&cid)));
                }
            }
        }
    }

    let arr = rendered.into_iter().map(Value::Object).collect();
    Ok(api::with_link(call.json(Value::Array(arr)), &link))
}

pub async fn self_groups(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| self_groups_action(call, lang)).await
}

async fn self_groups_action(call: Call, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    if gdb::count_shards(pool).await? > 1 {
        return Err(Fallback("multi-shard self groups"));
    }
    if call.params.get("page").is_some_and(|p| p.starts_with("bookmark:")) {
        return Err(Fallback("bookmarked pagination on self groups"));
    }
    let me = viewer_id(&call).expect("require_user");
    let context_type = call.params.get("context_type");
    let groups = gdb::list_user_current_groups(pool, me, context_type).await?;
    let (page_groups, link) = paginate_slice(&call, "/api/v1/users/self/groups", &groups)?;
    let includes = params_array(&call, "include");
    let rendered = render_groups_json(&call, page_groups, &includes, false, None).await?;
    let arr = rendered.into_iter().map(Value::Object).collect();
    Ok(api::with_link(call.json(Value::Array(arr)), &link))
}

pub async fn show(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let host = crate::routes::courses::test_host(&req);
    api::serve(app, req, move |call| show_action(call, group_id, lang, host)).await
}

async fn show_action(call: Call, raw_id: String, lang: Option<String>, host: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, me.map(UserId), "read"))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let mut includes = params_array(&call, "include");
    let want_tabs = includes.iter().any(|i| i == "tabs");
    includes.retain(|i| i != "tabs");
    let tabs = if want_tabs {
        Some(
            crate::routes::courses::tabs::group_tabs_values(
                &call,
                group.id,
                &group.context_type,
                group.context_id,
                group.account_id,
                host.as_deref(),
            )
            .await?,
        )
    } else {
        None
    };
    let course_ctx = (group.context_type == "Course").then_some(group.context_id);
    let mut rendered = render_groups_json(&call, &[group], &includes, false, course_ctx).await?;
    let mut json = rendered.pop().unwrap();
    if let Some(tabs) = tabs {
        // `hash["tabs"]` follows `concluded`
        let mut out = Map::new();
        for (k, v) in json {
            let after = k == "concluded";
            out.insert(k, v);
            if after {
                out.insert("tabs".into(), Value::Array(tabs.clone()));
            }
        }
        json = out;
    }
    Ok(call.json(Value::Object(json)))
}

pub async fn users(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| users_action(call, group_id, lang)).await
}

async fn users_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let search_term = call.params.get("search_term").filter(|s| !s.is_empty());
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_read, include_login, include_email, include_sis) = perm
        .ask(|p| {
            let Some(g) = p.facts.group_facts.groups.get(&group.id) else {
                return (false, false, false, false);
            };
            (
                p.grants(g, me.map(UserId), "read"),
                p.grants(g, me.map(UserId), "view_user_logins"),
                p.grants(g, me.map(UserId), "read_email_addresses"),
                p.grants(g, me.map(UserId), "read_sis")
                    || p.grants(g, me.map(UserId), "manage_sis"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let include_inactive = match call.params.get("exclude_inactive") {
        Some(v) if !v.is_empty() => !call.params.boolean("exclude_inactive"),
        _ => true,
    };

    let course_id = (group.context_type == "Course").then_some(group.context_id);
    let visible_students: Option<Vec<i64>> = if let (Some(cid), Some(uid)) = (course_id, me) {
        if gdb::count_active_course_sections(pool, cid).await? > 1
            && gdb::user_has_section_restrictions(pool, cid, uid).await?
        {
            Some(gdb::get_visible_student_ids_in_course(pool, cid, uid).await?)
        } else {
            None
        }
    } else {
        None
    };

    let all_uids = if let Some(term) = search_term {
        if term.trim().is_empty() {
            vec![]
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
            let scoped = gdb::list_group_user_ids(
                pool,
                group.id,
                course_id,
                include_inactive,
                visible_students.as_deref(),
            )
            .await?;
            gdb::filter_user_ids_by_search(
                pool,
                &scoped,
                group.root_account_id,
                term,
                include_login,
                include_email,
                include_sis,
            )
            .await?
        }
    } else {
        gdb::list_group_user_ids(
            pool,
            group.id,
            course_id,
            include_inactive,
            visible_students.as_deref(),
        )
        .await?
    };

    let (stem, _) = strip_ext(&raw_id);
    let base_path = format!("/api/v1/groups/{stem}/users");
    let (page_uids, link) = paginate_slice(&call, &base_path, &all_uids)?;

    let includes = params_array(&call, "include");
    let excludes = params_array(&call, "exclude");

    // Note: in `groups#users`, `users_json` is called with `@context = @group`.
    // When `excludes` does NOT exclude `pseudonym`, `user_json` calls `user_json_is_admin?(group, me)`
    // which checks `group.grants_any_right?(me, :manage_students, :read_sis, :view_user_logins)`.
    // Our `user_json` takes `course: Option<i64>`. If the viewer has admin/SIS/login rights on the group
    // and pseudonym isn't excluded, fall back to Rails if `context_type == "Account"` or if group rights differ
    // from course rights; for `exclude[]=pseudonym` (which 41/48 requests send) or standard course groups
    // where group rights mirror course rights, it matches!
    let group_admin_check = perm
        .ask(|p| {
            let pg = &p.facts.group_facts.groups[&group.id];
            let g_admin = ["manage_students", "read_sis", "view_user_logins"]
                .iter()
                .any(|r| p.grants(pg, me.map(UserId), r));
            let c_admin = course_id.is_some_and(|cid| {
                let c = &p.facts.courses[&CourseId(cid)];
                ["manage_students", "read_sis", "view_user_logins"]
                    .iter()
                    .any(|r| p.grants(c, me.map(UserId), r))
            });
            (g_admin, c_admin)
        })
        .await?;
    let exclude_pseudonym = excludes.iter().any(|e| e == "pseudonym");
    // `user_json_is_admin?(@group)` must agree with the course the serializer checks;
    // without a course (an account group) the serializer treats the viewer as not an admin
    let admin_differs = match course_id {
        Some(_) => group_admin_check.0 != group_admin_check.1,
        None => group_admin_check.0,
    };
    if !exclude_pseudonym && admin_differs {
        return Err(Fallback("groups#users admin/pseudonym context differs from course"));
    }

    let group_subs = if includes.iter().any(|i| i == "group_submissions") {
        if let (Some(cid), Some(cat_id)) = (course_id, group.group_category_id) {
            let pairs = gdb::category_submission_ids_by_user(pool, cid, cat_id, page_uids).await?;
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

    let inactive_set = if includes.iter().any(|i| i == "active_status") {
        if let Some(cid) = course_id {
            let list = gdb::course_inactive_student_ids(pool, cid, page_uids).await?;
            Some(list.into_iter().collect::<HashSet<_>>())
        } else {
            None
        }
    } else {
        None
    };

    let body = render_users_with_extras(
        &call,
        page_uids,
        course_id,
        &includes,
        &excludes,
        group_subs.as_ref(),
        inactive_set.as_ref(),
    )
    .await?;

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

pub async fn bulk_user_tags(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| bulk_user_tags_action(call, course_id, lang)).await
}

async fn bulk_user_tags_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = ContextObj::Course(course);
    check_context_english(&call, &ctx).await?;
    let me = viewer_id(&call);
    let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, me.map(UserId), super::GRANULAR_MANAGE_TAGS))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let raw_uids = params_array(&call, "user_ids");
    let user_ids: Vec<i64> = raw_uids
        .iter()
        .map(|s| api::paginate::ruby_to_i(s))
        .collect();

    let pool = call.ctx.app.db.default_pool();
    let pairs = gdb::bulk_user_tags(pool, ctx.id(), &user_ids).await?;
    let mut by_user: HashMap<i64, Vec<i64>> = HashMap::new();
    for (gid, uid) in pairs {
        by_user.entry(uid).or_default().push(gid);
    }
    let mut result = Map::new();
    for uid in user_ids {
        let gids = by_user.get(&uid).cloned().unwrap_or_default();
        result.insert(
            uid.to_string(),
            Value::Array(gids.into_iter().map(|id| json!(id)).collect()),
        );
    }
    Ok(call.json(Value::Object(result)))
}

pub async fn create_in_category(
    State(app): State<AppState>,
    Path(cat_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, CreateSource::Category(cat_id), lang, None)
    })
    .await
}

pub async fn create_community(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, CreateSource::Community, lang, None)
    })
    .await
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

pub async fn web_course_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, CreateSource::WebCourse(course_id), lang, Some((json_fmt, xhr)))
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
        create_action(call, CreateSource::WebAccount(account_id), lang, Some((json_fmt, xhr)))
    })
    .await
}

pub async fn web_root_create(State(app): State<AppState>, req: Request) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, CreateSource::WebRoot, lang, Some((json_fmt, xhr)))
    })
    .await
}

enum CreateSource {
    Category(String),
    Community,
    WebCourse(String),
    WebAccount(String),
    WebRoot,
}

async fn create_action(
    call: Call,
    src: CreateSource,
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
    // `Group#invitees=`: `params[:invitees].each { |key, val| ... if val != "0" }`
    let invitee_ids: Vec<i64> = match call.params.value("invitees") {
        None | Some(Param::Null) => Vec::new(),
        Some(Param::Hash(h)) => h
            .iter()
            .filter(|(_, v)| v.text() != Some("0"))
            .map(|(k, _)| api::paginate::ruby_to_i(k))
            .collect(),
        // an array yields `key` = the element and `val` = nil, so every element is invited
        Some(Param::List(items)) => items
            .iter()
            .map(|p| match p {
                Param::Str(t) | Param::Num(t) => Ok(api::paginate::ruby_to_i(t)),
                _ => Err(Fallback("group create with invitees")),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(Fallback("group create with invitees")),
    };
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let now = call.ctx.clock.now_naive();

    let (is_api, ctx, category_opt) = match src {
        CreateSource::Category(raw_cat) => {
            let (raw_cat, _) = strip_ext(&raw_cat);
            let cat = if let Some(sis) = raw_cat.strip_prefix("sis_group_category_id:") {
                gdb::find_active_group_category_by_sis(pool, call.ctx.domain_root_account.id, sis)
                    .await?
            } else {
                let id = local_id(raw_cat)?;
                gdb::find_active_group_category(pool, id).await?
            };
            let Some(cat) = cat else {
                return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
            };
            let ctx = super::category_context(&call, &cat).await?;
            // check_group_authorization
            let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
            let ok = perm
                .ask(|p| ctx.grants_any(p, Some(UserId(me)), ActionCat::Add.rights(cat.non_collaborative)))
                .await?;
            if !ok {
                return Ok(unauthorized(&call));
            }
            (true, ctx, Some(cat))
        }
        CreateSource::Community => {
            let root = gdb::find_account(pool, call.ctx.domain_root_account.id)
                .await?
                .ok_or(Fallback::NOT_FOUND)?;
            let cat = gdb::find_or_create_role_category(
                pool,
                "Account",
                root.id,
                root.id,
                "communities",
                "Communities",
                now,
            )
            .await?;
            (true, ContextObj::Account(root), Some(cat))
        }
        CreateSource::WebCourse(_) | CreateSource::WebAccount(_) | CreateSource::WebRoot => {
            if !call.params.has("group") {
                return Err(Fallback("web group create missing group param"));
            }
            let ctx = match src {
                CreateSource::WebCourse(raw_course) => match find_course(&call, &raw_course).await? {
                    Ok(c) => ContextObj::Course(c),
                    Err(res) => {
                        if web_mode.is_some_and(|(j, x)| !j || x) {
                            // `render_xhr_exception` for an XHR
                            return Err(Fallback::not_found_at(ErrorAt::default()));
                        }
                        return Ok(res);
                    }
                },
                CreateSource::WebAccount(raw_account) => match find_account(&call, &raw_account).await? {
                    Ok(a) => ContextObj::Account(a),
                    Err(res) => {
                        if web_mode.is_some_and(|(j, x)| !j || x) {
                            // `render_xhr_exception` for an XHR
                            return Err(Fallback::not_found_at(ErrorAt::default()));
                        }
                        return Ok(res);
                    }
                },
                CreateSource::WebRoot => {
                    if let Some(cid) = call.params.get("course_id").filter(|s| !s.is_empty()) {
                        match find_course(&call, cid).await? {
                            Ok(c) => ContextObj::Course(c),
                            Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
                        }
                    } else if let Some(aid) = call.params.get("account_id").filter(|s| !s.is_empty()) {
                        match find_account(&call, aid).await? {
                            Ok(a) => ContextObj::Account(a),
                            Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
                        }
                    } else {
                        return Err(Fallback("POST /groups without context"));
                    }
                }
                _ => unreachable!(),
            };
            let mut cat_opt = None;
            if let Some(raw_cid) = call.params.get("group[group_category_id]").filter(|s| !s.is_empty()) {
                let cid = local_id(raw_cid)?;
                let Some(cat) = gdb::find_active_group_category(pool, cid).await? else {
                    return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
                };
                if cat.context_type.as_deref() != Some(ctx.kind()) || cat.context_id != Some(ctx.id()) {
                    return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
                }
                let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
                let ok = perm
                    .ask(|p| ctx.grants_any(p, Some(UserId(me)), ActionCat::Add.rights(cat.non_collaborative)))
                    .await?;
                if !ok {
                    if cat.non_collaborative {
                        return Ok(call.error(ApiError::Json(
                            StatusCode::UNAUTHORIZED,
                            json!({"message": "Not authorized to create groups in this category"}),
                        )));
                    }
                } else {
                    cat_opt = Some(cat);
                }
            }
            (false, ctx, cat_opt)
        }
    };

    // write-safety: the communities category is find_or_create; Rails' rerun finds it
    check_context_english(&call, &ctx).await?;
    if let ContextObj::Course(c) = &ctx {
        if c.horizon_course {
            return Err(Fallback("horizon course group validation"));
        }
    }

    let get_attr = |k: &str| -> Option<&str> {
        if is_api {
            call.params.get(k)
        } else {
            call.params.get(&format!("group[{k}]"))
        }
    };

    let cat = match category_opt {
        Some(c) => Some(c),
        None => match &ctx {
            ContextObj::Course(c) => Some(
                gdb::find_or_create_role_category(
                    pool,
                    "Course",
                    c.id,
                    c.root_account_id,
                    "student_organized",
                    "Student Groups",
                    now,
                )
                .await?,
            ),
            ContextObj::Account(_) => None,
        },
    };

    let non_collaborative = cat.as_ref().is_some_and(|c| c.non_collaborative);
    let is_communities = cat.as_ref().is_some_and(|c| c.role.as_deref() == Some("communities"));
    let is_student_organized =
        cat.as_ref().is_some_and(|c| c.role.as_deref() == Some("student_organized"));

    // Check `authorized_action(@group, @current_user, :create)` on the temp record
    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (can_create, can_quota, can_manage_sis) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let can_create = if non_collaborative {
                ctx.grants(p, u, "read")
                    && ctx.grants_any(p, u, super::GRANULAR_MANAGE_TAGS)
                    && ctx.grants(p, u, "manage_tags_add")
            } else {
                let ctx_ok = matches!(ctx, ContextObj::Account(_)) || ctx.grants(p, u, "read");
                if !ctx_ok {
                    false
                } else if is_communities {
                    true
                } else if ctx.grants(p, u, "manage_groups_add") {
                    true
                } else if let ContextObj::Course(c) = &ctx {
                    ctx.grants(p, u, "participate_as_student")
                        && c.allow_student_organized_groups.unwrap_or(false)
                } else {
                    false
                }
            };
            let can_quota = ctx.grants(p, u, "manage_storage_quotas");
            let can_manage_sis = p.grants(p.account(AccountId(ctx.root_account_id())), u, "manage_sis");
            (can_create, can_quota, can_manage_sis)
        })
        .await?;

    if !can_create {
        if let Some((json_fmt, xhr)) = web_mode {
            if !json_fmt && !xhr {
                return Err(Fallback::unauthorized_at(ErrorAt::new(ctx.kind(), ctx.id(), None)));
            }
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        }
        return Ok(unauthorized(&call));
    }

    let sis_group_id = call.params.get("sis_group_id").filter(|s| !s.is_empty());
    if sis_group_id.is_some() && !can_manage_sis {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({"message": "You must have manage_sis permission to set sis attributes"}),
        )));
    }

    // Check if category has active group discussion topics (after_create refreshes subtopics)
    if let Some(c) = &cat {
        if gdb::category_has_active_group_discussions(pool, c.id).await? {
            return Err(Fallback("group create refreshes group discussion subtopics"));
        }
    }

    let uuid = generate_uuid();
    let name_val = match get_attr("name") {
        Some(n) => n.to_string(),
        None => generate_uuid(),
    };
    let description = get_attr("description");
    let join_level = get_attr("join_level")
        .filter(|s| !s.is_empty())
        .unwrap_or("invitation_only");
    let raw_public = get_attr("is_public")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "t" | "on" | "1"))
        .unwrap_or(false);
    let is_public = if is_communities { raw_public } else { false };

    let max_membership: Option<i32> = match get_attr("max_membership") {
        Some(s) if !s.is_empty() => Some(api::paginate::ruby_to_i(s) as i32),
        _ => None,
    };
    let storage_quota: Option<i64> = if can_quota {
        get_attr("storage_quota_mb")
            .filter(|s| !s.is_empty())
            .map(|s| api::paginate::ruby_to_i(s) * DECIMAL_MEGABYTE)
    } else {
        None
    };

    // Validations matching `app/models/group.rb`
    let mut errors: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
    let mut add_err = |field: &'static str, msg: &'static str| {
        errors.push((field, msg, msg));
    };

    if name_val.trim().is_empty() {
        add_err("name", "Name is required");
    } else if name_val.chars().count() > 255 {
        add_err("name", "Enter a shorter group name");
    }
    if let Some(mm) = max_membership {
        if mm <= 1 {
            add_err("max_membership", "Must be greater than 1");
        }
    }
    let sis_taken = match sis_group_id {
        Some(sis) => gdb::group_sis_id_exists(pool, ctx.root_account_id(), sis, None).await?,
        None => false,
    };
    if non_collaborative {
        if ctx.kind() != "Course" {
            add_err("base", "Non-collaborative groups must belong to a course");
        }
        if is_public {
            add_err("base", "Non-collaborative groups must be private");
        }
        if let Some(c) = &cat {
            if gdb::count_active_non_collab_in_category(pool, c.id).await? >= 10 {
                add_err("base", "Variant limit reached for tag");
            }
            if gdb::count_course_diff_tags(pool, ctx.id()).await? >= 40 {
                add_err("base", "You have reached the tag limit for this course");
            }
        }
    }
    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, crate::api::error::record_errors(&errors)));
    }
    if sis_taken {
        return Ok(super::validation_error(&call, "sis_source_id", "has already been taken", "taken"));
    }

    // `update_max_membership_from_group_category`
    let effective_max = match max_membership {
        None | Some(0) => cat.as_ref().and_then(|c| c.group_limit).or(max_membership),
        other => other,
    };

    // Invitees join through `add_user(user, "invited")`; port only the cases with no
    // validation, notification or SubmissionLifecycleManager side effects.
    let mut invitees: Vec<i64> = Vec::new();
    if !invitee_ids.is_empty() {
        let ContextObj::Course(course) = &ctx else {
            return Err(Fallback("group create with invitees"));
        };
        if is_communities || effective_max.is_some() {
            return Err(Fallback("group create with invitees (membership limit)"));
        }
        if let Some(c) = &cat {
            if c.self_signup.as_deref() == Some("restricted")
                || gdb::category_has_course_assignments(pool, "Course", course.id, c.id).await?
            {
                return Err(Fallback("group create with invitees (validation or due dates)"));
            }
        }
        for uid in &invitee_ids {
            if gdb::course_user_exists(pool, course.id, *uid).await? {
                invitees.push(*uid);
            }
        }
    }
    let mut planned_invitee_notifs: Vec<(i64, crate::notifications_w21::GroupMembershipBroadcast)> = Vec::new();
    for &uid in &invitees {
        if let Some(b) = crate::notifications_w21::plan_group_membership(
            pool,
            0,
            &name_val,
            ctx.kind(),
            ctx.id(),
            ctx.root_account_id(),
            is_communities,
            uid,
            crate::notifications_w21::GroupMembershipNotice::NewAccepted,
            now,
        )
        .await?
        {
            planned_invitee_notifs.push((uid, b));
        }
    }

    let mut tx = pool.begin().await?;
    let group = gdb::insert_group(
        &mut tx,
        &NewGroup {
            name: &name_val,
            description,
            context_type: ctx.kind(),
            context_id: ctx.id(),
            account_id: ctx.account_id(),
            root_account_id: ctx.root_account_id(),
            group_category_id: cat.as_ref().map(|c| c.id),
            join_level,
            is_public,
            max_membership: effective_max,
            storage_quota,
            sis_source_id: sis_group_id,
            non_collaborative,
            uuid: &uuid,
            now,
        },
    )
    .await?;

    // `should_add_creator?(@current_user)`
    let should_add = is_communities
        || (is_student_organized
            && ctx.kind() == "Course"
            && gdb::user_is_student_in_course(pool, ctx.id(), me).await?);
    if should_add {
        let gm_uuid = generate_uuid();
        gdb::insert_group_membership(
            &mut tx,
            group.id,
            me,
            "accepted",
            true,
            group.root_account_id,
            &gm_uuid,
            now,
        )
        .await?;
        gdb::sync_group_leadership(
            &mut tx,
            group.id,
            cat.as_ref().and_then(|c| c.auto_leader.as_deref()),
            super::random_u64(),
            now,
        )
        .await?;
    }
    let mut created_invitee_mems: Vec<(i64, i64)> = Vec::new();
    let added_invitees = !invitees.is_empty();
    for uid in invitees {
        if should_add && uid == me {
            continue;
        }
        let gm_uuid = generate_uuid();
        let mem = gdb::insert_group_membership(&mut tx, group.id, uid, "accepted", false, group.root_account_id, &gm_uuid, now)
            .await?;
        created_invitee_mems.push((uid, mem.id));
        let auto_leader = cat.as_ref().and_then(|c| c.auto_leader.as_deref());
        let mut touched = vec![group.id];
        if !(is_communities || is_student_organized) {
            if let Some(cat_id) = group.group_category_id {
                for pid in gdb::delete_peer_group_memberships(&mut tx, group.id, cat_id, uid, now).await? {
                    gdb::sync_group_leadership(&mut tx, pid, auto_leader, super::random_u64(), now).await?;
                    touched.push(pid);
                }
            }
        }
        gdb::touch_groups(&mut tx, &touched, now).await?;
        gdb::sync_group_leadership(&mut tx, group.id, auto_leader, super::random_u64(), now).await?;
    }
    gdb::touch_context(&mut tx, ctx.kind(), ctx.id(), now).await?;
    tx.commit().await?;

    if !planned_invitee_notifs.is_empty() {
        let mem_by_uid: std::collections::HashMap<i64, i64> = created_invitee_mems.into_iter().collect();
        for (uid, b) in planned_invitee_notifs {
            if let Some(&mid) = mem_by_uid.get(&uid) {
                if let Some(b2) = crate::notifications_w21::plan_group_membership(
                    pool,
                    group.id,
                    group.name.as_deref().unwrap_or(""),
                    &group.context_type,
                    group.context_id,
                    group.root_account_id,
                    is_communities,
                    uid,
                    crate::notifications_w21::GroupMembershipNotice::NewAccepted,
                    now,
                )
                .await
                .map_err(Fallback::after_write)?
                {
                    let _ = b;
                    b2.send(pool, &call.ctx, mid, now).await?;
                }
            }
        }
    }

    let mut group = gdb::find_group(pool, group.id).await?.unwrap_or(group);
    if added_invitees {
        // Rails renders the in-memory `@group`, whose leader `GroupLeadership` (which
        // reloads the group) never wrote back: still the leader it was saved with.
        group.leader_id = None;
    }
    if let Some((json_fmt, xhr)) = web_mode {
        if !json_fmt {
            let loc = format!("{}/groups/{}", call.origin, group.id);
            return Ok(crate::routes::auth::login_redirect::no_cache(
                crate::redirect::found(&loc),
            ));
        }
        let includes = vec![
            "users".to_string(),
            "group_category".to_string(),
            "permissions".to_string(),
        ];
        let mut rendered =
            render_groups_json(&call, &[group], &includes, false, ctx.as_course().map(|c| c.id)).await?;
        return Ok(finish_web_resp(call.json(Value::Object(rendered.pop().unwrap())), xhr));
    }
    let includes = vec![
        "users".to_string(),
        "group_category".to_string(),
        "permissions".to_string(),
    ];
    let mut rendered =
        render_groups_json(&call, &[group], &includes, false, ctx.as_course().map(|c| c.id)).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

enum WebGroupCtx {
    Course(String),
    Account(String),
}

pub async fn update(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, group_id, lang, None, None)).await
}

pub async fn web_update(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(call, group_id, lang, None, Some((json_fmt, xhr)))
    })
    .await
}

pub async fn web_course_update(
    State(app): State<AppState>,
    Path((course_id, group_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(
            call,
            group_id,
            lang,
            Some(WebGroupCtx::Course(course_id)),
            Some((json_fmt, xhr)),
        )
    })
    .await
}

pub async fn web_account_update(
    State(app): State<AppState>,
    Path((account_id, group_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(
            call,
            group_id,
            lang,
            Some(WebGroupCtx::Account(account_id)),
            Some((json_fmt, xhr)),
        )
    })
    .await
}

async fn update_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
    web_ctx: Option<WebGroupCtx>,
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
    // `get_context`: the 404 and 401 pages' `@context`
    let mut error_ctx: Option<(&'static str, i64)> = None;
    if let Some(ref wctx) = web_ctx {
        error_ctx = Some(match wctx {
            WebGroupCtx::Course(cid) => match find_course(&call, cid).await? {
                Ok(c) => ("Course", c.id),
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            },
            WebGroupCtx::Account(aid) => match find_account(&call, aid).await? {
                Ok(a) => ("Account", a.id),
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            },
        });
    }
    let is_web = web_mode.is_some();
    if is_web && call.params.get("group[group_category_id]").is_some_and(|s| !s.is_empty()) {
        return Err(Fallback("web group update with group_category_id"));
    }
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => {
            if web_mode.is_some_and(|(j, x)| !j || x) {
                // `render_xhr_exception` for an XHR
                return Err(Fallback::not_found_at(ErrorAt { ctx: error_ctx, ..ErrorAt::default() }));
            }
            return Ok(res);
        }
    };
    if is_web && !call.params.has("group") {
        let at = ErrorAt {
            ctx: error_ctx,
            ..ErrorAt::default()
        };
        return Err(Fallback::parameter_missing_at(at));
    }
    let pget = |k: &str| -> Option<&str> {
        if is_web {
            call.params.get(&format!("group[{k}]"))
        } else {
            call.params.get(k)
        }
    };
    let phas = |k: &str| -> bool {
        if is_web {
            call.params.has(&format!("group[{k}]"))
        } else {
            call.params.has(k)
        }
    };
    let pval = |k: &str| -> Option<&Param> {
        if is_web {
            call.params.value(&format!("group[{k}]"))
        } else {
            call.params.value(k)
        }
    };
    let pbool = |k: &str| -> bool {
        if is_web {
            call.params.boolean(&format!("group[{k}]"))
        } else {
            call.params.boolean(k)
        }
    };
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        accounts: vec![AccountId(group.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_update, can_quota, can_manage_sis) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            let pg = &p.facts.group_facts.groups[&group.id];
            let can_update = p.grants(pg, u, "update");
            let can_quota = match group.context_type.as_str() {
                "Course" => p.grants(&p.facts.courses[&CourseId(group.context_id)], u, "manage_storage_quotas"),
                "Account" => p.grants(p.account(AccountId(group.context_id)), u, "manage_storage_quotas"),
                _ => false,
            };
            let can_manage_sis = p.grants(p.account(AccountId(group.root_account_id)), u, "manage_sis");
            (can_update, can_quota, can_manage_sis)
        })
        .await?;

    // Validate leader / avatar before auth check (matches Rails lines 789-796)
    let leader_update: Option<Option<i64>> = if phas("leader") {
        match pval("leader") {
            None | Some(Param::Null) => Some(None),
            Some(Param::Str(s)) if s.trim().is_empty() => Some(None),
            Some(Param::Hash(h)) => {
                if h.is_empty() {
                    Some(None)
                } else {
                    let raw_lid = h.get("id").and_then(Param::text).unwrap_or("");
                    let lid = api::paginate::ruby_to_i(raw_lid);
                    let mem = gdb::find_group_membership_by_user(pool, group.id, lid).await?;
                    let Some(m) = mem else {
                        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
                    };
                    Some(Some(m.user_id))
                }
            }
            _ => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({})))),
        }
    } else {
        None
    };

    let avatar_update: Option<Option<i64>> = if let Some(raw_aid) = pget("avatar_id").filter(|s| !s.is_empty()) {
        let aid = api::paginate::ruby_to_i(raw_aid);
        let img = gdb::find_active_group_image(pool, group.id, aid).await?;
        Some(img.map(|i| i.id))
    } else {
        None
    };

    if !can_update {
        if let Some((json_fmt, xhr)) = web_mode {
            if !json_fmt && !xhr {
                // `/groups/:id` has no `@context` (`get_context` reads `group_id`)
                let at = match error_ctx {
                    Some((kind, id)) => ErrorAt::new(kind, id, None),
                    None => ErrorAt { no_context: true, ..ErrorAt::default() },
                };
                return Err(Fallback::unauthorized_at(at));
            }
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        }
        return Ok(unauthorized(&call));
    }

    let sis_update = if let Some(sis) = call.params.get("sis_group_id").filter(|s| !s.is_empty()) {
        if !can_manage_sis {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({"message": "You must have manage_sis permission to update sis attributes"}),
            )));
        }
        if gdb::group_sis_id_exists(pool, group.root_account_id, sis, Some(group.id)).await? {
            return Ok(super::validation_error(&call, "sis_source_id", "has already been taken", "taken"));
        }
        Some(Some(sis))
    } else {
        None
    };

    let name_update = pget("name");
    if let Some(n) = name_update {
        if n.trim().is_empty() {
            return Ok(super::validation_error(&call, "name", "Name is required", "Name is required"));
        }
        if n.chars().count() > 255 {
            return Ok(super::validation_error(
                &call,
                "name",
                "Enter a shorter group name",
                "Enter a shorter group name",
            ));
        }
    }

    let description_update = if phas("description") {
        Some(pget("description"))
    } else {
        None
    };
    let join_level_update = if phas("join_level") {
        Some(pget("join_level"))
    } else {
        None
    };
    let is_public_update = if phas("is_public") {
        let want = pbool("is_public");
        if group.is_public == Some(true) && !want {
            // `validates_allowed_transitions :is_public, false => true`
            return Ok(super::validation_error(
                &call,
                "is_public",
                "cannot be changed to that value",
                "cannot be changed to that value",
            ));
        }
        if group.non_collaborative && want {
            return Ok(super::validation_error(
                &call,
                "base",
                "Non-collaborative groups must be private",
                "Non-collaborative groups must be private",
            ));
        }
        Some(want)
    } else {
        None
    };

    if group.non_collaborative && matches!(leader_update, Some(Some(_))) {
        return Ok(super::validation_error(
            &call,
            "base",
            "Non-collaborative groups cannot have a leader",
            "Non-collaborative groups cannot have a leader",
        ));
    }

    let max_membership_update = if phas("max_membership") {
        match pget("max_membership") {
            None | Some("") => Some(None),
            Some(s) => {
                let n = api::paginate::ruby_to_i(s) as i32;
                if n <= 1 {
                    return Ok(super::validation_error(
                        &call,
                        "max_membership",
                        "Must be greater than 1",
                        "Must be greater than 1",
                    ));
                }
                Some(Some(n))
            }
        }
    } else {
        None
    };

    let storage_quota_update = if can_quota && phas("storage_quota_mb") {
        match pget("storage_quota_mb") {
            None | Some("") => Some(None),
            Some(s) => Some(Some(api::paginate::ruby_to_i(s) * DECIMAL_MEGABYTE)),
        }
    } else {
        None
    };

    // If the group has sis_source_id and name changed, Rails marks `stuck_sis_fields`
    if group.sis_source_id.is_some() && name_update.is_some() && name_update != group.name.as_deref() {
        return Err(Fallback("group update sticky sis field"));
    }

    // `override_sis_stickiness=false` drops stuck fields from the update
    if call.params.has("override_sis_stickiness")
        && !crate::routes::submissions::value_to_boolean(call.params.get("override_sis_stickiness"))
        && group.stuck_sis_fields.as_deref().is_some_and(|f| !f.trim().is_empty())
    {
        return Err(Fallback("group update with members or sis stickiness"));
    }
    let members = match pval("members") {
        None => None,
        Some(p) => Some(plan_members(&call, &group, p).await?),
    };
    if web_mode.is_some_and(|(j, _)| !j) && call.params.get("return_to").is_some_and(|s| !s.is_empty()) {
        return Err(Fallback("web group update with return_to"));
    }

    let mut tx = pool.begin().await?;
    let updated = gdb::update_group(
        &mut tx,
        &UpdateGroup {
            id: group.id,
            name: name_update,
            description: description_update,
            join_level: join_level_update,
            is_public: is_public_update,
            max_membership: max_membership_update,
            storage_quota: storage_quota_update,
            avatar_attachment_id: avatar_update,
            leader_id: leader_update,
            group_category_id: None,
            sis_source_id: sis_update,
            stuck_sis_fields: None,
            now,
        },
    )
    .await?;
    if let Some(plan) = &members {
        apply_members(&mut tx, &group, plan, now).await?;
    }
    gdb::touch_group_users(&mut tx, group.id, now).await?;
    tx.commit().await?;
    let updated = if members.is_some() { gdb::find_group(pool, group.id).await?.unwrap_or(updated) } else { updated };

    if let Some((json_fmt, xhr)) = web_mode {
        if !json_fmt {
            let loc = format!("{}/groups/{}", call.origin, updated.id);
            return Ok(crate::routes::auth::login_redirect::no_cache(
                crate::redirect::found(&loc),
            ));
        }
        let includes = vec![
            "users".to_string(),
            "group_category".to_string(),
            "permissions".to_string(),
        ];
        let course_ctx = match (&web_ctx, updated.context_type.as_str()) {
            (Some(WebGroupCtx::Course(_)), "Course") => Some(updated.context_id),
            _ => None,
        };
        let mut rendered = render_groups_json(&call, &[updated], &includes, false, course_ctx).await?;
        return Ok(finish_web_resp(call.json(Value::Object(rendered.pop().unwrap())), xhr));
    }

    let includes = vec![
        "users".to_string(),
        "group_category".to_string(),
        "permissions".to_string(),
    ];
    let course_ctx = (updated.context_type == "Course").then_some(updated.context_id);
    let mut rendered = render_groups_json(&call, &[updated], &includes, false, course_ctx).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

pub async fn destroy(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| destroy_action(call, group_id, lang, None, None)).await
}

pub async fn web_destroy(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(call, group_id, lang, None, Some((json_fmt, xhr)))
    })
    .await
}

pub async fn web_course_destroy(
    State(app): State<AppState>,
    Path((course_id, group_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(
            call,
            group_id,
            lang,
            Some(WebGroupCtx::Course(course_id)),
            Some((json_fmt, xhr)),
        )
    })
    .await
}

pub async fn web_account_destroy(
    State(app): State<AppState>,
    Path((account_id, group_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(
            call,
            group_id,
            lang,
            Some(WebGroupCtx::Account(account_id)),
            Some((json_fmt, xhr)),
        )
    })
    .await
}

pub async fn method_override(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let hdr_method = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    api::serve_json(app, req, move |call| async move {
        let method = call
            .params
            .get("_method")
            .map(str::to_ascii_lowercase)
            .or(hdr_method);
        match method.as_deref() {
            Some("put") | Some("patch") => update_action(call, group_id, lang, None, None).await,
            Some("delete") => destroy_action(call, group_id, lang, None, None).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

async fn destroy_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
    web_ctx: Option<WebGroupCtx>,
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
    // `get_context`: the 404 and 401 pages' `@context`
    let mut error_ctx: Option<(&'static str, i64)> = None;
    if let Some(ref wctx) = web_ctx {
        error_ctx = Some(match wctx {
            WebGroupCtx::Course(cid) => match find_course(&call, cid).await? {
                Ok(c) => ("Course", c.id),
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            },
            WebGroupCtx::Account(aid) => match find_account(&call, aid).await? {
                Ok(a) => ("Account", a.id),
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            },
        });
    }
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => {
            if web_mode.is_some_and(|(j, x)| !j || x) {
                // `render_xhr_exception` for an XHR
                return Err(Fallback::not_found_at(ErrorAt { ctx: error_ctx, ..ErrorAt::default() }));
            }
            return Ok(res);
        }
    };
    let me = viewer_id(&call).expect("require_user");
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_delete = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "delete"))
        })
        .await?;
    if !can_delete {
        if let Some((json_fmt, xhr)) = web_mode {
            if !json_fmt && !xhr {
                // `/groups/:id` has no `@context` (`get_context` reads `group_id`)
                let at = match error_ctx {
                    Some((kind, id)) => ErrorAt::new(kind, id, None),
                    None => ErrorAt { no_context: true, ..ErrorAt::default() },
                };
                return Err(Fallback::unauthorized_at(at));
            }
            return Ok(finish_web_resp(unauthorized(&call), xhr));
        }
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    if group.non_collaborative && gdb::active_group_overrides_exist(pool, group.id).await? {
        return Err(Fallback("non-collaborative group destroy with active assignment_overrides"));
    }

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let deleted = gdb::soft_delete_group(&mut tx, group.id, now).await?;
    gdb::touch_context(&mut tx, &deleted.context_type, deleted.context_id, now).await?;
    tx.commit().await?;

    if let Some((json_fmt, xhr)) = web_mode {
        if !json_fmt {
            let loc = format!("{}/", call.origin);
            return Ok(crate::routes::auth::login_redirect::no_cache(
                crate::redirect::found(&loc),
            ));
        }
        let mut rendered = render_groups_json(&call, &[deleted], &[], false, None).await?;
        return Ok(finish_web_resp(call.json(Value::Object(rendered.pop().unwrap())), xhr));
    }

    let mut rendered = render_groups_json(&call, &[deleted], &[], false, None).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

fn group_membership_as_json(m: &gdb::GroupMembershipRow) -> Value {
    let ts = |dt: chrono::NaiveDateTime| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    json!({
        "group_membership": {
            "id": m.id,
            "group_id": m.group_id,
            "workflow_state": m.workflow_state,
            "created_at": ts(m.created_at),
            "updated_at": ts(m.updated_at),
            "user_id": m.user_id,
            "sis_batch_id": Value::Null,
            "moderator": m.moderator.unwrap_or(false),
            "root_account_id": m.root_account_id,
        }
    })
}

pub async fn web_add_user(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        web_add_user_action(call, group_id, lang, json_fmt, xhr)
    })
    .await
}

async fn web_add_user_action(
    call: Call,
    raw_group: String,
    lang: Option<String>,
    json_fmt: bool,
    xhr: bool,
) -> Outcome {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => {
            if !json_fmt || xhr {
                return Err(Fallback::not_found_at(ErrorAt::default()));
            }
            return Ok(res);
        }
    };
    let me = viewer_id(&call).expect("require_user");
    let raw_uid = call
        .params
        .get("user_id")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::new("Group", group.id, None)))?;
    let target_uid = local_id(raw_uid)?;
    let pool = call.ctx.app.db.default_pool();

    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_uid)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "manage"))
        })
        .await?;
    if !can_manage {
        if !json_fmt && !xhr {
            return Err(Fallback::unauthorized_at(ErrorAt::new("Group", group.id, None)));
        }
        return Ok(finish_web_resp(unauthorized(&call), xhr));
    }
    if !gdb::user_exists(pool, target_uid).await? {
        if !json_fmt || xhr {
            return Err(Fallback::not_found_at(ErrorAt { ctx: Some(("Group", group.id)), ..ErrorAt::default() }));
        }
        return Ok(finish_web_resp(call.error(ApiError::NotFound), xhr));
    }
    let (membership, _just_created) =
        match super::memberships::add_user(&call, &group, &mut perm, target_uid, None).await? {
            Ok(m) => m,
            Err(res) => return Ok(finish_web_resp(res, xhr)),
        };
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    gdb::touch_groups(&mut tx, &[group.id], now).await?;
    tx.commit().await?;
    Ok(finish_web_resp(call.json(group_membership_as_json(&membership)), xhr))
}

pub async fn web_remove_user(
    State(app): State<AppState>,
    Path((group_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let json_fmt = req_wants_json(&req);
    let xhr = req_is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        web_remove_user_action(call, group_id, user_id, lang, json_fmt, xhr)
    })
    .await
}

async fn web_remove_user_action(
    call: Call,
    raw_group: String,
    raw_uid: String,
    lang: Option<String>,
    json_fmt: bool,
    xhr: bool,
) -> Outcome {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => {
            if !json_fmt || xhr {
                return Err(Fallback::not_found_at(ErrorAt::default()));
            }
            return Ok(res);
        }
    };
    let me = viewer_id(&call).expect("require_user");
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "manage"))
        })
        .await?;
    if !can_manage {
        if !json_fmt && !xhr {
            return Err(Fallback::unauthorized_at(ErrorAt::new("Group", group.id, None)));
        }
        return Ok(finish_web_resp(unauthorized(&call), xhr));
    }
    let target_uid = local_id(&raw_uid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(mem) = gdb::find_group_membership_by_user(pool, group.id, target_uid).await? else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'destroy' for nil".into()));
    };
    let deleted = super::memberships::remove_membership(pool, &group, &mem, call.ctx.clock.now_naive()).await?;
    Ok(finish_web_resp(call.json(group_membership_as_json(&deleted)), xhr))
}

pub async fn permissions(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| permissions_action(call, group_id, lang)).await
}

async fn permissions_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, me.map(UserId), "read"))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    const GROUP_RIGHTS_ORDER: &[&str] = &[
        "participate",
        "manage_calendar",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage_files_add",
        "manage_files_edit",
        "manage_files_delete",
        "manage_wiki_create",
        "manage_wiki_delete",
        "manage_wiki_update",
        "post_to_forum",
        "create_collaborations",
        "create_forum",
        "read_forum",
        "read",
        "read_announcements",
        "read_roster",
        "view_unpublished_items",
        "read_files",
        "send_messages",
        "send_messages_all",
        "moderate_forum",
        "delete",
        "manage",
        "allow_course_admin_actions",
        "manage_students",
        "update",
        "create",
        "participate_as_student",
        "join",
        "leave",
        "create_conferences",
        "read_as_admin",
        "read_sis",
        "view_user_logins",
        "read_email_addresses",
    ];
    let requested = params_array(&call, "permissions");
    let map = perm
        .ask(|p| {
            let pg = &p.facts.group_facts.groups[&group.id];
            let mut out = Map::new();
            if requested.is_empty() {
                for &r in GROUP_RIGHTS_ORDER {
                    out.insert(r.to_string(), Value::Bool(p.grants(pg, me.map(UserId), r)));
                }
            } else {
                for r in &requested {
                    // `rights_status` returns false for unknown rights without panicking
                    let allowed = if PolicyGroup::right(r).is_some() {
                        p.grants(pg, me.map(UserId), r)
                    } else {
                        false
                    };
                    out.insert(r.clone(), Value::Bool(allowed));
                }
            }
            out
        })
        .await?;
    Ok(call.json(Value::Object(map)))
}

pub async fn preview_html(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| preview_html_action(call, group_id, lang)).await
}

/// `GroupsController#preview_html`: `authorized_action(@context, @current_user, :read)`.
async fn preview_html_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    // `skip_before_action :require_user`: `get_context`, then `authorized_action`
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let Some(me) = viewer_id(&call) else {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Group", group.id, None)));
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "read"))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let html = call.params.get("html").unwrap_or("");
    if html.is_empty() {
        return Ok(call.json(json!({ "html": "" })));
    }
    let out = crate::user_content::preview_html(&call, "Group", group.id, html).await?;
    Ok(call.json(json!({ "html": out })))
}

pub async fn invite(State(app): State<AppState>, Path(group_id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| invite_action(call, group_id, lang)).await
}

/// `GroupsController#invite`: `UserList.new(params[:invitees], search_method: :preferred)`'s
/// users (new ones created from email addresses), each `@group.invite_user`.
async fn invite_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("api_prologue's require_user");
    let scope = GroupScope { users: vec![UserId(me)], groups: vec![group.id], ..Default::default() };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| p.facts.group_facts.groups.get(&group.id).is_some_and(|g| p.grants(g, Some(UserId(me)), "manage")))
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    // Pre-check group validation before `UserList#users` saves a new user;
    // `memberships::add_user` plans and writes GroupMembership notifications.
    let cat = match group.group_category_id {
        Some(cid) => gdb::find_active_group_category(pool, cid).await?,
        None => None,
    };
    let limited = group.max_membership.is_some() || cat.as_ref().is_some_and(|c| c.group_limit.is_some());
    if group.non_collaborative || limited || cat.as_ref().is_some_and(|c| c.self_signup.as_deref() == Some("restricted")) {
        return Err(Fallback("group invite membership validation"));
    }
    let root_id = group.root_account_id;
    let list = crate::routes::users::user_list_v1::resolve(pool, root_id, true, call.params.value("invitees")).await?;
    let mut new_users = Vec::new();
    let mut existing = Vec::new();
    for a in &list.addresses {
        match a.user_id {
            Some(uid) => existing.push(uid),
            None if a.kind == "email" => new_users.push((a, crate::routes::accounts::admins::user_list_user_names(a)?)),
            None => return Err(Fallback("group invite non-email new user")),
        }
    }
    // `User.where(id: ...)`: Postgres' order
    let mut user_ids = canvas_db::notify_store::heap_order(pool, &existing).await?;
    let now = call.ctx.clock.now_naive();
    // once a user or membership is written, a fallback would redo it
    let mut wrote = false;
    for (a, (name, sortable)) in new_users {
        wrote = true;
        user_ids.push(
            canvas_db::users_rows::create_user_list_user(
                pool,
                root_id,
                &name,
                &sortable,
                &generate_uuid(),
                &canvas_db::submissions_grading::generate_uuid_v4(),
                &a.address,
                &crate::routes::auth::crypto::canvas_slug(None, 25),
                now,
            )
            .await?,
        );
    }
    let scope = GroupScope {
        users: std::iter::once(me).chain(user_ids.iter().copied()).map(UserId).collect(),
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let mut memberships = Vec::with_capacity(user_ids.len());
    for uid in user_ids {
        let added = super::memberships::add_user(&call, &group, &mut perm, uid, Some("invited"))
            .await
            .map_err(|f| if wrote { crate::api::Fallback::after_write(f) } else { f })?;
        wrote = true;
        match added {
            Ok((m, _)) => memberships.push(m),
            Err(_) => return Err(crate::api::Fallback::AFTER_WRITE),
        }
    }
    let rendered = render_memberships_json(&call, &group, &memberships, &[], false).await?;
    Ok(call.json(Value::Array(rendered.into_iter().map(Value::Object).collect())))
}

pub async fn activity_stream(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        activity_stream_action(call, group_id, lang)
    })
    .await
}

async fn activity_stream_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    if call.params.get("context_code").is_some()
        || call.params.get("asset_type").is_some()
        || !call.params.list("asset_type").is_empty()
        || call.params.get("notification_categories").is_some()
        || !call.params.list("notification_categories").is_empty()
    {
        return Err(Fallback("group activity_stream filtered query"));
    }
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call).expect("require_user");
    if group.non_collaborative {
        let Some(ctx) = load_context_obj(&call, &group.context_type, group.context_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
        let allowed = perm
            .ask(|p| ctx.grants_any(p, Some(UserId(me)), super::GRANULAR_MANAGE_TAGS))
            .await?;
        if !allowed {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "Not authorized to manage differentiation tag." }),
            )));
        }
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "read"))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::dashboard_rows::has_visible_stream_items(
        pool,
        me,
        Some(("Group", group.id)),
        None,
    )
    .await?
    {
        let base = format!("{}/api/v1/groups/{}/activity_stream", call.origin, group.id);
        return crate::routes::dashboard::activity::render_activity_stream(&call, me, Some(("Group", group.id)), &base)
            .await;
    }
    let per_page = call
        .params
        .get("per_page")
        .map_or(21, api::paginate::ruby_to_i)
        .clamp(1, 100);
    let page = api::Page {
        current: call
            .params
            .get("page")
            .map_or(1, |p| api::paginate::ruby_to_i(p) as i128),
        per_page,
        total: 0,
    };
    if page.current < 1 {
        return Ok(call.error(ApiError::NotFound));
    }
    let base = format!("{}/api/v1/groups/{}/activity_stream", call.origin, group.id);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(json!([])), &link))
}

pub async fn activity_stream_summary(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        activity_stream_summary_action(call, group_id, lang)
    })
    .await
}

async fn activity_stream_summary_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_id).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call).expect("require_user");
    if group.non_collaborative {
        let Some(ctx) = load_context_obj(&call, &group.context_type, group.context_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
        let allowed = perm
            .ask(|p| ctx.grants_any(p, Some(UserId(me)), super::GRANULAR_MANAGE_TAGS))
            .await?;
        if !allowed {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "Not authorized to manage differentiation tag." }),
            )));
        }
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "read"))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let (rows, ann_rows) = canvas_db::dashboard_rows::stream_summary_counts(
        pool,
        me,
        Some(("Group", group.id)),
        None,
    )
    .await?;

    let mut full: std::collections::BTreeMap<(String, Option<String>, String), i64> =
        std::collections::BTreeMap::new();
    for r in rows {
        *full
            .entry((r.asset_type, r.notification_category, r.workflow_state))
            .or_insert(0) += r.count;
    }
    for (wf_state, ann_count) in ann_rows {
        full.insert(("Announcement".into(), None, wf_state.clone()), ann_count);
        if let Some(dt_entry) = full.get_mut(&("DiscussionTopic".into(), None, wf_state)) {
            *dt_entry -= ann_count;
        }
    }
    let mut totals: std::collections::BTreeMap<(String, Option<String>), i64> =
        std::collections::BTreeMap::new();
    let mut unreads: std::collections::BTreeMap<(String, Option<String>), i64> =
        std::collections::BTreeMap::new();
    for ((atype, cat, wf), count) in full {
        let key = (atype, cat);
        if wf == "unread" {
            *unreads.entry(key.clone()).or_insert(0) += count;
        }
        *totals.entry(key).or_insert(0) += count;
    }
    let mut items: Vec<(String, Value)> = totals
        .into_iter()
        .map(|((atype, cat), count)| {
            let unread = unreads
                .get(&(atype.clone(), cat.clone()))
                .copied()
                .unwrap_or(0);
            let mut m = Map::new();
            m.insert("type".into(), json!(atype));
            m.insert("notification_category".into(), json!(cat));
            m.insert("count".into(), json!(count));
            m.insert("unread_count".into(), json!(unread));
            (atype, Value::Object(m))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let summary: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
    Ok(call.json(Value::Array(summary)))
}

/// `Group#set_users(@group.context.users.where(id: Api.value_to_array(members)))`, decided
/// before any write: who loses a membership and who gains or rejoins one.
struct MembersPlan {
    /// `(membership id, moderator)`
    remove: Vec<(i64, Option<bool>)>,
    /// `(user_id, existing membership and its moderator flag)`
    add: Vec<(i64, Option<(i64, Option<bool>)>)>,
    allows_multiple: bool,
}

async fn plan_members(call: &Call, group: &gdb::GroupRow, raw: &Param) -> Result<MembersPlan, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `Api.value_to_array`: a list, or a comma-separated string; then `map(&:to_i).uniq`
    let texts: Vec<String> = match raw {
        Param::List(items) => items
            .iter()
            .map(|p| match p {
                Param::Str(t) | Param::Num(t) => Ok(t.clone()),
                _ => Err(Fallback("group update with members or sis stickiness")),
            })
            .collect::<Result<_, _>>()?,
        Param::Str(t) => t.split(',').map(str::to_string).collect(),
        Param::Num(t) => vec![t.clone()],
        _ => return Err(Fallback("group update with members or sis stickiness")),
    };
    let mut ids: Vec<i64> = Vec::new();
    for t in &texts {
        let id = api::paginate::ruby_to_i(t);
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if group.context_type != "Course" || group.non_collaborative {
        return Err(Fallback("group update with members or sis stickiness"));
    }
    let cat = match group.group_category_id {
        Some(cid) => gdb::find_active_group_category(pool, cid).await?,
        None => None,
    };
    // Membership callbacks the port doesn't model: due-date recompute, section homogeneity,
    // the group-full validation, auto leader order, the join notification
    if let Some(c) = &cat {
        if gdb::category_has_course_assignments(pool, "Course", group.context_id, c.id).await?
            || c.self_signup.as_deref() == Some("restricted")
            || c.auto_leader.is_some()
            || c.group_limit.is_some()
        {
            return Err(Fallback("group update with members or sis stickiness"));
        }
    }
    if group.max_membership.is_some() {
        return Err(Fallback("group update with members or sis stickiness"));
    }
    let current = gdb::list_group_memberships(pool, group.id, &["accepted", "invited", "requested", "rejected"]).await?;
    let users = gdb::course_users_in_order(pool, group.context_id, &ids).await?;
    let remove: Vec<(i64, Option<bool>)> =
        current.iter().filter(|m| !users.contains(&m.user_id)).map(|m| (m.id, m.moderator)).collect();
    let mut add = Vec::new();
    for uid in &users {
        match current.iter().find(|m| m.user_id == *uid) {
            Some(m) if m.workflow_state == "accepted" => {}
            Some(m) => add.push((*uid, Some((m.id, m.moderator)))),
            None => add.push((*uid, None)),
        }
    }
    if !add.is_empty() && gdb::notification_exists(pool, "New Context Group Membership").await? {
        return Err(Fallback("group update with members or sis stickiness"));
    }
    let role = cat.as_ref().and_then(|c| c.role.as_deref());
    Ok(MembersPlan { remove, add, allows_multiple: matches!(role, Some("communities" | "student_organized")) })
}

async fn apply_members(
    tx: &mut canvas_db::PgConnection,
    group: &gdb::GroupRow,
    plan: &MembersPlan,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    for (mid, moderator) in &plan.remove {
        gdb::update_group_membership(tx, *mid, "deleted", *moderator, now).await?;
        gdb::touch_groups(tx, &[group.id], now).await?;
        gdb::sync_group_leadership(tx, group.id, None, super::random_u64(), now).await?;
    }
    for (uid, existing) in &plan.add {
        // `invite_user` -> `add_user(user, "invited")` -> `auto_join` accepts it
        match existing {
            Some((mid, moderator)) => {
                gdb::update_group_membership(tx, *mid, "accepted", *moderator, now).await?;
            }
            None => {
                let uuid = generate_uuid();
                gdb::insert_group_membership(tx, group.id, *uid, "accepted", false, group.root_account_id, &uuid, now)
                    .await?;
            }
        }
        let mut touched = vec![group.id];
        if !plan.allows_multiple {
            if let Some(cat_id) = group.group_category_id {
                for pid in gdb::delete_peer_group_memberships(tx, group.id, cat_id, *uid, now).await? {
                    gdb::sync_group_leadership(tx, pid, None, super::random_u64(), now).await?;
                    touched.push(pid);
                }
            }
        }
        gdb::touch_groups(tx, &touched, now).await?;
        gdb::sync_group_leadership(tx, group.id, None, super::random_u64(), now).await?;
    }
    Ok(())
}
