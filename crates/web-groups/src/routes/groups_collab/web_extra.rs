//! Remaining `GroupsController` web endpoints:
//! - `GET /groups/:group_id/members` (`context_group_members`)
//! - `GET /courses/:course_id/group_unassigned_members` (`unassigned_members`)
//! - `GET /accounts/:account_id/group_unassigned_members` (`unassigned_members`)
//! - `GET /groups/:group_id/accept_invitation/:uuid` (`accept_invitation`)
//! - `GET /groups/new`, `/courses/:course_id/groups/new`, `/accounts/:account_id/groups/new` (`new`)

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::groups_collab_store as gdb;
use canvas_db::groups_web_rows as gwdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::courses::{Perm, accept_language, unauthorized};
use super::{
    ActionCat, ContextObj, Outcome, api_prologue, check_context_english, find_account, find_course,
    find_group, render_memberships_json, viewer_id,
};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::{self, AccountShell, CourseShell, Page, Req, Shell};
use crate::routes::auth::login_redirect::no_cache;

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn wants_json(req: &Request) -> bool {
    req.uri().path().ends_with(".json")
        || crate::api::format::negotiated_accept(req.headers()).is_some_and(|a| a.contains("application/json"))
        || is_xhr(req)
}

fn finish_web(res: Response, xhr: bool) -> Response {
    if xhr { res } else { no_cache(res) }
}

pub(super) async fn group_member_json_list(
    pool: &canvas_db::PgPool,
    course_id: Option<i64>,
    users: &[(i64, Option<String>, Option<String>)],
) -> Result<Vec<Value>, Fallback> {
    let mut sections_by_user: HashMap<i64, Vec<Value>> = HashMap::new();
    if let Some(cid) = course_id {
        let uids: Vec<i64> = users.iter().map(|(id, _, _)| *id).collect();
        for (uid, sid, sname) in gwdb::student_sections_for_course_users(pool, cid, &uids).await? {
            sections_by_user
                .entry(uid)
                .or_default()
                .push(json!({ "section_id": sid, "section_code": sname }));
        }
    }
    let mut out = Vec::with_capacity(users.len());
    for (uid, sortable, short) in users {
        let mut m = Map::new();
        m.insert("user_id".into(), json!(uid));
        m.insert("name".into(), json!(sortable));
        m.insert("display_name".into(), json!(short));
        if let Some(secs) = sections_by_user.get(uid) {
            m.insert("sections".into(), Value::Array(secs.clone()));
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

pub async fn context_group_members(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        context_group_members_action(call, group_id, json_fmt, xhr, lang)
    })
    .await
}

async fn context_group_members_action(
    call: Call,
    raw_group: String,
    json_fmt: bool,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(finish_web(res, xhr)),
    };
    let me = viewer_id(&call).expect("require_user");
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        accounts: vec![AccountId(group.account_id), AccountId(group.root_account_id)],
        courses: if group.context_type == "Course" {
            vec![CourseId(group.context_id)]
        } else {
            vec![]
        },
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "read_roster"))
        })
        .await?;
    if !can_read {
        if !json_fmt && !xhr {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Group", group.id, None)));
        }
        return Ok(finish_web(unauthorized(&call), xhr));
    }
    let pool = call.ctx.app.db.default_pool();
    let users = gwdb::group_member_rows(pool, group.id).await?;
    let course_id = (group.context_type == "Course").then_some(group.context_id);
    let items = group_member_json_list(pool, course_id, &users).await?;
    Ok(finish_web(call.json(Value::Array(items)), xhr))
}

pub async fn course_unassigned_members(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        unassigned_members_action(call, Some(course_id), None, json_fmt, xhr, lang)
    })
    .await
}

pub async fn account_unassigned_members(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        unassigned_members_action(call, None, Some(account_id), json_fmt, xhr, lang)
    })
    .await
}

