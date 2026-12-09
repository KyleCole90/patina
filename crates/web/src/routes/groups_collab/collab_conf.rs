//! `CollaborationsController` and `ConferencesController` API handlers.

use std::collections::HashMap;

use base64::Engine as _;
use chrono::NaiveDateTime;

use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use canvas_db::feature_flags::ContextRef;
use canvas_db::groups_collab_store::{
    self as gdb, CollaborationRow, CollaboratorRow, WebConferenceRow,
};
use canvas_db::serializer_rows::{self as sdb, Roster, RosterQuery, Visibility};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, Unported};
use serde_json::{Map, Value, json};
use yaml_rust2::{Yaml, YamlLoader};

use super::{
    ContextObj, GRANULAR_MANAGE_COURSE_CONTENT, Outcome, api_prologue, check_context_english,
    course_tab_hidden, feature_enabled, find_course, find_group, is_token_request, local_id,
    paginate_slice, params_array, strip_ext, viewer_id,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{Perm, accept_language, unauthorized, view};

// ---------------------------------------------------------------------------
// Collaborations
// ---------------------------------------------------------------------------

pub(super) async fn check_collaborations_configured(
    call: &Call,
    context_type: &str,
    context_id: i64,
    account_id: i64,
) -> Result<bool, Fallback> {
    if feature_enabled(
        call,
        ContextRef::Account(call.ctx.domain_root_account.id),
        "new_collaborations",
    )
    .await?
    {
        return Ok(true);
    }
    let pool = call.ctx.app.db.default_pool();
    let chain: Vec<i64> = sdb::accounts_with_chain(pool, &[account_id])
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    Ok(gdb::any_collaboration_plugin_or_tool(pool, context_type, context_id, &chain).await?)
}

pub async fn course_potential_collaborators(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        course_potential_collaborators_action(call, course_id, lang)
    })
    .await
}

async fn course_potential_collaborators_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ctx = ContextObj::Course(course.clone());
    check_context_english(&call, &ctx).await?;
    if !check_collaborations_configured(&call, "Course", course.id, course.account_id).await? {
        return super::before::collaborations_not_configured(&call, &format!("/courses/{}", course.id)).await;
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }

    let me = viewer_id(&call);
    let pool = call.ctx.app.db.default_pool();
    let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
    let (read_roster, admin) = perm
        .ask(|p| {
            let rr = ctx.grants(p, me.map(UserId), "read_roster");
            let adm = [
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| ctx.grants(p, me.map(UserId), r));
            (rr, adm)
        })
        .await?;
    if !read_roster {
        return Ok(unauthorized(&call));
    }

    // `course.potential_collaborators_for(@current_user)` = `course.users_visible_to(@current_user).order(:sortable_name)`
    let mut vis = match me {
        Some(uid) => sdb::visibilities(pool, course.id, uid).await?,
        None => vec![],
    };
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_sections = !vis.is_empty() && vis.iter().all(|v| v.1);
    let sections: Vec<i64> = vis.iter().map(|v| v.0).collect();
    let visibility = if limited_to_sections {
        if admin {
            Visibility::Sections(sections)
        } else {
            Visibility::SectionsLimited(sections)
        }
    } else if admin {
        Visibility::Full
    } else {
        Visibility::Limited
    };

    let all_uids = sdb::roster_page(
        pool,
        &RosterQuery {
            course_id: course.id,
            roster: Roster::Current,
            visibility: &visibility,
            states: None,
            types: None,
            user_ids: None,
            limit: 100_000,
            offset: 0,
        },
    )
    .await?;

    let base_path = format!("/api/v1/courses/{}/potential_collaborators", course.id);
    let (page_uids, link) = paginate_slice(&call, &base_path, &all_uids)?;
    let body = render_collab_users(&call, page_uids, Some(course.id)).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

pub async fn group_potential_collaborators(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        group_potential_collaborators_action(call, group_id, lang)
    })
    .await
}

