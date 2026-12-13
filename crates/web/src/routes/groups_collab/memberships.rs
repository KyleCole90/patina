//! `GroupMembershipsController` handlers (`app/controllers/group_memberships_controller.rb`).

use std::collections::HashSet;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::groups_collab_store::{self as gdb, GroupMembershipRow, GroupRow};
use canvas_policy::enrollment_facts::{GroupMembership as PolicyGm, GroupScope};
use canvas_policy::ids::UserId;
use serde_json::{Value, json};

use super::{
    Outcome, api_prologue, find_group, generate_uuid, local_id, paginate_slice, params_array,
    random_u64, render_memberships_json, strip_ext, viewer_id,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{Perm, accept_language, unauthorized};

const ALLOWED_STATES: &[&str] = &["accepted", "invited", "requested"];

pub async fn index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, group_id, lang)).await
}

async fn index_action(call: Call, raw_group: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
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
    let allowed = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, me.map(UserId), "read_roster"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let filter_states = params_array(&call, "filter_states");
    let states: Vec<&str> = if filter_states.is_empty() {
        ALLOWED_STATES.to_vec()
    } else {
        ALLOWED_STATES
            .iter()
            .copied()
            .filter(|s| filter_states.iter().any(|f| f == s))
            .collect()
    };

    let pool = call.ctx.app.db.default_pool();
    let list = gdb::list_group_memberships(pool, group.id, &states).await?;
    let base_path = format!("/api/v1/groups/{}/memberships", group.id);
    let (page_list, link) = paginate_slice(&call, &base_path, &list)?;
    let rendered = render_memberships_json(&call, &group, page_list, &[], false).await?;
    let arr = rendered.into_iter().map(Value::Object).collect();
    Ok(api::with_link(call.json(Value::Array(arr)), &link))
}

#[derive(Clone, Copy)]
enum MembershipLookup {
    ById,
    ByUser,
}