async fn unassigned_members_action(
    call: Call,
    raw_course: Option<String>,
    raw_account: Option<String>,
    json_fmt: bool,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let ctx = if let Some(raw_c) = raw_course {
        match find_course(&call, &raw_c).await? {
            Ok(c) => ContextObj::Course(c),
            Err(res) => return Ok(finish_web(res, xhr)),
        }
    } else if let Some(raw_a) = raw_account {
        match find_account(&call, &raw_a).await? {
            Ok(a) => ContextObj::Account(a),
            Err(res) => return Ok(finish_web(res, xhr)),
        }
    } else {
        unreachable!("both routes pass a context id")
    };
    check_context_english(&call, &ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let cat_id = call
        .params
        .get("category_id")
        .and_then(|s| s.parse::<i64>().ok());
    let category = match cat_id {
        Some(cid) => gdb::find_active_group_category(pool, cid)
            .await?
            .filter(|c| c.context_type.as_deref() == Some(ctx.kind()) && c.context_id == Some(ctx.id())),
        None => None,
    };
    let Some(cat) = category else {
        let res = call.enc.render(StatusCode::NOT_FOUND, json!({}));
        return Ok(finish_web(res, xhr));
    };

    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (can_manage_tags, can_manage) = perm
        .ask(|p| {
            let u = Some(UserId(me));
            (
                ctx.grants_any(p, u, ActionCat::Add.rights(true))
                    || ctx.grants_any(p, u, ActionCat::Manage.rights(true))
                    || ctx.grants_any(p, u, ActionCat::Delete.rights(true)),
                ctx.grants_any(p, u, &["manage"]),
            )
        })
        .await?;

    if cat.non_collaborative && !can_manage_tags {
        let res = call.enc.render(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "Not authorized to manage differentiation tag." }),
        );
        return Ok(finish_web(res, xhr));
    }

    let group_ids = if cat.role.as_deref() == Some("student_organized") {
        Vec::new()
    } else {
        gwdb::active_group_ids_in_category(pool, cat.id).await?
    };

    match &ctx {
        ContextObj::Account(a) => {
            let page_num = call.params.get("page").map(api::paginate::ruby_to_i).unwrap_or(1).max(1);
            let per_page = call.params.get("per_page").map(api::paginate::ruby_to_i).unwrap_or(15).clamp(1, 100);
            let total = gwdb::account_unassigned_member_count(pool, a.id, &group_ids).await?;
            // `paginate` raises `Folio::InvalidPage` past the last page, before `authorized_action`
            if page_num > 1 && page_num > (total + per_page - 1) / per_page {
                return Err(Fallback::INVALID_PAGE);
            }
            if !can_manage {
                if !json_fmt && !xhr {
                    return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Account", a.id, None)));
                }
                return Ok(finish_web(unauthorized(&call), xhr));
            }
            let total_pages = ((total + per_page - 1) / per_page).max(1);
            if page_num <= total_pages && total > 0 {
                // `select("users.id, users.name", <sortable name key>)`:
                // `group_member_json` reads the unselected `short_name`
                return Err(Fallback::raised(
                    "ActiveModel::MissingAttributeError",
                    "missing attribute 'short_name' for User".into(),
                ));
            }
            let no_html = call.params.get("no_html").is_some();
            let mut body = json!({
                "pages": total_pages,
                "current_page": page_num,
                "next_page": if page_num < total_pages { json!(page_num + 1) } else { Value::Null },
                "previous_page": if page_num > 1 { json!(page_num - 1) } else { Value::Null },
                "total_entries": total,
                "users": [],
            });
            if !no_html {
                body.as_object_mut().unwrap().insert("pagination_html".into(), json!("\n"));
            }
            return Ok(finish_web(call.json(body), xhr));
        }
        ContextObj::Course(c) => {
            // `user_has_section_restrictions?`: only the viewer's own sections
            let sections = if gdb::user_has_section_restrictions(pool, c.id, me).await? {
                Some(gwdb::user_section_ids(pool, c.id, me).await?)
            } else {
                None
            };
            let page_num = call
                .params
                .get("page")
                .map(api::paginate::ruby_to_i)
                .unwrap_or(1)
                .max(1) as usize;
            let per_page = call
                .params
                .get("per_page")
                .map(api::paginate::ruby_to_i)
                .unwrap_or(15)
                .clamp(1, 100) as usize;
            let all_users = gwdb::course_unassigned_members(pool, c.id, &group_ids, sections.as_deref(), api::locale::collation(api::locale::current())).await?;
            let total = all_users.len();
            // `paginate` raises `Folio::InvalidPage` past the last page, before `authorized_action`
            if page_num > 1 && page_num > total.div_ceil(per_page) {
                return Err(Fallback::INVALID_PAGE);
            }
            if !can_manage {
                if !json_fmt && !xhr {
                    return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", c.id, None)));
                }
                return Ok(finish_web(unauthorized(&call), xhr));
            }
            let total_pages = total.div_ceil(per_page).max(1);
            let no_html = call.params.get("no_html").is_some();
            let start = (page_num - 1).saturating_mul(per_page);
            let slice = if start < total {
                &all_users[start..(start + per_page).min(total)]
            } else {
                &[]
            };
            let users_json = group_member_json_list(pool, Some(c.id), slice).await?;
            let next_page = if page_num < total_pages {
                json!(page_num + 1)
            } else {
                Value::Null
            };
            let prev_page = if page_num > 1 {
                json!(page_num - 1)
            } else {
                Value::Null
            };
            let mut body = Map::new();
            body.insert("pages".into(), json!(total_pages));
            body.insert("current_page".into(), json!(page_num));
            body.insert("next_page".into(), next_page);
            body.insert("previous_page".into(), prev_page);
            body.insert("total_entries".into(), json!(total));
            body.insert("users".into(), Value::Array(users_json));
            if !no_html {
                use crate::page::will_paginate::{Options, href, render_with};
                let path = format!("/courses/{}/group_unassigned_members", c.id);
                let html = render_with(page_num as i64, total_pages as i64,
                    |page| href(&path, &call.params, &[
                        ("context_id", c.id.to_string()), ("context_type", "Course".into()),
                    ], page),
                    Options {
                        inner_window: 3,
                        class: "unassigned_members_pagination",
                        previous: "«",
                        next: "»",
                        style: None,
                    });
                body.insert("pagination_html".into(), json!(format!("\n{html}")));
            }
            Ok(finish_web(call.json(Value::Object(body)), xhr))
        }
    }
}