async fn group_potential_collaborators_action(
    call: Call,
    raw_group: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    if !check_collaborations_configured(&call, "Group", group.id, group.account_id).await? {
        return super::before::collaborations_not_configured(&call, &format!("/groups/{}", group.id)).await;
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }

    let me = viewer_id(&call);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (read_roster, is_group_admin) = perm
        .ask(|p| {
            let pg = &p.facts.group_facts.groups[&group.id];
            let rr = p.grants(pg, me.map(UserId), "read_roster");
            let adm = ["manage_students", "read_sis", "view_user_logins"]
                .iter()
                .any(|r| p.grants(pg, me.map(UserId), r));
            (rr, adm)
        })
        .await?;
    if !read_roster {
        return Ok(unauthorized(&call));
    }
    if is_group_admin && group.context_type != "Course" {
        return Err(Fallback("group potential_collaborators account group admin"));
    }

    let pool = call.ctx.app.db.default_pool();
    let course_id = (group.context_type == "Course").then_some(group.context_id);
    let all_uids = gdb::group_potential_collaborator_user_ids(pool, group.id, course_id).await?;
    let base_path = format!("/api/v1/groups/{}/potential_collaborators", group.id);
    let (page_uids, link) = paginate_slice(&call, &base_path, &all_uids)?;

    // In `potential_collaborators` for a group, `@context` is `@group` (not Course), so
    // `user_json` calls `user_json_is_admin?(group, me)` and `user_can_read_sis_data?(me, group)`.
    // For a Course-owned group where group admin/sis matches course admin/sis, pass `course_id`.
    let body = render_collab_users(&call, page_uids, course_id).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn render_collab_users(
    call: &Call,
    user_ids: &[i64],
    course_id: Option<i64>,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call);
    let need = Need {
        course: course_id,
        users: user_ids.to_vec(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(call, &rows.policy_scope(me, call.ctx.domain_root_account.id)).await?;
    let body = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            user_ids
                .iter()
                .map(|&uid| {
                    v.user_json(&UserArgs {
                        user: uid,
                        includes: &[],
                        course: course_id,
                        enrollments: None,
                        excludes: &[],
                    })
                    .map(Value::Object)
                })
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(body)
}

pub async fn course_collaborations(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        collaborations_api_index(call, CollabContext::Course(course_id), lang)
    })
    .await
}

pub async fn group_collaborations(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        collaborations_api_index(call, CollabContext::Group(group_id), lang)
    })
    .await
}

enum CollabContext {
    Course(String),
    Group(String),
}