async fn resolve_membership(
    call: &Call,
    group: &GroupRow,
    lookup: MembershipLookup,
    raw_id: &str,
) -> Result<Result<GroupMembershipRow, Response>, Fallback> {
    let (raw_id, _) = strip_ext(raw_id);
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(call).expect("require_user");

    let mem = if raw_id == "self" {
        gdb::find_group_membership_by_user(pool, group.id, me).await?
    } else {
        match lookup {
            MembershipLookup::ById => {
                let id = local_id(raw_id)?;
                gdb::find_group_membership(pool, group.id, id).await?
            }
            MembershipLookup::ByUser => {
                let uid = resolve_user_id(call, raw_id).await?;
                match uid {
                    Ok(id) => gdb::find_group_membership_by_user(pool, group.id, id).await?,
                    Err(res) => return Ok(Err(res)),
                }
            }
        }
    };
    match mem {
        Some(m) => Ok(Ok(m)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}

async fn resolve_user_id(call: &Call, raw: &str) -> Result<Result<i64, Response>, Fallback> {
    let (raw, _) = strip_ext(raw);
    let pool = call.ctx.app.db.default_pool();
    let id = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, viewer_id(call), raw).await?;
    if let Some(id) = id && gdb::user_exists(pool, id).await? {
        return Ok(Ok(id));
    }
    Ok(Err(call.error(ApiError::NotFound)))
}

pub async fn show_by_membership(
    State(app): State<AppState>,
    Path((group_id, membership_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        show_action(call, group_id, MembershipLookup::ById, membership_id, lang)
    })
    .await
}

pub async fn show_by_user(
    State(app): State<AppState>,
    Path((group_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        show_action(call, group_id, MembershipLookup::ByUser, user_id, lang)
    })
    .await
}

async fn show_action(
    call: Call,
    raw_group: String,
    lookup: MembershipLookup,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let mem = match resolve_membership(&call, &group, lookup, &raw_id).await? {
        Ok(m) => m,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        groups: vec![group.id],
        group_memberships: vec![mem.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .group_facts
                .group_memberships
                .get(&mem.id)
                .is_some_and(|gm| p.grants(gm, me.map(UserId), "read"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let mut rendered = render_memberships_json(&call, &group, &[mem], &[], false).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

pub async fn create(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, group_id, lang)).await
}

async fn create_action(call: Call, raw_group: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };

    if call.params.has("members") || call.params.has("all_in_group_course") {
        return create_diff_tag_memberships(call, group).await;
    }

    // `api_find(User, nil)` raises `RecordNotFound`
    let raw_uid = call.params.get("user_id").ok_or(Fallback::NOT_FOUND)?;
    let target_uid = match resolve_user_id(&call, raw_uid).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };

    let me = viewer_id(&call).expect("require_user");

    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_uid)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let temp = PolicyGm {
                id: 0,
                group: group.id,
                user: UserId(target_uid),
                workflow_state: "accepted".to_string(),
                moderator: false,
            };
            p.grants(&temp, Some(UserId(me)), "create")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let (membership, just_created) = match add_user(&call, &group, target_uid, None, false, true).await? {
        Ok(m) => m,
        Err(res) => return Ok(res),
    };

    let includes = vec!["just_created".to_string()];
    let mut rendered =
        render_memberships_json(&call, &group, &[membership], &includes, just_created).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

async fn create_diff_tag_memberships(call: Call, group: GroupRow) -> Outcome {
    if group.context_type == "Account" || !group.non_collaborative {
        return Ok(head(StatusCode::BAD_REQUEST));
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let user_ids: Vec<i64> = if call.params.get("all_in_group_course").is_some_and(|s| !s.is_empty())
        && call.params.boolean("all_in_group_course")
    {
        let mut ids = gdb::course_student_enrollment_user_ids(pool, group.context_id).await?;
        let excl: HashSet<i64> = params_array(&call, "exclude_user_ids")
            .iter()
            .map(|s| api::paginate::ruby_to_i(s))
            .collect();
        if !excl.is_empty() {
            ids.retain(|id| !excl.contains(id));
        }
        ids
    } else {
        params_array(&call, "members")
            .iter()
            .map(|s| api::paginate::ruby_to_i(s))
            .collect()
    };

    if user_ids.is_empty() {
        return Ok(head(StatusCode::BAD_REQUEST));
    }

    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let temp = PolicyGm {
                id: 0,
                group: group.id,
                user: UserId(me),
                workflow_state: "accepted".to_string(),
                moderator: false,
            };
            p.grants(&temp, Some(UserId(me)), "create")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // Bulk upserts skip `update_cached_due_dates`, so Rails recomputes the
    // added users for the tag's override assignments itself, under
    // `with_executing_user(@current_user)`.
    let override_assignments = gdb::active_group_override_assignment_ids(pool, group.id).await?;
    let zone = if override_assignments.is_empty() { None } else { Some(crate::time_parse::request_zone(&call.ctx).await?) };

    let active_set: HashSet<i64> =
        gdb::course_all_current_enrolled_user_ids(pool, group.context_id, &user_ids)
            .await?
            .into_iter()
            .collect();
    let mut active_unique = Vec::new();
    let mut seen_active = HashSet::new();
    let mut invalid_user_ids = Vec::new();
    for uid in &user_ids {
        if active_set.contains(uid) {
            if seen_active.insert(*uid) {
                active_unique.push((*uid, generate_uuid()));
            }
        } else {
            invalid_user_ids.push(*uid);
        }
    }

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let added = gdb::bulk_upsert_diff_tag_memberships(
        &mut tx,
        group.id,
        group.root_account_id,
        &active_unique,
        now,
    )
    .await?;
    tx.commit().await?;
    if let (Some(zone), false) = (&zone, added.is_empty()) {
        let run = canvas_db::groups_slm::MembershipSlm {
            course_id: group.context_id,
            root_account_id: group.root_account_id,
            assignment_ids: &override_assignments,
            user_ids: &added,
            process_cache: false,
            executing_user: Some(me),
        };
        let iso8601 = |t: chrono::NaiveDateTime| crate::page::env_helpers::iso8601_in(zone, t);
        canvas_db::groups_slm::recompute(pool, &run, &iso8601, now).await.map_err(Fallback::after_write)?;
    }

    if !invalid_user_ids.is_empty() {
        Ok(call.json(json!({
            "message": "Partial failure encountered",
            "invalid_user_ids": invalid_user_ids,
            "membership_errors": []
        })))
    } else {
        Ok(head(StatusCode::OK))
    }
}

/// `head` in an API request carries the json format's content type.
fn head(status: StatusCode) -> Response {
    (status, [(axum::http::header::CONTENT_TYPE, "application/json")]).into_response()
}

pub async fn update_by_membership(
    State(app): State<AppState>,
    Path((group_id, membership_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(call, group_id, MembershipLookup::ById, membership_id, lang)
    })
    .await
}

pub async fn update_by_user(
    State(app): State<AppState>,
    Path((group_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        update_action(call, group_id, MembershipLookup::ByUser, user_id, lang)
    })
    .await
}

async fn update_action(
    call: Call,
    raw_group: String,
    lookup: MembershipLookup,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let mem = match resolve_membership(&call, &group, lookup, &raw_id).await? {
        Ok(m) => m,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call).expect("require_user");
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        group_memberships: vec![mem.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .group_facts
                .group_memberships
                .get(&mem.id)
                .is_some_and(|gm| p.grants(gm, Some(UserId(me)), "update"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let new_state = if call.params.get("workflow_state") == Some("accepted") {
        "accepted"
    } else {
        mem.workflow_state.as_str()
    };
    let new_mod = if call.params.has("moderator") {
        Some(call.params.boolean("moderator"))
    } else {
        mem.moderator
    };

    let pool = call.ctx.app.db.default_pool();
    let state_changes = new_state != mem.workflow_state;
    let due_date_assignments = if state_changes && group.context_type == "Course" {
        due_date_assignments(pool, &group).await?
    } else {
        Vec::new()
    };

    let now = call.ctx.clock.now_naive();
    let user_id = mem.user_id;
    let mut tx = pool.begin().await?;
    // `update` with no changed attribute leaves updated_at; after_save still touches the group
    let updated = if state_changes || new_mod != mem.moderator {
        gdb::update_group_membership(&mut tx, mem.id, new_state, new_mod, now).await?
    } else {
        mem
    };
    gdb::touch_groups(&mut tx, &[group.id], now).await?;
    tx.commit().await?;
    if state_changes {
        update_cached_due_dates(pool, &group, &due_date_assignments, user_id, Some(&call.ctx), now).await?;
    }

    let mut rendered = render_memberships_json(&call, &group, &[updated], &[], false).await?;
    Ok(call.json(Value::Object(rendered.pop().unwrap())))
}

pub async fn destroy_by_membership(
    State(app): State<AppState>,
    Path((group_id, membership_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(call, group_id, MembershipLookup::ById, membership_id, lang)
    })
    .await
}

pub async fn destroy_by_user(
    State(app): State<AppState>,
    Path((group_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(call, group_id, MembershipLookup::ByUser, user_id, lang)
    })
    .await
}

pub async fn method_override_by_membership(
    State(app): State<AppState>,
    Path((group_id, membership_id)): Path<(String, String)>,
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
            Some("put") | Some("patch") => {
                update_action(call, group_id, MembershipLookup::ById, membership_id, lang).await
            }
            Some("delete") => {
                destroy_action(call, group_id, MembershipLookup::ById, membership_id, lang).await
            }
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

pub async fn method_override_by_user(
    State(app): State<AppState>,
    Path((group_id, user_id)): Path<(String, String)>,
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
            Some("put") | Some("patch") => {
                update_action(call, group_id, MembershipLookup::ByUser, user_id, lang).await
            }
            Some("delete") => {
                destroy_action(call, group_id, MembershipLookup::ByUser, user_id, lang).await
            }
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

async fn destroy_action(
    call: Call,
    raw_group: String,
    lookup: MembershipLookup,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let mem = match resolve_membership(&call, &group, lookup, &raw_id).await? {
        Ok(m) => m,
        Err(res) => return Ok(res),
    };
    let me = viewer_id(&call).expect("require_user");
    let scope = GroupScope {
        users: vec![UserId(me), UserId(mem.user_id)],
        groups: vec![group.id],
        group_memberships: vec![mem.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .group_facts
                .group_memberships
                .get(&mem.id)
                .is_some_and(|gm| p.grants(gm, Some(UserId(me)), "delete"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    remove_membership(pool, &group, &mem, call.ctx.clock.now_naive()).await?;
    Ok(call.json(json!({"ok": true})))
}

pub async fn destroy_bulk(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_bulk_action(call, group_id, lang)).await
}

async fn destroy_bulk_action(call: Call, raw_group: String, lang: Option<String>) -> Outcome {
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let group = match find_group(&call, &raw_group).await? {
        Ok(g) => g,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let user_ids: Vec<i64> = params_array(&call, "user_ids")
        .iter()
        .map(|s| api::paginate::ruby_to_i(s))
        .collect();
    let memberships = gdb::find_group_memberships_by_users(pool, group.id, &user_ids).await?;

    let due_date_assignments = if memberships.is_empty() { Vec::new() } else { due_date_assignments(pool, &group).await? };

    let mut scope_users = vec![UserId(me)];
    scope_users.extend(memberships.iter().map(|m| UserId(m.user_id)));
    let scope = GroupScope {
        users: scope_users,
        groups: vec![group.id],
        group_memberships: memberships.iter().map(|m| m.id).collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let mut deleted_user_ids = Vec::new();
    let mut unauthorized_user_ids = Vec::new();
    let mut to_delete = Vec::new();

    for m in &memberships {
        let can_del = perm
            .ask(|p| {
                p.facts
                    .group_facts
                    .group_memberships
                    .get(&m.id)
                    .is_some_and(|gm| p.grants(gm, Some(UserId(me)), "delete"))
            })
            .await?;
        if can_del {
            deleted_user_ids.push(m.user_id);
            to_delete.push(m);
        } else {
            unauthorized_user_ids.push(m.user_id);
        }
    }

    if !to_delete.is_empty() {
        let cat = match group.group_category_id {
            Some(cid) => gdb::find_active_group_category(pool, cid).await?,
            None => None,
        };
        let now = call.ctx.clock.now_naive();
        let mut tx = pool.begin().await?;
        for m in to_delete {
            let _ = gdb::update_group_membership(&mut tx, m.id, "deleted", m.moderator, now).await?;
        }
        gdb::touch_groups(&mut tx, &[group.id], now).await?;
        gdb::sync_group_leadership(
            &mut tx,
            group.id,
            cat.as_ref().and_then(|c| c.auto_leader.as_deref()),
            random_u64(),
            now,
        )
        .await?;
        tx.commit().await?;
        for uid in &deleted_user_ids {
            update_cached_due_dates(pool, &group, &due_date_assignments, *uid, None, now).await?;
        }
    }

    Ok(call.json(json!({
        "message": "Bulk delete completed",
        "deleted_user_ids": deleted_user_ids,
        "unauthorized_user_ids": unauthorized_user_ids
    })))
}

/// `GroupMembership#destroy` (soft delete) and its callbacks: group touch,
/// leadership sync and due dates. What it doesn't port refuses before any write.
pub(crate) async fn remove_membership(
    pool: &canvas_db::PgPool,
    group: &GroupRow,
    mem: &GroupMembershipRow,
    now: chrono::NaiveDateTime,
) -> Result<GroupMembershipRow, Fallback> {
    let due_date_assignments = due_date_assignments(pool, group).await?;
    let cat = match group.group_category_id {
        Some(cid) => gdb::find_active_group_category(pool, cid).await?,
        None => None,
    };
    let mut tx = pool.begin().await?;
    let deleted = gdb::update_group_membership(&mut tx, mem.id, "deleted", mem.moderator, now).await?;
    gdb::touch_groups(&mut tx, &[group.id], now).await?;
    gdb::sync_group_leadership(
        &mut tx,
        group.id,
        cat.as_ref().and_then(|c| c.auto_leader.as_deref()),
        random_u64(),
        now,
    )
    .await?;
    tx.commit().await?;
    if mem.workflow_state != "deleted" {
        update_cached_due_dates(pool, group, &due_date_assignments, mem.user_id, None, now).await?;
    }
    Ok(deleted)
}

/// `GroupMembership#update_cached_due_dates` after its `workflow_state`
/// changed: the recompute, then `User.touch_and_clear_cache_keys([user])`.
/// `executing` is the request under `with_executing_user(@current_user)`:
/// its user audits due date changes, written in its `Time.zone`.
pub(crate) async fn update_cached_due_dates(
    pool: &canvas_db::PgPool,
    group: &GroupRow,
    assignments: &[i64],
    user_id: i64,
    executing: Option<&crate::ctx::Ctx>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if group.group_category_id.is_none() || group.context_type != "Course" {
        return Ok(());
    }
    let executing_user = executing.and_then(|c| c.login.as_ref()).map(|l| l.user.id);
    let zone = match executing {
        Some(ctx) if executing_user.is_some() && !assignments.is_empty() => {
            Some(crate::time_parse::request_zone(ctx).await.map_err(Fallback::after_write)?)
        }
        _ => None,
    };
    let iso8601 = |t: chrono::NaiveDateTime| match &zone {
        Some(zone) => crate::page::env_helpers::iso8601_in(zone, t),
        None => t.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    };
    let run = canvas_db::groups_slm::MembershipSlm {
        course_id: group.context_id,
        root_account_id: group.root_account_id,
        assignment_ids: assignments,
        user_ids: &[user_id],
        process_cache: true,
        executing_user,
    };
    canvas_db::groups_slm::recompute(pool, &run, &iso8601, now).await.map_err(Fallback::after_write)?;
    if group.non_collaborative {
        // `process_cache_for_{wiki_pages,discussion_topics,quizzes,context_modules}`
        let targets = gdb::diff_tag_override_targets(pool, group.id).await?;
        gdb::touch_diff_tag_override_targets(pool, &targets, now).await?;
    }
    canvas_db::users_rows::touch_user(pool, user_id, now).await?;
    Ok(())
}

/// `GroupMembership#update_cached_due_dates` for a course group: the
/// assignments it recomputes (empty when it does nothing).
pub(crate) async fn due_date_assignments(pool: &canvas_db::PgPool, group: &gdb::GroupRow) -> Result<Vec<i64>, Fallback> {
    let Some(cat_id) = group.group_category_id.filter(|_| group.context_type == "Course") else {
        return Ok(Vec::new());
    };
    // a differentiation tag recomputes its overrides' assignments
    Ok(if group.non_collaborative {
        gdb::diff_tag_override_targets(pool, group.id).await?.assignments
    } else {
        canvas_db::gradebook_rows::group_category_due_date_assignments(pool, group.context_id, cat_id).await?
    })
}

/// `Group#add_user(user, new_record_state)` and the membership's callbacks
/// (`auto_join`, mutual exclusion, leadership, touches, due dates). `forced_state`
/// is the new record state; `None` derives it from the join level. Returns the
/// membership and whether it was created.
pub(crate) async fn add_user(
    call: &Call,
    group: &GroupRow,
    target_uid: i64,
    forced_state: Option<&'static str>,
    // `groups#create`'s invitees: the new `@group.participating_users` was
    // loaded empty and stays stale, so `full?` never holds
    new_group: bool,
    // under `SubmissionLifecycleManager.with_executing_user(@current_user)`
    executing_user: bool,
) -> Result<Result<(GroupMembershipRow, bool), Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let due_date_assignments = due_date_assignments(pool, &group).await?;
    let executing = executing_user.then_some(&call.ctx);

    let cat = match group.group_category_id {
        Some(cid) => gdb::find_active_group_category(pool, cid).await?,
        None => None,
    };
    let is_communities = cat.as_ref().is_some_and(|c| c.role.as_deref() == Some("communities"));
    let is_student_organized =
        cat.as_ref().is_some_and(|c| c.role.as_deref() == Some("student_organized"));
    let allows_multiple = is_communities || is_student_organized;

    // `Group#add_user`
    let raw_state = forced_state.unwrap_or(match group.join_level.as_deref() {
        Some("invitation_only") => "invited",
        Some("parent_context_request") => "requested",
        Some("parent_context_auto_join") => "accepted",
        _ => "accepted",
    });
    // `GroupMembership#auto_join`: non-communities auto-accept requested/invited
    let effective_state = if !is_communities && matches!(raw_state, "requested" | "invited") {
        "accepted"
    } else {
        raw_state
    };

    let now = call.ctx.clock.now_naive();
    let existing = gdb::find_group_membership_by_user(pool, group.id, target_uid).await?;
    let state_changes = existing
        .as_ref()
        .is_none_or(|m| m.workflow_state != "accepted" && effective_state != m.workflow_state);
    let mut mem_notifs = Vec::new();
    if let Some(m) = &existing {
        if m.workflow_state == "requested" && effective_state == "accepted" {
            if let Some(b) = crate::notifications_w21::plan_group_membership(
                pool,
                group.id,
                group.name.as_deref().unwrap_or(""),
                &group.context_type,
                group.context_id,
                group.root_account_id,
                is_communities,
                target_uid,
                crate::notifications_w21::GroupMembershipNotice::AcceptedFromRequested,
                now,
            )
            .await?
            {
                mem_notifs.push(b);
            }
        }
    } else {
        let notice = if effective_state == "invited" {
            Some(crate::notifications_w21::GroupMembershipNotice::NewInvited)
        } else if effective_state == "accepted" {
            Some(crate::notifications_w21::GroupMembershipNotice::NewAccepted)
        } else {
            None
        };
        if let Some(k) = notice {
            if let Some(b) = crate::notifications_w21::plan_group_membership(
                pool,
                group.id,
                group.name.as_deref().unwrap_or(""),
                &group.context_type,
                group.context_id,
                group.root_account_id,
                is_communities,
                target_uid,
                k,
                now,
            )
            .await?
            {
                mem_notifs.push(b);
            }
        }
        if is_student_organized && group.context_type == "Course" {
            let existing_cnt = canvas_db::notify_w21_rows::group_membership_count(pool, group.id).await?;
            if existing_cnt == 0 {
                if let Some(b) = crate::notifications_w21::plan_group_membership(
                    pool,
                    group.id,
                    group.name.as_deref().unwrap_or(""),
                    &group.context_type,
                    group.context_id,
                    group.root_account_id,
                    is_communities,
                    target_uid,
                    crate::notifications_w21::GroupMembershipNotice::NewStudentOrganized,
                    now,
                )
                .await?
                {
                    mem_notifs.push(b);
                }
            }
        }
    }
    let (membership, just_created) = if let Some(m) = existing {
        if m.workflow_state != "accepted" && effective_state != m.workflow_state {
            let mut tx = pool.begin().await?;
            let updated =
                gdb::update_group_membership(&mut tx, m.id, effective_state, m.moderator, now)
                    .await?;
            gdb::touch_groups(&mut tx, &[group.id], now).await?;
            tx.commit().await?;
            (updated, false)
        } else {
            (m, false)
        }
    } else {
        // write-safety-reset: the update is in the other branch
        // Check `restricted_self_signup` homogeneity validation
        // (`verify_section_homogeneity_if_necessary` aborts the validation, so
        // the group limit below isn't checked)
        if cat.as_ref().is_some_and(|c| c.self_signup.as_deref() == Some("restricted")) {
            let ok = group.context_type == "Course"
                && gdb::group_has_common_section_with_user(pool, group.id, group.context_id, target_uid).await?;
            if !ok {
                let student = canvas_db::users::profile(pool, target_uid).await?.and_then(|u| u.name).unwrap_or_default();
                let msg = format!(
                    "{student} does not share a section with the other members of {}.",
                    group.name.as_deref().unwrap_or("")
                );
                return Ok(Err(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({"user_id": [{"type": msg, "message": msg}]}),
                ))));
            }
        }
        // Check `group.full?`
        if !is_student_organized && !new_group {
            let limit = group.max_membership.or_else(|| cat.as_ref().and_then(|c| c.group_limit));
            if let Some(lim) = limit {
                let cnt = gdb::group_members_counts(pool, &[group.id])
                    .await?
                    .into_iter()
                    .next()
                    .map(|(_, c)| c)
                    .unwrap_or(0);
                if cnt >= i64::from(lim) {
                    return Ok(Err(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({"group_id": [{"type": "The group is full.", "message": "The group is full."}]}),
                    ))));
                }
            }
        }

        let uuid = generate_uuid();
        let mut tx = pool.begin().await?;
        let created = gdb::insert_group_membership(
            &mut tx,
            group.id,
            target_uid,
            effective_state,
            false,
            group.root_account_id,
            &uuid,
            now,
        )
        .await?;

        // `ensure_mutually_exclusive_membership`
        let mut touched = vec![group.id];
        if !allows_multiple {
            if let Some(cat_id) = group.group_category_id {
                let peer_ids =
                    gdb::delete_peer_group_memberships(&mut tx, group.id, cat_id, target_uid, now)
                        .await?;
                for pid in peer_ids {
                    gdb::sync_group_leadership(
                        &mut tx,
                        pid,
                        cat.as_ref().and_then(|c| c.auto_leader.as_deref()),
                        random_u64(),
                        now,
                    )
                    .await?;
                    touched.push(pid);
                }
            }
        }

        gdb::touch_groups(&mut tx, &touched, now).await?;
        gdb::sync_group_leadership(
            &mut tx,
            group.id,
            cat.as_ref().and_then(|c| c.auto_leader.as_deref()),
            random_u64(),
            now,
        )
        .await?;
        tx.commit().await?;
        (created, true)
    };

    for b in mem_notifs {
        b.send(pool, &call.ctx, membership.id, now).await?;
    }

    if state_changes {
        update_cached_due_dates(pool, &group, &due_date_assignments, target_uid, executing, now).await?;
    }

    Ok(Ok((membership, just_created)))
}