pub async fn accept_invitation(
    State(app): State<AppState>,
    Path((group_id, uuid)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    api::serve(app, req, move |call| {
        accept_invitation_action(call, group_id, uuid, json_fmt, xhr, lang, headers)
    })
    .await
}

async fn accept_invitation_action(
    call: Call,
    raw_group: String,
    uuid: String,
    json_fmt: bool,
    xhr: bool,
    lang: Option<String>,
    headers: HeaderMap,
) -> Outcome {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(finish_web(res, xhr)),
    };
    if group.non_collaborative {
        let res = call.enc.render(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "Not authorized to manage differentiation tag." }),
        );
        return Ok(finish_web(res, xhr));
    }
    let pool = call.ctx.app.db.default_pool();
    let mut membership = gwdb::find_group_membership_by_uuid(pool, group.id, &uuid).await?;
    if let Some(m) = membership.as_mut()
        && m.workflow_state == "invited"
    {
        let due_date_assignments = super::memberships::due_date_assignments(pool, &group).await?;
        let cat = match group.group_category_id {
            Some(cid) => gdb::find_active_group_category(pool, cid).await?,
            None => None,
        };
        let auto_leader = cat.as_ref().and_then(|c| c.auto_leader.as_deref());
        let now = call.ctx.clock.now_naive();
        let mut tx = canvas_db::shards::begin_translated(pool, group.id).await?;
        let updated = gdb::update_group_membership(&mut tx, m.id, "accepted", m.moderator, now).await?;
        let allows_multiple = matches!(
            cat.as_ref().and_then(|c| c.role.as_deref()),
            Some("communities" | "student_organized")
        );
        let mut touched = vec![group.id];
        if !allows_multiple
            && let Some(cat_id) = group.group_category_id
        {
            for pid in gdb::delete_peer_group_memberships(&mut tx, group.id, cat_id, m.user_id, now).await? {
                gdb::sync_group_leadership(&mut tx, pid, auto_leader, super::random_u64(), now).await?;
                touched.push(pid);
            }
        }
        gdb::touch_groups(&mut tx, &touched, now).await?;
        // `update_group_leadership`
        gdb::sync_group_leadership(&mut tx, group.id, auto_leader, super::random_u64(), now).await?;
        tx.commit().await?;
        // after_commit `update_cached_due_dates`
        super::memberships::update_cached_due_dates(pool, &group, &due_date_assignments, m.user_id, None, now)
            .await
            .map_err(Fallback::after_write)?;
        *m = updated;
    }

    if let Some(m) = membership.filter(|m| m.workflow_state == "accepted") {
        if json_fmt {
            let mut rendered = render_memberships_json(&call, &group, &[m], &[], false).await?;
            return Ok(finish_web(
                call.json(Value::Object(rendered.pop().unwrap())),
                xhr,
            ));
        }
        let loc = format!("{}/groups/{}", call.origin, group.id);
        let mut res = no_cache(crate::redirect::found(&loc));
        {
            let key = &call.ctx.app.cookie_key;
            let now_ts = call.ctx.clock.now().timestamp();
            let mut sess =
                crate::routes::auth::session_cookie::SessionHash::from_headers(key, &headers, now_ts);
            let msg = format!("Welcome to the group {}!", group.name.as_deref().unwrap_or(""));
            let val = crate::routes::auth::session_cookie::SessionVal::Str(
                msg.into_bytes(),
                canvas_core::marshal::Encoding::Utf8,
            );
            sess.set(
                "flash",
                crate::routes::auth::session_cookie::marshal_hash(vec![
                    ("discard", crate::routes::auth::session_cookie::SessionVal::Array(Vec::new())),
                    ("flashes", crate::routes::auth::session_cookie::marshal_hash(vec![("notice", val)])),
                ]),
            );
            res.headers_mut()
                .append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        }
        Ok(res)
    } else if json_fmt {
        let mut res = Response::new(axum::body::Body::from(
            "Unable to find associated group invitation",
        ));
        *res.status_mut() = StatusCode::BAD_REQUEST;
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        Ok(finish_web(res, xhr))
    } else {
        let loc = format!("{}/", call.origin);
        Ok(no_cache(crate::redirect::found(&loc)))
    }
}