async fn collaborations_api_index(
    call: Call,
    ctx_in: CollabContext,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }

    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call);

    let (
        ctx_type,
        ctx_id,
        root_account_id,
        ctx_name,
        base_path,
        can_read,
        can_manage_content,
        can_edit,
        can_delete,
        can_create,
    ) = match ctx_in {
        CollabContext::Course(raw) => {
            let course = match find_course(&call, &raw).await? {
                Ok(c) => c,
                Err(res) => return Ok(res),
            };
            let ctx = ContextObj::Course(course.clone());
            check_context_english(&call, &ctx).await?;
            if !check_collaborations_configured(&call, "Course", course.id, course.account_id).await? {
                return super::before::collaborations_not_configured(&call, &format!("/courses/{}", course.id)).await;
            }
            if let Some(res) = reject_student_view(&call).await? {
                return Ok(res);
            }
            let mut perm = Perm::load(&call, &ctx.scope(me)).await?;
            let (read, manage, edit, del, create) = perm
                .ask(|p| {
                    (
                        ctx.grants(p, me.map(UserId), "read"),
                        ctx.grants_any(p, me.map(UserId), GRANULAR_MANAGE_COURSE_CONTENT),
                        ctx.grants(p, me.map(UserId), "manage_course_content_edit"),
                        ctx.grants(p, me.map(UserId), "manage_course_content_delete"),
                        ctx.grants(p, me.map(UserId), "create_collaborations"),
                    )
                })
                .await?;
            if !read {
                return Ok(unauthorized(&call));
            }
            if course_tab_hidden(&course, "collaborations")? {
                return Err(Fallback("collaborations tab disabled"));
            }
            (
                "Course",
                course.id,
                course.root_account_id,
                course.name.clone(),
                format!("/api/v1/courses/{}/collaborations", course.id),
                read,
                manage,
                edit,
                del,
                create,
            )
        }
        CollabContext::Group(raw) => {
            let group = match find_group(&call, &raw).await? {
                Ok(g) => g,
                Err(res) => return Ok(res),
            };
            if !check_collaborations_configured(&call, "Group", group.id, group.account_id).await? {
                return super::before::collaborations_not_configured(&call, &format!("/groups/{}", group.id)).await;
            }
            if let Some(res) = reject_student_view(&call).await? {
                return Ok(res);
            }
            let scope = GroupScope {
                users: me.map(UserId).into_iter().collect(),
                groups: vec![group.id],
                ..Default::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let (read, manage, edit, del, create) = perm
                .ask(|p| {
                    let pg = &p.facts.group_facts.groups[&group.id];
                    (
                        p.grants(pg, me.map(UserId), "read"),
                        GRANULAR_MANAGE_COURSE_CONTENT
                            .iter()
                            .any(|r| p.grants(pg, me.map(UserId), r)),
                        p.grants(pg, me.map(UserId), "manage_course_content_edit"),
                        p.grants(pg, me.map(UserId), "manage_course_content_delete"),
                        p.grants(pg, me.map(UserId), "create_collaborations"),
                    )
                })
                .await?;
            if !read {
                return Ok(unauthorized(&call));
            }
            (
                "Group",
                group.id,
                group.root_account_id,
                group.name.clone(),
                format!("/api/v1/groups/{}/collaborations", group.id),
                read,
                manage,
                edit,
                del,
                create,
            )
        }
    };
    let _ = can_read;

    let list = gdb::list_external_tool_collaborations(
        pool,
        ctx_type,
        ctx_id,
        me,
        can_manage_content,
    )
    .await?;
    let (page_list, link) = paginate_slice(&call, &base_path, &list)?;

    let body: Vec<Value> = page_list
        .iter()
        .map(|c| collaboration_json(c, me, can_edit, can_delete, can_create))
        .collect();
    // logged once no Fallback can follow, so Rails doesn't log it twice
    if is_token_request(&call)
        && call.params.get("page").map_or(0, api::paginate::ruby_to_i) <= 1
    {
        if let Some(uid) = me {
            let mtype = match ctx_type {
                "Course" => gdb::user_course_membership_type(pool, ctx_id, uid).await?,
                "Group" => {
                    if gdb::user_has_group_membership(pool, ctx_id, uid).await? {
                        Some("GroupMembership".to_string())
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let asset_code = format!(
                "collaborations:{}_{}",
                ctx_type.to_ascii_lowercase(),
                ctx_id
            );
            let now = call.ctx.clock.now_naive();
            let _ = gdb::log_asset_access(
                pool,
                uid,
                ctx_type,
                ctx_id,
                root_account_id,
                &asset_code,
                "collaborations",
                "other",
                ctx_name.as_deref(),
                mtype.as_deref(),
                now,
            )
            .await;
        }
    }

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

fn collaboration_json(
    c: &CollaborationRow,
    me: Option<i64>,
    ctx_edit: bool,
    ctx_delete: bool,
    ctx_create: bool,
) -> Value {
    let update_url = extract_yaml_string(c.data.as_deref(), "updateUrl");
    let is_author = me.is_some() && c.user_id == me;
    let can_update = ctx_edit || (is_author && ctx_create);
    let can_delete = ctx_delete || (is_author && ctx_create);

    let mut m = Map::new();
    // attribute_whitelist = %w[id collaboration_type document_id user_id context_id context_type url created_at updated_at description title type update_url]
    m.insert("id".into(), json!(c.id));
    m.insert("collaboration_type".into(), json!(c.collaboration_type));
    m.insert("document_id".into(), json!(c.document_id));
    m.insert("user_id".into(), json!(c.user_id));
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("url".into(), json!(c.url));
    m.insert("created_at".into(), canvas_serializers::time(Some(c.created_at)));
    m.insert("updated_at".into(), canvas_serializers::time(Some(c.updated_at)));
    m.insert("description".into(), json!(c.description));
    m.insert("title".into(), json!(c.title));
    m.insert("type".into(), json!(c.kind));
    m.insert("user_name".into(), json!(c.user_name));
    m.insert("update_url".into(), json!(update_url));
    m.insert(
        "permissions".into(),
        json!({ "update": can_update, "delete": can_delete }),
    );
    Value::Object(m)
}

fn extract_yaml_string(raw: Option<&str>, key: &str) -> Option<String> {
    let raw = raw?;
    if raw.trim().is_empty() {
        return None;
    }
    let docs = YamlLoader::load_from_str(raw).ok()?;
    let Yaml::Hash(map) = docs.first()? else {
        return None;
    };
    map.get(&Yaml::String(key.to_string()))
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

pub async fn collaboration_members(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| collaboration_members_action(call, id, lang)).await
}

async fn collaboration_members_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let includes = params_array(&call, "include");
    if includes
        .iter()
        .any(|i| i == "collaborator_lti_id" || i == "avatar_image_url")
    {
        return Err(Fallback("collaborator_json lti_id or avatar_image_url"));
    }

    let (stem, _) = strip_ext(&raw_id);
    let collab_id = local_id(stem)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(collab) = gdb::find_collaboration(pool, collab_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = viewer_id(&call).expect("require_user");
    let account_id = match collab.context_type.as_str() {
        "Course" => gdb::find_course(pool, collab.context_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?
            .account_id,
        "Group" => gdb::find_group(pool, collab.context_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?
            .account_id,
        _ => return Err(Fallback("collaboration unknown context")),
    };
    if !check_collaborations_configured(&call, &collab.context_type, collab.context_id, account_id).await? {
        let path = format!("/{}s/{}", collab.context_type.to_ascii_lowercase(), collab.context_id);
        return super::before::collaborations_not_configured(&call, &path).await;
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }

    // `Collaboration#set_policy` for `:read`
    let is_author = collab.user_id == Some(me);
    let is_collab = is_author || gdb::user_is_collaborator(pool, collab.id, me).await?;
    let can_read = if is_collab {
        true
    } else {
        match collab.context_type.as_str() {
            "Course" => {
                let scope = GroupScope {
                    users: vec![UserId(me)],
                    courses: vec![CourseId(collab.context_id)],
                    ..Default::default()
                };
                let mut perm = Perm::load(&call, &scope).await?;
                perm.ask(|p| {
                    let c = &p.facts.courses[&CourseId(collab.context_id)];
                    p.grants(c, Some(UserId(me)), "manage_course_content_edit")
                        || p.grants(c, Some(UserId(me)), "manage_course_content_delete")
                })
                .await?
            }
            "Group" => {
                let scope = GroupScope {
                    users: vec![UserId(me)],
                    groups: vec![collab.context_id],
                    ..Default::default()
                };
                let mut perm = Perm::load(&call, &scope).await?;
                perm.ask(|p| {
                    let g = &p.facts.group_facts.groups[&collab.context_id];
                    p.grants(g, Some(UserId(me)), "manage_course_content_edit")
                        || p.grants(g, Some(UserId(me)), "manage_course_content_delete")
                })
                .await?
            }
            _ => false,
        }
    };
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let list = gdb::list_collaborators(pool, collab.id).await?;
    let base_path = format!("/api/v1/collaborations/{}/members", collab.id);
    let (page_list, link) = paginate_slice(&call, &base_path, &list)?;

    let body: Vec<Value> = page_list.iter().map(collaborator_json).collect();
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

fn collaborator_json(c: &CollaboratorRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    if let Some(gid) = c.group_id {
        m.insert("type".into(), json!("group"));
        m.insert("name".into(), json!(c.group_name));
        m.insert("collaborator_id".into(), json!(gid));
    } else {
        m.insert("type".into(), json!("user"));
        m.insert("name".into(), json!(c.user_sortable_name));
        m.insert("collaborator_id".into(), json!(c.user_id));
    }
    Value::Object(m)
}

// ---------------------------------------------------------------------------
// Conferences
// ---------------------------------------------------------------------------

fn plugin_conference_type_name(plugin_name: &str) -> Option<&'static str> {
    match plugin_name {
        "wimba" => Some("Wimba"),
        "big_blue_button" => Some("BigBlueButton"),
        "adobe_connect" => Some("AdobeConnect"),
        "dimdim" => Some("Dimdim"),
        _ => None,
    }
}

pub async fn course_conferences(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        conferences_index_action(call, ConfContext::Course(course_id), lang)
    })
    .await
}

pub async fn group_conferences(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        conferences_index_action(call, ConfContext::Group(group_id), lang)
    })
    .await
}

enum ConfContext {
    Course(String),
    Group(String),
}

async fn conferences_index_action(call: Call, ctx_in: ConfContext, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }

    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let plugins = gdb::enabled_conference_plugins(pool).await?;
    let enabled_types: Vec<String> = plugins
        .iter()
        .filter_map(|p| plugin_conference_type_name(&p.name).map(str::to_string))
        .collect();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let lti_placement = feature_enabled(
        &call,
        ContextRef::Account(site_admin),
        "conference_selection_lti_placement",
    )
    .await?;
    if lti_placement {
        return Err(Fallback("conference_selection_lti_placement enabled"));
    }
    if !plugins.is_empty() && enabled_types.is_empty() {
        return Err(Fallback("conference plugins without a known type"));
    }

    let (ctx_type, ctx_id, root_account_id, ctx_name, base_path, can_manage_content) = match ctx_in {
        ConfContext::Course(raw) => {
            let course = match find_course(&call, &raw).await? {
                Ok(c) => c,
                Err(res) => return Ok(res),
            };
            if plugins.is_empty() {
                return super::before::conferences_not_configured(&call, &format!("/courses/{}", course.id)).await;
            }
            if let Some(res) = reject_student_view(&call).await? {
                return Ok(res);
            }
            let ctx = ContextObj::Course(course.clone());
            check_context_english(&call, &ctx).await?;
            let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
            let (read, manage) = perm
                .ask(|p| {
                    (
                        ctx.grants(p, Some(UserId(me)), "read"),
                        ctx.grants_any(p, Some(UserId(me)), GRANULAR_MANAGE_COURSE_CONTENT),
                    )
                })
                .await?;
            if !read {
                return Ok(unauthorized(&call));
            }
            if course_tab_hidden(&course, "conferences")? {
                return Err(Fallback("conferences tab disabled"));
            }
            (
                "Course",
                course.id,
                course.root_account_id,
                course.name.clone(),
                format!("/api/v1/courses/{}/conferences", course.id),
                manage,
            )
        }
        ConfContext::Group(raw) => {
            let group = match find_group(&call, &raw).await? {
                Ok(g) => g,
                Err(res) => return Ok(res),
            };
            if plugins.is_empty() {
                return super::before::conferences_not_configured(&call, &format!("/groups/{}", group.id)).await;
            }
            if let Some(res) = reject_student_view(&call).await? {
                return Ok(res);
            }
            let scope = GroupScope {
                users: vec![UserId(me)],
                groups: vec![group.id],
                ..Default::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let (read, manage) = perm
                .ask(|p| {
                    let pg = &p.facts.group_facts.groups[&group.id];
                    (
                        p.grants(pg, Some(UserId(me)), "read"),
                        GRANULAR_MANAGE_COURSE_CONTENT
                            .iter()
                            .any(|r| p.grants(pg, Some(UserId(me)), r)),
                    )
                })
                .await?;
            if !read {
                return Ok(unauthorized(&call));
            }
            (
                "Group",
                group.id,
                group.root_account_id,
                group.name.clone(),
                format!("/api/v1/groups/{}/conferences", group.id),
                manage,
            )
        }
    };

    let participant_filter = if can_manage_content { None } else { Some(me) };
    let list = gdb::list_context_conferences(
        pool,
        ctx_type,
        ctx_id,
        &enabled_types,
        participant_filter,
    )
    .await?;
    let (page_list, link) = paginate_slice(&call, &base_path, &list)?;
    if page_list.iter().any(|c| {
        c.conference_type.as_deref() == Some("BigBlueButton")
            && c.conference_key.is_some()
            && super::collab_conf_html::yaml_get_bool_pub(c.settings.as_deref(), "record")
    }) {
        return Err(Fallback("BigBlueButton preload_recordings"));
    }
    let rendered = render_conferences_json(&call, page_list, lti_placement).await?;
    // logged once no Fallback can follow, so Rails doesn't log it twice
    if is_token_request(&call)
        && call.params.get("page").map_or(0, api::paginate::ruby_to_i) <= 1
    {
        let mtype = match ctx_type {
            "Course" => gdb::user_course_membership_type(pool, ctx_id, me).await?,
            "Group" => {
                if gdb::user_has_group_membership(pool, ctx_id, me).await? {
                    Some("GroupMembership".to_string())
                } else {
                    None
                }
            }
            _ => None,
        };
        let asset_code = format!("conferences:{}_{}", ctx_type.to_ascii_lowercase(), ctx_id);
        let now = call.ctx.clock.now_naive();
        let _ = gdb::log_asset_access(
            pool,
            me,
            ctx_type,
            ctx_id,
            root_account_id,
            &asset_code,
            "conferences",
            "other",
            ctx_name.as_deref(),
            mtype.as_deref(),
            now,
        )
        .await;
    }

    Ok(api::with_link(
        call.json(json!({ "conferences": rendered })),
        &link,
    ))
}

pub async fn conferences_for_user(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| conferences_for_user_action(call, lang)).await
}

async fn conferences_for_user_action(call: Call, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    // Note: `conferences#for_user` calls `log_api_asset_access(["conferences"], ...)`,
    // which returns immediately in Rails because `@context` is nil.
    let pool = call.ctx.app.db.default_pool();
    if gdb::count_shards(pool).await? > 1 {
        return Err(Fallback("multi-shard conferences#for_user"));
    }
    // `BookmarkedCollection.merge(["courses", ...], ["groups", ...])` with
    // `Plannable::Bookmarker.new(WebConference, true, :created_at, :id)`
    // `page_to_bookmark`: a digits page past 1 raises `InvalidPage` (once the
    // pager runs, after the config check); a bookmark that won't decode, or
    // any other page, is the first page
    // `current_bookmark`: the decoded bookmark's page, else "first"
    let mut invalid_page = false;
    let mut current = "first".to_string();
    let after: Option<(NaiveDateTime, i64)> = match call.params.value("page").and_then(|p| p.text()) {
        Some(t) if t.contains('\n') => return Err(Fallback("conferences#for_user multi-line page param")),
        Some(t) if t.starts_with("bookmark:") => match api::paginate::json_token_decode(&t["bookmark:".len()..]) {
            None => None,
            Some(v) => {
                current = t.to_string();
                Some(conference_bookmark(&v)?)
            }
        },
        Some(t) => {
            invalid_page = api::paginate::bookmark_page_invalid(t);
            None
        }
        None => None,
    };

    let plugins = gdb::enabled_conference_plugins(pool).await?;
    let enabled_types: Vec<String> = plugins
        .iter()
        .filter_map(|p| plugin_conference_type_name(&p.name).map(str::to_string))
        .collect();
    if enabled_types.is_empty() {
        return Ok(call.json(json!({ "conferences": [] })));
    }
    if invalid_page {
        return Ok(call.error(api::paginate::invalid_page()));
    }
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let lti_placement = feature_enabled(
        &call,
        ContextRef::Account(site_admin),
        "conference_selection_lti_placement",
    )
    .await?;
    if lti_placement {
        return Err(Fallback("conference_selection_lti_placement enabled"));
    }

    let me = viewer_id(&call).expect("require_user");
    let live_only = call.params.get("state") == Some("live");
    let now = call.ctx.clock.now_naive();

    // Note: `WebConference.active` checks ALL registered plugins (`Wimba`, `BigBlueButton`, `AdobeConnect`, `Dimdim`),
    // even if a plugin was disabled after creation, as long as `WebConference.config` is truthy!
    let all_active_types = vec![
        "Wimba".to_string(),
        "BigBlueButton".to_string(),
        "AdobeConnect".to_string(),
        "Dimdim".to_string(),
    ];
    let list = gdb::list_user_conferences(pool, me, &all_active_types, live_only, now).await?;

    let per_page = call
        .params
        .get("per_page")
        .map_or(api::paginate::PER_PAGE, api::paginate::ruby_to_i)
        .clamp(1, api::paginate::MAX_PER_PAGE) as usize;
    // descending (created_at, id): keep what sorts strictly after the bookmark
    let rest: Vec<_> = list
        .into_iter()
        .filter(|c| after.is_none_or(|(t, id)| (c.created_at, c.id) < (t, id)))
        .collect();
    let page_list = &rest[..rest.len().min(per_page)];
    let next = (rest.len() > per_page).then(|| {
        let last = &page_list[page_list.len() - 1];
        let label = if last.context_type == "Group" { "groups" } else { "courses" };
        let dt = format!(
            "{}.{:06}",
            last.created_at.format("%Y-%m-%d %H:%M:%S"),
            last.created_at.and_utc().timestamp_subsec_micros()
        );
        let raw = serde_json::to_string(&json!([label, [dt, last.id]])).expect("json");
        format!("bookmark:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw))
    });
    let rendered = render_conferences_json(&call, page_list, lti_placement).await?;
    let base = format!("{}/api/v1/conferences", call.origin);
    let link = bookmarked_link(&base, &call.params, &current, next.as_deref(), per_page);
    Ok(api::with_link(
        call.json(json!({ "conferences": rendered })),
        &link,
    ))
}

async fn render_conferences_json(
    call: &Call,
    confs: &[WebConferenceRow],
    lti_placement: bool,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let ids: Vec<i64> = confs.iter().map(|c| c.id).collect();
    let participants = gdb::list_conference_participants(pool, &ids).await?;
    let mut users_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut invitees_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut attendees_map: HashMap<i64, Vec<i64>> = HashMap::new();
    for p in participants {
        users_map.entry(p.web_conference_id).or_default().push(p.user_id);
        match p.participation_type.as_deref() {
            Some("invitee") => invitees_map.entry(p.web_conference_id).or_default().push(p.user_id),
            Some("attendee") => attendees_map.entry(p.web_conference_id).or_default().push(p.user_id),
            _ => {}
        }
    }

    let mut out = Vec::with_capacity(confs.len());
    for c in confs {
        // BigBlueButton / Wimba may define `user_setting_fields` or `admin_settings_url`;
        // Wimba has no user_setting_fields and no admin_settings_url.
        let has_advanced = matches!(c.conference_type.as_deref(), Some("Wimba" | "AdobeConnect"));
        let long_running = c.duration.is_none();
        let mut m = Map::new();
        m.insert("id".into(), json!(c.id));
        m.insert("title".into(), json!(c.title));
        m.insert("conference_type".into(), json!(c.conference_type));
        m.insert("description".into(), json!(c.description));
        m.insert("duration".into(), json!(c.duration.map(|d| d as i64)));
        m.insert("ended_at".into(), canvas_serializers::time(c.ended_at));
        m.insert("started_at".into(), canvas_serializers::time(c.started_at));
        m.insert("conference_key".into(), json!(c.conference_key));
        m.insert("context_type".into(), json!(c.context_type));
        m.insert("context_id".into(), json!(c.context_id));
        m.insert("start_at".into(), canvas_serializers::time(c.start_at));
        m.insert("end_at".into(), canvas_serializers::time(c.end_at));
        m.insert("has_advanced_settings".into(), Value::Bool(has_advanced));
        m.insert("has_calendar_event".into(), json!(0));
        m.insert("long_running".into(), Value::Bool(long_running));
        let user_settings = if c.conference_type.as_deref() == Some("BigBlueButton") {
            super::collab_conf_html::bbb_user_settings_json_pub(c.settings.as_deref())
        } else {
            json!({})
        };
        m.insert("user_settings".into(), user_settings);
        m.insert("recordings".into(), json!([]));
        let url_prefix = match c.context_type.as_str() {
            "Course" => format!("/courses/{}/conferences/{}", c.context_id, c.id),
            "Group" => format!("/groups/{}/conferences/{}", c.context_id, c.id),
            "Account" => format!("/accounts/{}/conferences/{}", c.context_id, c.id),
            _ => return Err(Fallback("conference unknown context_type")),
        };
        m.insert("url".into(), Value::String(url_prefix));
        m.insert("join_url".into(), Value::Null);
        if lti_placement {
            m.insert("lti_settings".into(), Value::Null);
        }
        let u = users_map.get(&c.id).cloned().unwrap_or_default();
        let inv = invitees_map.get(&c.id).cloned().unwrap_or_default();
        let att = attendees_map.get(&c.id).cloned().unwrap_or_default();
        m.insert("users".into(), json!(u));
        m.insert("invitees".into(), json!(inv));
        m.insert("attendees".into(), json!(att));
        out.push(Value::Object(m));
    }
    Ok(out)
}

/// `conferences#recording_ready` for a BigBlueButton conference while the
/// BigBlueButton plugin isn't enabled: `@conference.config` is nil, so
/// `config[:secret_dec]` raises `NoMethodError` (an `ErrorReport` and the
/// API's 500). With the plugin, the JWT check goes to Rails.
pub async fn recording_ready(
    State(app): State<AppState>,
    Path((course_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    // `skip_before_action :load_user`: no token or session user
    let mut parts = parts;
    parts.headers.remove(axum::http::header::AUTHORIZATION);
    parts.headers.remove("x-canvas-test-pseudonym");
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve(app, req, move |mut call| async move {
        call.ctx.login = None;
        let pool = call.ctx.app.db.default_pool();
        // `require_context`
        let course = match find_course(&call, &course_id).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        // `require_config`
        let plugins = gdb::enabled_conference_plugins(pool).await?;
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        if feature_enabled(&call, ContextRef::Account(site_admin), "conference_selection_lti_placement").await? {
            return Err(Fallback("conference_selection_lti_placement enabled"));
        }
        if plugins.is_empty() {
            return super::before::conferences_not_configured(&call, &format!("/courses/{}", course.id)).await;
        }
        if plugins.iter().any(|p| p.name == "big_blue_button") {
            return Err(Fallback("conference recording_ready plugin JWT"));
        }
        // `get_conference`
        let id = local_id(&conf_id)?;
        let kind = canvas_db::media_services_rows::course_conference_type(pool, course.id, id).await?;
        if kind.as_deref() != Some("BigBlueButtonConference") {
            return Err(Fallback("recording_ready conference type or not found"));
        }
        let act = crate::rescue::Action {
            controller: "conferences",
            action: "recording_ready",
            path_params: &[("course_id", &course_id), ("conference_id", &conf_id)],
            format_json: true,
            context: Some(("Course", course.id)),
        };
        let raised = crate::rescue::Raised { class: "NoMethodError", message: "undefined method '[]' for nil" };
        crate::rescue::api_error(&call, &facts, &act, &raised).await
    })
    .await
}

/// A decoded merged `Plannable::Bookmarker` page token: `["courses"|"groups", [created_at, id]]`.
fn conference_bookmark(v: &Value) -> Result<(NaiveDateTime, i64), Fallback> {
    let leaf = v
        .as_array()
        .filter(|a| a.len() == 2 && matches!(a[0].as_str(), Some("courses" | "groups")))
        .and_then(|a| a[1].as_array())
        .filter(|l| l.len() == 2)
        .ok_or(Fallback("conferences#for_user bookmarked page param"))?;
    let t = leaf[0]
        .as_str()
        .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").ok())
        .ok_or(Fallback("conferences#for_user bookmarked page param"))?;
    let id = leaf[1].as_i64().ok_or(Fallback("conferences#for_user bookmarked page param"))?;
    Ok((t, id))
}

/// `Api.paginate` `Link` for a bookmarked collection: current, next, first, and last
/// (the current page) when there is no next.
fn bookmarked_link(base: &str, params: &api::Params, current: &str, next: Option<&str>, per_page: usize) -> String {
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    let prefix = if query.is_empty() { format!("{base}?") } else { format!("{base}?{query}&") };
    let mut parts = vec![format!("<{prefix}page={current}&per_page={per_page}>; rel=\"current\"")];
    if let Some(n) = next {
        parts.push(format!("<{prefix}page={n}&per_page={per_page}>; rel=\"next\""));
    }
    parts.push(format!("<{prefix}page=first&per_page={per_page}>; rel=\"first\""));
    if next.is_none() {
        parts.push(format!("<{prefix}page={current}&per_page={per_page}>; rel=\"last\""));
    }
    parts.join(",")
}

/// `Api::V1::Conferences#api_conference_json` for conferences that calendar
/// events point at (`has_calendar_event` is 1), keyed by id. A conference
/// whose plugin is disabled is left out; one whose JSON would ask its plugin's
/// service (BigBlueButton recordings) or LTI placement settings goes to Rails.
pub(crate) async fn calendar_event_conferences_json(
    call: &Call,
    ids: &[i64],
) -> Result<HashMap<i64, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let rows = canvas_db::calendar_rows::web_conferences_by_ids(pool, ids).await?;
    if rows.iter().any(|c| {
        c.conference_type.as_deref() == Some("BigBlueButton")
            && c.conference_key.is_some()
            && super::collab_conf_html::yaml_get_bool_pub(c.settings.as_deref(), "record")
    }) {
        return Err(Fallback("BigBlueButton preload_recordings"));
    }
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    if feature_enabled(call, ContextRef::Account(site_admin), "conference_selection_lti_placement").await? {
        return Err(Fallback("conference_selection_lti_placement enabled"));
    }
    let mut enabled = Vec::new();
    for c in rows {
        // web_conference_plugin_enabled?: `PluginSetting.find_by_name(type.underscore)&.disabled` is falsy
        let plugin = match c.conference_type.as_deref() {
            Some("BigBlueButton") => "big_blue_button",
            Some("Wimba") => "wimba",
            _ => return Err(Fallback("calendar event conference type")),
        };
        if canvas_db::calendar_rows::plugin_setting_disabled(pool, plugin).await? != Some(true) {
            enabled.push(c);
        }
    }
    let rendered = render_conferences_json(call, &enabled, false).await?;
    Ok(enabled
        .iter()
        .zip(rendered)
        .map(|(c, mut v)| {
            v["has_calendar_event"] = json!(1);
            (c.id, v)
        })
        .collect())
}

/// `reject_student_view_student` for the JSON actions: the 401 JSON.
async fn reject_student_view(call: &Call) -> Result<Option<Response>, Fallback> {
    if let Some(me) = viewer_id(call)
        && gdb::user_has_student_view_enrollment(call.ctx.app.db.default_pool(), me).await?
    {
        return Ok(Some(unauthorized(call)));
    }
    Ok(None)
}