/// `GroupsController#new` on `/groups/new`: `get_context` reads the context
/// from the query, and with none `authorized_action(nil, ...)` raises.
pub async fn root_new_html(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let headers = parts.headers.clone();
    let req = Request::from_parts(parts.clone(), body);
    page::serve(app, req, move |req| async move {
        if req.ctx.login.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        if let Some(cid) = req.params.get("course_id").map(str::to_string) {
            return course_new_page(req, cid, headers).await;
        }
        if let Some(aid) = req.params.get("account_id").map(str::to_string) {
            return account_new_page(req, aid, headers).await;
        }
        if let Some(at) = super::before::other_context(&req.ctx, &req.params).await? {
            if let Some(("CourseSection", id)) = at.ctx {
                return section_new_page(req, parts, id).await;
            }
            return Err(Fallback::unauthorized_at(at));
        }
        Err(Fallback::nil_method("grants_any_right?"))
    })
    .await
}

/// A section never grants group management. The unauthorized layout
/// tries to link to a readable section, but Rails supplies the section
/// as the course argument to `course_section_url` and omits the section id.
async fn section_new_page(
    mut req: Req,
    parts: axum::http::request::Parts,
    id: i64,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let pool = req.ctx.app.db.default_pool();
    let section = canvas_db::pacing_rows::find_section(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let me = UserId(req.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id);
    let call = Call {
        origin: req.base_url(), ctx: req.ctx.clone(), params: req.params.clone(), enc: crate::api::Encoding::default(),
    };
    let scope = GroupScope {
        users: vec![me],
        courses: vec![CourseId(section.course_id)],
        course_sections: vec![id],
        ..Default::default()
    };
    let can_read = Perm::load(&call, &scope).await?.ask(|p| {
        p.facts.group_facts.course_sections.get(&id).is_some_and(|s| p.grants(s, Some(me), "read"))
    }).await?;
    if !can_read {
        let shell = Shell::load(&req).await?;
        return super::pages::render_unauthorized_no_context_wrap(
            &req, &shell, &parts.headers, Box::new(move |p| Page {
                js_env_from_view: true,
                context_asset: Some(format!("course_section_{id}")),
                context_in_env: true,
                ..p
            }),
        ).await;
    }
    let raw = gdb::section_route_attributes(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let attrs: Map<String, Value> = serde_json::from_str(&raw).map_err(crate::api::raised::db_err)?;
    let fields = attrs.iter().map(|(k, v)| {
        let value = match v {
            Value::Null => "nil".to_string(),
            Value::String(s) => crate::api::params::ruby_str_inspect(s),
            _ => v.to_string(),
        };
        format!("{k}: {value}")
    }).collect::<Vec<_>>().join(", ");
    let message = format!(
        r#"No route matches {{action: "show", controller: "sections", course_id: #<CourseSection {fields}>}}, missing required keys: [:id]"#
    );
    crate::after_write::note_context("CourseSection", id);
    let err = Fallback::raised("ActionController::UrlGenerationError", message.clone());
    if page::error_pages::is_xhr(&parts.headers) {
        return Err(err);
    }
    page::error_pages::streaming_failure(&req.ctx, parts, &format!("{message} caused by {message}")).await
}

pub async fn course_new_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_new_page(req, course_id, headers)).await
}

async fn course_new_page(req: Req, raw_course: String, headers: HeaderMap) -> Result<Response, Fallback> {
    let html = interactive_html(&headers);
    if !html && req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let cid = match super::before::page_context(&req, super::before::Kind::Course, &raw_course, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, cid, &["manage_groups_add"]).await?;
    if !ctx.can("manage_groups_add") {
        if !html {
            // `render_unauthorized_action`'s `format.json` (any non-HTML format)
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
        }
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            js_env_from_view: true,
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req, &shell, ctx, &headers, opts,
        )
        .await;
    }
    let layout = Some(Box::new(move |p| ctx.page(p)) as Box<dyn FnOnce(Page) -> Page + Send>);
    new_missing_template(req, &shell, &headers, layout).await
}

pub async fn account_new_html(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| account_new_page(req, account_id, headers)).await
}

async fn account_new_page(req: Req, raw_account: String, headers: HeaderMap) -> Result<Response, Fallback> {
    let aid = page::account_id_param(&req, &raw_account).await?;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, aid, &["manage_groups_add"]).await?;
    if !ctx.can("manage_groups_add") {
        let wrap = Box::new(move |p| Page {
            js_env_from_view: true,
            ..ctx.page(p)
        });
        return super::pages::render_unauthorized_page(
            &req, &shell, &headers, wrap, None, None, false,
        )
        .await;
    }
    let layout = Some(Box::new(move |p| ctx.page(p)) as Box<dyn FnOnce(Page) -> Page + Send>);
    new_missing_template(req, &shell, &headers, layout).await
}

/// A non-XHR request whose format is HTML (an empty, browser-like or
/// `text/html` `Accept`).
fn interactive_html(headers: &HeaderMap) -> bool {
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("").trim();
    !crate::page::error_pages::is_xhr(headers)
        && (accept.is_empty() || crate::routes::files::browser_like_accept(accept) || accept.starts_with("text/html"))
}

/// `groups#new` has no view: `default_render` raises `MissingExactTemplate`
/// (Rails' 406) for `interactive_browser_request?` (a non-XHR GET whose
/// format is HTML) and answers anything else with `head :no_content`.
async fn new_missing_template(
    mut req: Req,
    shell: &Shell,
    headers: &HeaderMap,
    layout: Option<Box<dyn FnOnce(Page) -> Page + Send>>,
) -> Result<Response, Fallback> {
    if crate::page::error_pages::is_xhr(headers) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if !interactive_html(headers) {
        // `cache_buster`'s `set_no_cache_headers` on a non-XHR request
        return Ok(no_cache(StatusCode::NO_CONTENT.into_response()));
    }
    let nf = crate::page::error_pages::NotFound { layout, ..Default::default() };
    crate::page::error_pages::render_not_acceptable(&mut req, Some(shell), headers, nf).await
}
