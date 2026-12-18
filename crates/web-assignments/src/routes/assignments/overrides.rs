//! `AssignmentOverridesController`:
//! `index`, `show`, `group_alias`, `section_alias`, `create`, `update`,
//! `destroy`, `batch_retrieve`, `batch_create`, `batch_update`.

pub use canvas_web_core::routes::assignments::overrides::*;
use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::ProjectionError;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized, view,
};
use super::{CwPerm, encryption_key, jwt_encryption_key, parse_id, strip_json};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub async fn index(
    State(app): State<AppState>,
    Path((course, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, course, asg, lang)).await
}

pub async fn show(
    State(app): State<AppState>,
    Path((course, asg, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, course, asg, id, lang)).await
}

pub async fn group_alias(
    State(app): State<AppState>,
    Path((group, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| group_alias_action(call, group, asg, lang)).await
}

pub async fn section_alias(
    State(app): State<AppState>,
    Path((section, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| section_alias_action(call, section, asg, lang)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path((course, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, course, asg, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path((course, asg, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, course, asg, id, lang)).await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course, asg, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_action(call, course, asg, id, lang)).await
}

pub async fn method_override(
    State(app): State<AppState>,
    Path((course, asg, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let hdr_method = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    let is_form = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded")
                || ct.starts_with("multipart/form-data")
        });
    api::serve_json(app, req, move |call| async move {
        let method = if is_form {
            call.params
                .get("_method")
                .map(str::to_ascii_lowercase)
                .or(hdr_method)
        } else {
            hdr_method
        };
        match method.as_deref() {
            Some("put" | "patch") => update_action(call, course, asg, id, lang).await,
            Some("delete") => destroy_action(call, course, asg, id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

pub async fn batch_retrieve(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| batch_retrieve_action(call, course, lang)).await
}

pub async fn batch_create(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| batch_edit_action(call, course, false, lang)).await
}

pub async fn batch_update(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| batch_edit_action(call, course, true, lang)).await
}

/// Filter `all_assignment_overrides` for a user matching `AssignmentOverrideApplicator.overrides_for_assignment_and_user`.
fn visible_overrides_for_user<'a>(
    av: &AssignmentView<'a>,
    course_id: i64,
    asg_id: i64,
    user_id: i64,
) -> Result<Vec<&'a adb::AssignmentOverride>, ProjectionError> {
    let a = av
        .rows
        .assignments
        .get(&asg_id)
        .ok_or(ProjectionError::Missing("assignment not loaded"))?;
    let c = &av.view.p.facts.courses[&CourseId(course_id)];
    let cw = &av.view.p.facts.coursework;
    let uid = UserId(user_id);

    let all_ovs: Vec<&adb::AssignmentOverride> = av
        .rows
        .overrides
        .iter()
        .filter(|o| o.assignment_id == Some(asg_id) && o.workflow_state == "active")
        .collect();
    if all_ovs.is_empty() {
        return Ok(vec![]);
    }

    let user_enrs: Vec<_> = cw
        .cw_enrollments
        .iter()
        .filter(|e| e.course_id == CourseId(course_id) && e.user_id == uid)
        .collect();
    let has_been_admin = user_enrs.iter().any(|e| {
        matches!(
            e.kind,
            canvas_policy::facts::EnrollmentType::Teacher
                | canvas_policy::facts::EnrollmentType::Ta
                | canvas_policy::facts::EnrollmentType::Designer
        )
    });
    let has_no_enrs = user_enrs
        .iter()
        .all(|e| matches!(e.workflow_state.as_str(), "deleted" | "rejected"));
    let read_as_admin = av.view.p.grants(c, Some(uid), "read_as_admin");

    if (has_been_admin || has_no_enrs) && read_as_admin {
        let visible_users = visible_user_ids_for(av, course_id, user_id);
        let cond_release = av
            .view
            .p
            .feature_enabled(AccountId(c.account.0), "conditional_release");
        let mut non_adhoc = Vec::new();
        let mut adhoc = Vec::new();
        for o in all_ovs {
            if o.set_type.as_deref() == Some("Noop") && !cond_release {
                continue;
            }
            if o.set_type.as_deref() == Some("ADHOC") {
                let sids = av.rows.override_students.get(&o.id);
                if sids.is_some_and(|list| list.iter().any(|id| visible_users.contains(id))) {
                    adhoc.push(o);
                }
            } else {
                non_adhoc.push(o);
            }
        }
        non_adhoc.extend(adhoc);
        return Ok(non_adhoc);
    }

    // Non-admin user: check observer fallback first.
    let is_observer = user_enrs.iter().any(|e| {
        e.kind == canvas_policy::facts::EnrollmentType::Observer
            && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
            && e.associated_user_id.is_some()
    });
    if is_observer {
        return Ok(av.overrides_for_user(a, user_id, &all_ovs));
    }

    let mut out: Vec<&adb::AssignmentOverride> = Vec::new();
    // 1. ADHOC
    for o in &all_ovs {
        if o.set_type.as_deref() == Some("ADHOC")
            && av
                .rows
                .override_students
                .get(&o.id)
                .is_some_and(|s| s.contains(&user_id))
        {
            out.push(*o);
            break;
        }
    }
    // 2. Group (collaborative)
    if let Some(gc_id) = a.group_category_id {
        let user_groups: HashSet<i64> = cw
            .group_memberships
            .iter()
            .filter(|gm| gm.user_id == uid)
            .filter_map(|gm| {
                let g = cw.groups.get(&gm.group_id)?;
                if !g.deleted() && g.group_category_id == Some(gc_id) {
                    Some(g.id)
                } else {
                    None
                }
            })
            .collect();
        for o in &all_ovs {
            if o.set_type.as_deref() == Some("Group") && o.set_id.is_some_and(|gid| user_groups.contains(&gid)) {
                out.push(*o);
            }
        }
    }
    // 3. Section
    let my_sections: HashSet<i64> = user_enrs
        .iter()
        .filter(|e| e.workflow_state != "deleted")
        .map(|e| e.course_section_id)
        .collect();
    for o in &all_ovs {
        if o.set_type.as_deref() == Some("CourseSection")
            && o.set_id.is_some_and(|sid| my_sections.contains(&sid))
        {
            out.push(*o);
        }
    }
    // 4. Course
    let has_active_enr = user_enrs.iter().any(|e| e.workflow_state == "active");
    if has_active_enr {
        for o in &all_ovs {
            if o.set_type.as_deref() == Some("Course") && o.set_id == Some(course_id) {
                out.push(*o);
            }
        }
    }
    Ok(out)
}

/// Visible user IDs for `Course#enrollments_visible_to(user)` (same logic as `assignment_override_json`).
pub(super) fn visible_user_ids_for(av: &AssignmentView<'_>, course_id: i64, user_id: i64) -> HashSet<i64> {
    let cw = &av.view.p.facts.coursework;
    let viewer_enrs: Vec<_> = cw
        .cw_enrollments
        .iter()
        .filter(|e| {
            e.course_id == CourseId(course_id)
                && e.user_id == UserId(user_id)
                && !matches!(
                    e.workflow_state.as_str(),
                    "deleted" | "rejected" | "inactive" | "completed"
                )
        })
        .collect();
    let has_read_roster = av.view.course_can(course_id, "read_roster");
    let has_admin = [
        "read_as_admin",
        "view_all_grades",
        "manage_grades",
        "manage_students",
        "allow_course_admin_actions",
    ]
    .iter()
    .any(|r| av.view.course_can(course_id, r));
    let limited_sec = !viewer_enrs.is_empty()
        && viewer_enrs.iter().all(|e| e.limit_privileges_to_course_section);
    let current_enrs = cw.cw_enrollments.iter().filter(|e| {
        e.course_id == CourseId(course_id)
            && !matches!(
                e.workflow_state.as_str(),
                "deleted" | "rejected" | "inactive" | "completed"
            )
    });
    let is_limited_kind = |k: canvas_policy::facts::EnrollmentType| {
        matches!(
            k,
            canvas_policy::facts::EnrollmentType::Student
                | canvas_policy::facts::EnrollmentType::Teacher
                | canvas_policy::facts::EnrollmentType::Ta
                | canvas_policy::facts::EnrollmentType::StudentView
        )
    };
    if !has_read_roster && !has_admin {
        let mut allowed: HashSet<i64> = viewer_enrs
            .iter()
            .filter_map(|e| e.associated_user_id.map(|u| u.0))
            .collect();
        allowed.insert(user_id);
        current_enrs
            .filter(|e| allowed.contains(&e.user_id.0))
            .map(|e| e.user_id.0)
            .collect()
    } else if limited_sec {
        let my_secs: HashSet<_> = viewer_enrs.iter().map(|e| e.course_section_id).collect();
        current_enrs
            .filter(|e| my_secs.contains(&e.course_section_id) && (has_admin || is_limited_kind(e.kind)))
            .map(|e| e.user_id.0)
            .collect()
    } else if has_admin {
        current_enrs.map(|e| e.user_id.0).collect()
    } else {
        current_enrs
            .filter(|e| is_limited_kind(e.kind))
            .map(|e| e.user_id.0)
            .collect()
    }
}

async fn index_action(call: Call, raw_course: String, raw_asg: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    // `require_course` checks `authorized_action(@course, @current_user, :read)` BEFORE `require_assignment`.
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let can_read_course = perm0
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?;
    if !can_read_course {
        return Ok(unauthorized(&call));
    }

    if store::find_active_assignment_id(pool, course.id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let mut body = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let ovs = visible_overrides_for_user(&av, course.id, asg_id, me)?;
            let out = av.assignment_overrides_json(&ovs)?;
            Ok::<Vec<Value>, ProjectionError>(out)
        })
        .await??;

    for item in &mut body {
        preloaded_ids_on_override_shard(pool, item).await?;
    }

    Ok(call.json(Value::Array(body)))
}

/// `AssignmentOverrideApplicator.preload_student_ids_for_adhoc_overrides` plucks
/// `user_id` directly from the override's shard, returning IDs relative to `override.shard`.
async fn preloaded_ids_on_override_shard(pool: &canvas_db::PgPool, item: &mut Value) -> Result<(), canvas_db::Error> {
    if let Some(obj) = item.as_object_mut() {
        if let (Some(ov_id), Some(Value::Array(sids))) =
            (obj.get("id").and_then(Value::as_i64), obj.get_mut("student_ids"))
        {
            for sid in sids.iter_mut() {
                if let Some(uid) = sid.as_i64() {
                    *sid = Value::from(canvas_db::shards::relative_id_for_parent(pool, uid, ov_id).await?);
                }
            }
        }
    }
    Ok(())
}

async fn show_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let ov_id = parse_id(strip_json(&raw_id), "override_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let can_read_course = perm0
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?;
    if !can_read_course {
        return Ok(unauthorized(&call));
    }

    if store::find_active_assignment_id(pool, course.id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let found = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let ovs = visible_overrides_for_user(&av, course.id, asg_id, me)?;
            let Some(ov) = ovs.into_iter().find(|o| o.id == ov_id) else {
                return Ok(None);
            };
            Ok::<Option<Value>, ProjectionError>(Some(Value::Object(av.assignment_override_json(ov)?)))
        })
        .await??;

    match found {
        Some(mut v) => {
            preloaded_ids_on_override_shard(pool, &mut v).await?;
            Ok(call.json(v))
        }
        None => Ok(call.error(ApiError::NotFound)),
    }
}

async fn group_alias_action(
    call: Call,
    raw_group: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let group_id = parse_id(strip_json(&raw_group), "group_id")?;
    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    let Some(group) = store::find_active_group_for_course(pool, group_id, None).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let course_id = group.context_id;
    let course = match find_course(&call, &course_id.to_string()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course_id)],
        groups: vec![group_id],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_read_group, can_read_course) = perm0
        .ask(|p| {
            let g_ok = p
                .facts
                .group_facts
                .groups
                .get(&group_id)
                .is_some_and(|pg| p.grants(pg, Some(UserId(me)), "read"));
            let c_ok = p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(me)), "read");
            (g_ok, c_ok)
        })
        .await?;
    if !can_read_group {
        return Ok(call.error(ApiError::NotFound));
    }
    if !can_read_course {
        return Ok(unauthorized(&call));
    }

    if store::find_active_assignment_id(pool, course_id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let ov_id = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let ovs = visible_overrides_for_user(&av, course_id, asg_id, me)?;
            Ok::<Option<i64>, ProjectionError>(
                ovs.into_iter()
                    .find(|o| o.set_type.as_deref() == Some("Group") && o.set_id == Some(group_id))
                    .map(|o| o.id),
            )
        })
        .await??;

    let Some(oid) = ov_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let loc = format!(
        "{}/api/v1/courses/{course_id}/assignments/{asg_id}/overrides/{}",
        call.origin,
        canvas_core::id::GlobalId(oid).to_param()
    );
    Ok(crate::redirect::found(&loc))
}

async fn section_alias_action(
    call: Call,
    raw_sec: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let sec_id = parse_id(strip_json(&raw_sec), "course_section_id")?;
    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    let Some(sec) = store::find_active_section(pool, sec_id, None).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let course_id = sec.course_id;
    let course = match find_course(&call, &course_id.to_string()).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course_id)],
        course_sections: vec![sec_id],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_read_sec, can_read_course) = perm0
        .ask(|p| {
            let sec_ok = p
                .facts
                .group_facts
                .course_sections
                .get(&sec_id)
                .is_some_and(|ps| p.grants(ps, Some(UserId(me)), "read"));
            let c_ok = p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(me)), "read");
            (sec_ok, c_ok)
        })
        .await?;
    if !can_read_sec {
        return Ok(call.error(ApiError::NotFound));
    }
    if !can_read_course {
        return Ok(unauthorized(&call));
    }

    if store::find_active_assignment_id(pool, course_id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let ov_id = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let ovs = visible_overrides_for_user(&av, course_id, asg_id, me)?;
            Ok::<Option<i64>, ProjectionError>(
                ovs.into_iter()
                    .find(|o| o.set_type.as_deref() == Some("CourseSection") && o.set_id == Some(sec_id))
                    .map(|o| o.id),
            )
        })
        .await??;

    let Some(oid) = ov_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let loc = format!(
        "{}/api/v1/courses/{course_id}/assignments/{asg_id}/overrides/{}",
        call.origin,
        canvas_core::id::GlobalId(oid).to_param()
    );
    Ok(crate::redirect::found(&loc))
}

async fn batch_retrieve_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let can_read_course = perm0
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?;
    if !can_read_course {
        return Ok(unauthorized(&call));
    }

    let raw_param = call.params.value("assignment_overrides");
    let Some(items) = deserialize_overrides_param(raw_param) else {
        if raw_param.is_none() || matches!(raw_param, Some(Param::Null)) {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["no assignment_overrides values present"] }),
            ));
        }
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": ["must specify an array with entry format { id, assignment_id }"] }),
        ));
    };
    if items.is_empty() {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": ["no assignment_overrides values present"] }),
        ));
    }

    let mut reqs: Vec<(i64, i64)> = Vec::with_capacity(items.len());
    let mut asg_id_set: HashSet<i64> = HashSet::new();
    for item in &items {
        let Param::Hash(h) = item else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["must specify an array with entry format { id, assignment_id }"] }),
            ));
        };
        if !h.contains_key("assignment_id") || !h.contains_key("id") {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["must specify an array with entry format { id, assignment_id }"] }),
            ));
        }
        let aid = h.get("assignment_id").and_then(Param::text).unwrap_or("").parse::<i64>().unwrap_or(0);
        let oid = h.get("id").and_then(Param::text).unwrap_or("").parse::<i64>().unwrap_or(0);
        reqs.push((aid, oid));
        if aid > 0 {
            asg_id_set.insert(aid);
        }
    }

    let mut valid_asg_ids: Vec<i64> = Vec::new();
    for &aid in &asg_id_set {
        if store::find_active_assignment_id(pool, course.id, aid).await?.is_some() {
            valid_asg_ids.push(aid);
        }
    }

    if valid_asg_ids.is_empty() {
        let nulls = vec![Value::Null; reqs.len()];
        return Ok(call.json(Value::Array(nulls)));
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: valid_asg_ids.clone(),
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let mut visible_by_oid: HashMap<(i64, i64), Value> = HashMap::new();
            for &aid in &valid_asg_ids {
                let ovs = visible_overrides_for_user(&av, course.id, aid, me)?;
                for ov in ovs {
                    visible_by_oid.insert((aid, ov.id), Value::Object(av.assignment_override_json(ov)?));
                }
            }
            let out: Vec<Value> = reqs
                .iter()
                .map(|&(aid, oid)| visible_by_oid.get(&(aid, oid)).cloned().unwrap_or(Value::Null))
                .collect();
            Ok::<Vec<Value>, ProjectionError>(out)
        })
        .await??;
    let mut body = body;
    for item in &mut body {
        preloaded_ids_on_override_shard(pool, item).await?;
    }

    Ok(call.json(Value::Array(body)))
}

/// `Assignment.due_dates_equal?`: the same up to the minute.
fn due_dates_equal(a: Option<NaiveDateTime>, b: Option<NaiveDateTime>) -> bool {
    a.map(|d| d.and_utc().timestamp().div_euclid(60)) == b.map(|d| d.and_utc().timestamp().div_euclid(60))
}

/// `AssignmentOverride`'s broadcast policy when `notify_change?`:
/// `assignment_due_date_changed` to `applies_to_students`, each with the
/// assignment `overridden_for` them, and `assignment_due_date_override_changed`
/// to `applies_to_admins`. Planned before the save.
pub(super) struct OverrideBroadcast {
    students: Vec<i64>,
    to_students: Option<crate::notifications::AssignmentBroadcast>,
    to_admins: Option<crate::notifications::AssignmentBroadcast>,
}

/// `None` when no notification exists. `adhoc_students` is an ADHOC set after the save.
pub(super) async fn plan_override_broadcast(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    set_type: &str,
    set_id: Option<i64>,
    adhoc_students: &[i64],
    now: NaiveDateTime,
) -> Result<Option<OverrideBroadcast>, Fallback> {
    use canvas_db::assignment_slm as rcp;
    use crate::notifications::{AssignmentNote, plan_assignment_override};
    if !store::any_notifications_exist(pool).await? {
        return Ok(None);
    }
    let students = match (set_type, set_id) {
        ("ADHOC", _) => adhoc_students.to_vec(),
        ("CourseSection", Some(id)) => rcp::participating_student_ids(pool, course_id, Some(id)).await?,
        ("Course", _) => rcp::participating_student_ids(pool, course_id, None).await?,
        ("Group", Some(id)) => canvas_db::notify_store::group_participants_with_observers(pool, id, None).await?,
        _ => Vec::new(),
    };
    let admins = match (set_type, set_id) {
        ("CourseSection", Some(id)) => rcp::section_participating_admin_ids(pool, course_id, id).await?,
        _ => canvas_db::notify_store::course_participating_admin_ids(pool, course_id).await?,
    };
    let to_students =
        plan_assignment_override(pool, AssignmentNote::DueDateChanged, course_id, root_account_id, &students, now).await?;
    let to_admins =
        plan_assignment_override(pool, AssignmentNote::OverrideDueDateChanged, course_id, root_account_id, &admins, now).await?;
    Ok(Some(OverrideBroadcast { students, to_students, to_admins }))
}

/// The saved override a broadcast is about.
pub(super) struct SavedOverride<'a> {
    pub id: i64,
    pub title: &'a str,
    pub due_at: Option<NaiveDateTime>,
}

impl OverrideBroadcast {
    /// After the save; errors answer Rails' 500.
    pub(super) async fn send(
        self,
        call: &Call,
        course_id: i64,
        asg_id: i64,
        asg_title: &str,
        ov: &SavedOverride<'_>,
        deprioritize: bool,
        now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let base = crate::notifications::base_url(&call.ctx);
        let msg = crate::notifications::AssignmentMsg {
            course_id,
            assignment_id: asg_id,
            title: asg_title.to_string(),
            due_at: ov.due_at,
        };
        if let Some(b) = self.to_students {
            // `overridden_for(user).due_at`
            let due: HashMap<i64, Option<crate::time_parse::WideTime>> =
                canvas_db::modules_rows::effective_due_date_rows(pool, course_id, &[asg_id], &self.students, deprioritize)
                    .await
                    .map_err(Fallback::after_write)?
                    .into_iter()
                    .map(|r| (r.student_id, r.due_at))
                    .collect();
            b.with_due_by_user(due).from_override(ov.id).send(pool, &base, &msg, now).await.map_err(Fallback::after_write)?;
        }
        if let Some(b) = self.to_admins {
            b.for_override(ov.id, ov.title.to_string()).send(pool, &base, &msg, now).await.map_err(Fallback::after_write)?;
        }
        Ok(())
    }
}

fn override_may_notify(
    asg: &store::AssignmentWriteMeta,
    cmeta: &store::CourseWriteMeta,
    now: NaiveDateTime,
) -> bool {
    cmeta.workflow_state == "available"
        && asg.workflow_state == "published"
        && asg.created_at.is_some_and(|t| t < now - chrono::Duration::hours(3))
}

async fn serialize_one_override(call: &Call, course_id: i64, asg_id: i64, ov_id: i64) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let val = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let ov = rows
                .overrides
                .iter()
                .find(|o| o.id == ov_id)
                .ok_or(ProjectionError::Missing("created/updated override not reloaded"))?;
            Ok::<Value, ProjectionError>(Value::Object(av.assignment_override_json(ov)?))
        })
        .await??;
    Ok(val)
}

async fn create_action(call: Call, raw_course: String, raw_asg: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let tz = ZoneNow::of(&call.ctx).await?;
    let cmeta = store::course_write_meta(pool, course.id).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    if !perm0
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(asg) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    if !perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], Some(UserId(me)), "update"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let has_students = store::course_has_student_enrollments(pool, course.id).await?;
    let only_vis_slm = asg.only_visible_to_overrides && has_students;

    let parsed = match interpret_override_input(
        pool,
        course.id,
        asg.group_category_id,
        None,
        None,
        call.params.value("assignment_override"),
        &mut perm,
        me,
        &tz,
    )
    .await?
    {
        Ok(p) => p,
        Err(errs) => return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": errs }))),
    };

    // Collect model + uniqueness validation errors together before any write.
    let mut model_errs = validate_parsed_override_model_map(&parsed, true);
    if matches!(parsed.set_type.as_str(), "CourseSection" | "Group" | "Course") {
        if let Some(sid) = parsed.set_id {
            if store::active_override_exists_for_set(pool, asg_id, &parsed.set_type, sid, None).await? {
                model_errs.insert(
                    "set_id".into(),
                    json!([{ "attribute": "set_id", "message": "has already been taken", "type": "taken" }]),
                );
            }
        }
    }
    if let Some(ref sids) = parsed.student_ids {
        if store::active_override_student_conflict(pool, asg_id, sids, None).await? {
            model_errs.insert(
                "assignment_override_students".into(),
                json!([{ "attribute": "assignment_override_students", "message": "already belongs to an assignment override", "type": "taken" }]),
            );
        }
    }
    if !model_errs.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": model_errs })));
    }
    // a new override's `notify_change?` (its workflow_state changed)
    let broadcast = if override_may_notify(&asg, &cmeta, now) {
        let adhoc = parsed.student_ids.clone().unwrap_or_default();
        plan_override_broadcast(pool, course.id, course.root_account_id, &parsed.set_type, parsed.set_id, &adhoc, now).await?
    } else {
        None
    };
    let broadcast_deprioritize = if broadcast.is_some() {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };

    let relock_mods = super::relock::plan(&call, asg_id).await?;
    let due_subs_slm =
        parsed.due_at_overridden && store::assignment_has_any_submissions(pool, asg_id).await?;
    let checkpoints = asg.has_sub_assignments && super::slm::checkpoints(&call, course.id, &[asg_id]).await?;
    let test_inline = if call.ctx.app.test_mode && (only_vis_slm || due_subs_slm) {
        Some(
            perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
                .await?,
        )
    } else {
        None
    };

    let due_at = parsed.due_at_fm();
    let lock_at = parsed.lock_at_fm();
    let (all_day, all_day_date) = if parsed.due_at_overridden {
        let (ad, add) = parsed.all_day(due_at, None, false, None);
        (Some(ad), add)
    } else {
        (Some(false), None)
    };

    let ov = store::create_assignment_override(
        pool,
        &store::OverrideWrite {
            assignment_id: asg_id,
            assignment_version: asg.version_number.unwrap_or(0),
            quiz_id: None,
            quiz_version: None,
            root_account_id: asg.root_account_id.or(Some(course.root_account_id)),
            set_type: &parsed.set_type,
            set_id: parsed.set_id,
            title: &parsed.title,
            due_at_overridden: parsed.due_at_overridden,
            due_at,
            all_day,
            all_day_date,
            unlock_at_overridden: parsed.unlock_at_overridden,
            unlock_at: parsed.unlock_at,
            lock_at_overridden: parsed.lock_at_overridden,
            lock_at,
            unassign_item: parsed.unassign_item,
            student_ids: parsed.student_ids.as_deref(),
            now,
        },
    )
    .await?;
    version_override(pool, ov.id, None, &tz.zone, &parsed.precise(), now).await?;
    if let Some(b) = broadcast {
        let saved = SavedOverride { id: ov.id, title: &parsed.title, due_at };
        let asg_title = asg.title.as_deref().unwrap_or("");
        b.send(&call, course.id, asg_id, asg_title, &saved, broadcast_deprioritize, now).await?;
    }
    if asg.workflow_state == "published" {
        if let Some(d) = due_at.filter(|d| *d > now) {
            canvas_db::checkpoint_writes::upsert_override_smart_alert(
                pool,
                ov.id,
                d.into(),
                asg.root_account_id.unwrap_or(course.root_account_id),
                now,
            )
            .await?;
        }
    }
    if !relock_mods.is_empty() {
        super::relock::apply(&call, course.id, &relock_mods, parsed.student_ids.as_deref(), now)
            .await
            .map_err(Fallback::after_write)?;
    }

    if let Some(deprioritize) = test_inline {
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_ids: &[asg_id],
                update_grades: only_vis_slm,
                deprioritize_nonactive: deprioritize,
                checkpoints,
                executing_user: Some(me),
                late_policy: true,
            },
            now,
        )
        .await?;
    } else if only_vis_slm || due_subs_slm {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![asg_id],
            only_vis_slm,
            Some(me),
            "rust:assignment_overrides#create",
            now,
        )
        .await?;
    }

    let body = serialize_one_override(&call, course.id, asg_id, ov.id).await.map_err(Fallback::after_write)?;
    Ok(call.enc.render(StatusCode::CREATED, body))
}

async fn update_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let tz = ZoneNow::of(&call.ctx).await?;
    let cmeta = store::course_write_meta(pool, course.id).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let ov_id = parse_id(strip_json(&raw_id), "override_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    if !perm0
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(asg) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let (can_edit, existing_ov, visible_users) = perm
        .ask(|p| {
            let can = p.grants(&p.facts.coursework.assignments[&asg_id], Some(UserId(me)), "update");
            if !can {
                return Ok((false, None, HashSet::new()));
            }
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let ovs = visible_overrides_for_user(&av, course.id, asg_id, me)?;
            let found = ovs.into_iter().find(|o| o.id == ov_id).cloned();
            let visible = visible_user_ids_for(&av, course.id, me);
            Ok::<(bool, Option<adb::AssignmentOverride>, HashSet<i64>), ProjectionError>((true, found, visible))
        })
        .await??;

    if !can_edit {
        return Ok(unauthorized(&call));
    }
    let Some(existing_ov) = existing_ov else {
        return Ok(call.error(ApiError::NotFound));
    };

    let has_grading_periods = store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await?;

    let existing_st = existing_ov.set_type.as_deref().unwrap_or("ADHOC");
    let parsed = match interpret_override_input(
        pool,
        course.id,
        asg.group_category_id,
        Some(existing_st),
        Some(&existing_ov.title),
        call.params.value("assignment_override"),
        &mut perm,
        me,
        &tz,
    )
    .await?
    {
        Ok(p) => {
            if let Some(err_json) = validate_parsed_override_model(&p, true) {
                return Ok(call.enc.render(StatusCode::BAD_REQUEST, err_json));
            }
            p
        }
        Err(errs) => return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": errs }))),
    };

    if let Some(ref sids) = parsed.student_ids {
        if store::active_override_student_conflict(pool, asg_id, sids, Some(ov_id)).await? {
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": "already belongs to an assignment override", "type": "taken" }] } })));
        }
    }

    // `assignment_override_json` reads `preloaded_student_ids`: the visible
    // students before this update, in the order of Rails' unordered pluck
    let preloaded_students: Option<Vec<i64>> = if existing_st == "ADHOC" {
        let pre = rows.override_students.get(&ov_id).cloned().unwrap_or_default();
        let want: HashSet<i64> = pre.iter().copied().filter(|u| visible_users.contains(u)).collect();
        let mut ordered = store::adhoc_preloaded_student_ids(pool, ov_id, course.id).await?;
        ordered.retain(|u| want.contains(u));
        Some(ordered)
    } else {
        None
    };
    let due_at = parsed.due_at_fm();
    let lock_at = parsed.lock_at_fm();
    let due_changed = parsed.due_at_overridden != existing_ov.due_at_overridden
        || (parsed.due_at_overridden && due_at != existing_ov.due_at);
    // `notify_change?`
    let notify_change = parsed.due_at_overridden != existing_ov.due_at_overridden
        || (parsed.due_at_overridden && !due_dates_equal(due_at, existing_ov.due_at));
    let broadcast = if notify_change && override_may_notify(&asg, &cmeta, now) {
        let adhoc = match &parsed.student_ids {
            Some(ids) => ids.clone(),
            None if existing_st == "ADHOC" => canvas_db::assignment_slm::override_student_ids(pool, ov_id).await?,
            None => Vec::new(),
        };
        plan_override_broadcast(pool, course.id, course.root_account_id, existing_st, existing_ov.set_id, &adhoc, now).await?
    } else {
        None
    };
    let relock_mods = super::relock::plan(&call, asg_id).await?;
    let needs_slm = (due_changed || parsed.student_ids.is_some())
        && store::assignment_has_any_submissions(pool, asg_id).await?;
    // test mode: `run_if_overrides_changed_later!` runs inline (`delay_if_production`)
    let checkpoints = asg.has_sub_assignments && super::slm::checkpoints(&call, course.id, &[asg_id]).await?;
    let test_inline = if call.ctx.app.test_mode {
        Some(
            perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
                .await?,
        )
    } else {
        None
    };

    let (all_day, all_day_date) = if parsed.due_at_overridden {
        let (ad, add) = parsed.all_day(
            due_at,
            existing_ov.due_at,
            existing_ov.all_day.unwrap_or(false),
            existing_ov.all_day_date,
        );
        (Some(ad), add)
    } else {
        (Some(false), None)
    };

    let before = override_attrs(pool, ov_id).await?;
    store::update_assignment_override(
        pool,
        ov_id,
        &store::OverrideWrite {
            assignment_id: asg_id,
            assignment_version: asg.version_number.unwrap_or(0),
            quiz_id: existing_ov.quiz_id,
            quiz_version: None,
            root_account_id: asg.root_account_id.or(Some(course.root_account_id)),
            set_type: existing_st,
            set_id: existing_ov.set_id,
            title: &parsed.title,
            due_at_overridden: parsed.due_at_overridden,
            due_at,
            all_day,
            all_day_date,
            unlock_at_overridden: parsed.unlock_at_overridden,
            unlock_at: parsed.unlock_at,
            lock_at_overridden: parsed.lock_at_overridden,
            lock_at,
            unassign_item: parsed.unassign_item,
            student_ids: parsed.student_ids.as_deref(),
            now,
        },
    )
    .await?;
    let mut upd_lead: Vec<&str> = Vec::with_capacity(DATES_LEAD.len() + 2);
    upd_lead.push("assignment_id");
    upd_lead.push("set_type");
    if existing_st == "ADHOC" {
        if parsed.student_ids.is_some() {
            upd_lead.push("set_id");
        }
        upd_lead.push("title");
    }
    upd_lead.extend(&DATES_LEAD[2..]);
    version_override(pool, ov_id, Some((&before, &upd_lead)), &tz.zone, &parsed.precise(), now).await?;
    if let Some(b) = broadcast {
        let deprioritize = perm
            .ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await
            .map_err(Fallback::after_write)?;
        let saved = SavedOverride { id: ov_id, title: &parsed.title, due_at };
        b.send(&call, course.id, asg_id, asg.title.as_deref().unwrap_or(""), &saved, deprioritize, now).await?;
    }
    if asg.workflow_state == "published" {
        match due_at.filter(|d| *d > now) {
            Some(d) => {
                canvas_db::checkpoint_writes::upsert_override_smart_alert(
                    pool,
                    ov_id,
                    d.into(),
                    asg.root_account_id.unwrap_or(course.root_account_id),
                    now,
                )
                .await?;
            }
            None => {
                canvas_db::checkpoint_writes::delete_override_smart_alert(pool, ov_id).await?;
            }
        }
    }

    // `run_if_overrides_changed_later!` when the save changed something; an ADHOC
    // student change relocks only `changed_student_ids`
    let changed_students: Vec<i64> = match (&parsed.student_ids, rows.override_students.get(&ov_id)) {
        (Some(new), old) if existing_st == "ADHOC" => {
            let old = old.cloned().unwrap_or_default();
            new.iter().filter(|u| !old.contains(u)).chain(old.iter().filter(|u| !new.contains(u))).copied().collect()
        }
        _ => Vec::new(),
    };
    let after = override_attrs(pool, ov_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let override_changed = !changed_students.is_empty() || !before.same_except_updated_at(&after);
    if override_changed && !relock_mods.is_empty() {
        let only = (!changed_students.is_empty()).then_some(changed_students.as_slice());
        super::relock::apply(&call, course.id, &relock_mods, only, now).await.map_err(Fallback::after_write)?;
    }

    if let Some(deprioritize) = test_inline {
        if override_changed {
            // `SubmissionLifecycleManager.recompute(self, update_grades: only_visible_to_overrides?)`
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id: course.id,
                    root_account_id: course.root_account_id,
                    assignment_ids: &[asg_id],
                    update_grades: asg.only_visible_to_overrides,
                    deprioritize_nonactive: deprioritize,
                    checkpoints,
                    executing_user: Some(me),
                    late_policy: true,
                },
                now,
            )
            .await?;
        }
    } else if needs_slm {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![asg_id],
            asg.only_visible_to_overrides,
            Some(me),
            "rust:assignment_overrides#update",
            now,
        )
        .await?;
    }
    if has_grading_periods && due_changed && store::course_has_student_enrollments(pool, course.id).await.map_err(Fallback::after_write)? {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::AfterSave, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    let mut body = serialize_one_override(&call, course.id, asg_id, ov_id).await.map_err(Fallback::after_write)?;
    if let (Some(pre), Some(obj)) = (preloaded_students, body.as_object_mut()) {
        if obj.contains_key("student_ids") {
            obj.insert("student_ids".into(), json!(pre));
        }
    }
    preloaded_ids_on_override_shard(pool, &mut body).await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

async fn destroy_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let ov_id = parse_id(strip_json(&raw_id), "override_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm0 = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    if !perm0
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(asg) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let (can_edit, rendered_before) = perm
        .ask(|p| {
            let can = p.grants(&p.facts.coursework.assignments[&asg_id], Some(UserId(me)), "update");
            if !can {
                return Ok((false, None));
            }
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let ovs = visible_overrides_for_user(&av, course.id, asg_id, me)?;
            let Some(ov) = ovs.into_iter().find(|o| o.id == ov_id) else {
                return Ok((true, None));
            };
            Ok::<(bool, Option<Value>), ProjectionError>((true, Some(Value::Object(av.assignment_override_json(ov)?))))
        })
        .await??;

    if !can_edit {
        return Ok(unauthorized(&call));
    }
    let Some(mut body) = rendered_before else {
        return Ok(call.error(ApiError::NotFound));
    };
    preloaded_ids_on_override_shard(pool, &mut body).await?;

    let relock_mods = super::relock::plan(&call, asg_id).await?;
    let has_subs = store::assignment_has_any_submissions(pool, asg_id).await?;
    let test_inline = if call.ctx.app.test_mode && has_subs {
        Some(
            perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
                .await?,
        )
    } else {
        None
    };

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    destroy_override_rows(pool, ov_id, asg_id, &DESTROY_LEAD, &zone, now).await?;
    if !relock_mods.is_empty() {
        super::relock::apply(&call, course.id, &relock_mods, None, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(deprioritize) = test_inline {
        // `after_commit :update_cached_due_dates`, outside `with_executing_user`
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_ids: &[asg_id],
                update_grades: asg.only_visible_to_overrides,
                deprioritize_nonactive: deprioritize,
                checkpoints: false,
                executing_user: None,
                late_policy: true,
            },
            now,
        )
        .await?;
    } else if has_subs {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![asg_id],
            asg.only_visible_to_overrides,
            Some(me),
            "rust:assignment_overrides#destroy",
            now,
        )
        .await?;
    }
    // `find_assignment_override` preloaded the student ids before the destroy
    Ok(call.json(body))
}

async fn batch_edit_action(
    call: Call,
    raw_course: String,
    is_update: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id).unwrap();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_read, can_edit_all) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, Some(UserId(me)), "read"),
                p.grants(c, Some(UserId(me)), "manage_assignments_edit"),
            )
        })
        .await?;
    if !can_read || !can_edit_all {
        return Ok(unauthorized(&call));
    }

    // Validate batch request envelope (most check-suite batch_create/batch_update calls test error cases!).
    let raw_param = call.params.value("assignment_overrides");
    let Some(items) = deserialize_overrides_param(raw_param) else {
        if raw_param.is_none() || matches!(raw_param, Some(Param::Null)) {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["no assignment override data present"] }),
            ));
        }
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": ["must specify an array of overrides"] }),
        ));
    };
    if items.is_empty() {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": ["no assignment override data present"] }),
        ));
    }

    let mut per_item_errors: Vec<Option<Vec<String>>> = vec![None; items.len()];
    for (i, item) in items.iter().enumerate() {
        let (has_aid, has_id) = match item {
            Param::Hash(h) => (
                h.get("assignment_id").and_then(Param::text).is_some_and(|s| !s.is_empty()),
                h.get("id").and_then(Param::text).is_some_and(|s| !s.is_empty()),
            ),
            Param::Str(_) => (false, false),
            Param::List(_) => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of String into Integer".to_string(),
                ));
            }
            other => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method '[]' for {}", crate::api::raised::receiver(other)),
                ));
            }
        };
        if !has_aid {
            per_item_errors[i]
                .get_or_insert_with(Vec::new)
                .push("must specify an assignment id".into());
        }
        if is_update && !has_id {
            per_item_errors[i]
                .get_or_insert_with(Vec::new)
                .push("must specify an override id".into());
        } else if !is_update && has_id {
            per_item_errors[i]
                .get_or_insert_with(Vec::new)
                .push("may not specify an override id".into());
        }
    }
    if per_item_errors.iter().any(Option::is_some) {
        let err_vals: Vec<Value> = per_item_errors
            .into_iter()
            .map(|e| match e {
                Some(list) => Value::Array(list.into_iter().map(Value::String).collect()),
                None => Value::Null,
            })
            .collect();
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": err_vals })));
    }

    if !is_update {
        return batch_create_write(&call, course.id, course.root_account_id, me, &items).await;
    }
    batch_update_write(&call, course.id, course.root_account_id, me, &items).await
}

/// `batch_edit(false)` past the envelope checks: `batch_create`.
async fn batch_create_write(
    call: &Call,
    course_id: i64,
    course_root_account_id: i64,
    me: i64,
    items: &[&Param],
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let tz = ZoneNow::of(&call.ctx).await?;
    let cmeta = store::course_write_meta(pool, course_id).await?;
    let text = |item: &Param, k: &str| match item {
        Param::Hash(h) => h.get(k).and_then(Param::text).map(str::to_string),
        _ => None,
    };
    let canon = |s: Option<String>| s.and_then(|s| s.parse::<i64>().ok().filter(|n| n.to_string() == s));
    let mut asgs: HashMap<i64, store::AssignmentWriteMeta> = HashMap::new();
    for item in items {
        if let Some(aid) = canon(text(item, "assignment_id")) {
            if !asgs.contains_key(&aid) {
                if let Some(m) = store::find_active_assignment_meta(pool, course_id, aid).await? {
                    asgs.insert(aid, m);
                }
            }
        }
    }
    let asg_ids: Vec<i64> = asgs.keys().copied().collect();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: asg_ids.clone(),
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;

    let mut errors: Vec<Value> = vec![Value::Null; items.len()];
    let mut planned: Vec<(i64, ParsedOverrideInput)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let Some(aid) = canon(text(item, "assignment_id")).filter(|a| asgs.contains_key(a)) else {
            errors[i] = json!(["assignment not found"]);
            continue;
        };
        match interpret_override_input(
            pool,
            course_id,
            asgs[&aid].group_category_id,
            None,
            None,
            Some(item),
            &mut perm,
            me,
            &tz,
        )
        .await?
        {
            Ok(parsed) => planned.push((aid, parsed)),
            Err(errs) => errors[i] = json!(errs),
        }
    }
    if errors.iter().any(|e| !e.is_null()) {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
    }

    // Validate model errors, uniqueness (DB + intra-batch), and student conflicts (DB + intra-batch).
    let mut seen_sets: HashSet<(i64, String, i64)> = HashSet::new();
    let mut seen_students: HashSet<(i64, i64)> = HashSet::new();
    for (i, (aid, parsed)) in planned.iter().enumerate() {
        if let Some(err_json) = validate_parsed_override_model(parsed, true) {
            let mut out_errs = vec![Value::Null; items.len()];
            out_errs[i] = err_json;
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": out_errs })));
        }
        if matches!(parsed.set_type.as_str(), "CourseSection" | "Group" | "Course") {
            if let Some(sid) = parsed.set_id {
                let dup_batch = !seen_sets.insert((*aid, parsed.set_type.clone(), sid));
                if dup_batch || store::active_override_exists_for_set(pool, *aid, &parsed.set_type, sid, None).await? {
                    let mut out_errs = vec![Value::Null; items.len()];
                    out_errs[i] = json!({ "errors": { "set_id": [{ "attribute": "set_id", "message": "has already been taken", "type": "taken" }] } });
                    return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": out_errs })));
                }
            }
        }
        if let Some(ref sids) = parsed.student_ids {
            let dup_batch = sids.iter().any(|&uid| !seen_students.insert((*aid, uid)));
            if dup_batch || store::active_override_student_conflict(pool, *aid, sids, None).await? {
                let mut out_errs = vec![Value::Null; items.len()];
                out_errs[i] = json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": "already belongs to an assignment override", "type": "taken" }] } });
                return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": out_errs })));
            }
        }
    }

    let mut touched: Vec<i64> = Vec::new();
    for (aid, _) in &planned {
        if !touched.contains(aid) {
            touched.push(*aid);
        }
    }
    let may_notify = touched.iter().any(|aid| override_may_notify(&asgs[aid], &cmeta, now));
    let broadcast_deprioritize = if may_notify {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    let mut slm: Vec<i64> = Vec::new();
    let mut relock_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let has_students = store::course_has_student_enrollments(pool, course_id).await?;
    for &aid in &touched {
        let mods = super::relock::plan(call, aid).await?;
        if !mods.is_empty() {
            relock_map.insert(aid, mods);
        }
        let needs_asg_slm = (asgs[&aid].only_visible_to_overrides && has_students)
            || store::assignment_has_any_submissions(pool, aid).await?;
        if needs_asg_slm {
            slm.push(aid);
        }
    }
    let checkpoints =
        slm.iter().any(|aid| asgs[aid].has_sub_assignments) && super::slm::checkpoints(call, course_id, &slm).await?;
    let deprioritize = if call.ctx.app.test_mode && !slm.is_empty() {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };

    let mut created_ids: Vec<(i64, i64)> = Vec::with_capacity(planned.len());
    for (aid, parsed) in &planned {
        let asg = &asgs[aid];
        let due_at = parsed.due_at_fm();
        let lock_at = parsed.lock_at_fm();
        let (all_day, all_day_date) = if parsed.due_at_overridden {
            let (ad, add) = parsed.all_day(due_at, None, false, None);
            (Some(ad), add)
        } else {
            (Some(false), None)
        };
        let ov = store::create_assignment_override(
            pool,
            &store::OverrideWrite {
                assignment_id: *aid,
                assignment_version: asg.version_number.unwrap_or(0),
                quiz_id: None,
                quiz_version: None,
                root_account_id: asg.root_account_id.or(Some(course_root_account_id)),
                set_type: &parsed.set_type,
                set_id: parsed.set_id,
                title: &parsed.title,
                due_at_overridden: parsed.due_at_overridden,
                due_at,
                all_day,
                all_day_date,
                unlock_at_overridden: parsed.unlock_at_overridden,
                unlock_at: parsed.unlock_at,
                lock_at_overridden: parsed.lock_at_overridden,
                lock_at,
                unassign_item: parsed.unassign_item,
                student_ids: parsed.student_ids.as_deref(),
                now,
            },
        )
        .await?;
        version_override(pool, ov.id, None, &tz.zone, &parsed.precise(), now).await?;
        // each save's broadcast, planned after the earlier saves' messages
        if override_may_notify(asg, &cmeta, now) {
            let adhoc = parsed.student_ids.clone().unwrap_or_default();
            let planned_b =
                plan_override_broadcast(pool, course_id, course_root_account_id, &parsed.set_type, parsed.set_id, &adhoc, now)
                    .await
                    .map_err(Fallback::after_write)?;
            if let Some(b) = planned_b {
                let saved = SavedOverride { id: ov.id, title: &parsed.title, due_at };
                b.send(call, course_id, *aid, asg.title.as_deref().unwrap_or(""), &saved, broadcast_deprioritize, now).await?;
            }
        }
        if asg.workflow_state == "published" {
            if let Some(d) = due_at.filter(|d| *d > now) {
                canvas_db::checkpoint_writes::upsert_override_smart_alert(
                    pool,
                    ov.id,
                    d.into(),
                    asg.root_account_id.unwrap_or(course_root_account_id),
                    now,
                )
                .await?;
            }
        }
        created_ids.push((*aid, ov.id));
    }

    for (&aid, mods) in &relock_map {
        super::relock::apply(call, course_id, mods, None, now)
            .await
            .map_err(Fallback::after_write)?;
        let _ = aid;
    }

    for &aid in &slm {
        if call.ctx.app.test_mode {
            // each override's `after_commit` recompute runs outside
            // `with_executing_user`; `run_if_overrides_changed_later!` then finds
            // nothing left to audit
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id,
                    root_account_id: course_root_account_id,
                    assignment_ids: &[aid],
                    update_grades: asgs[&aid].only_visible_to_overrides,
                    deprioritize_nonactive: deprioritize,
                    checkpoints,
                    executing_user: None,
                    late_policy: true,
                },
                now,
            )
            .await?;
        } else {
            super::enqueue_slm_recompute(
                pool,
                course_id,
                vec![aid],
                asgs[&aid].only_visible_to_overrides,
                Some(me),
                "rust:assignment_overrides#batch_create",
                now,
            )
            .await?;
        }
    }

    let mut out = Vec::with_capacity(created_ids.len());
    for (aid, ov_id) in created_ids {
        out.push(serialize_one_override(call, course_id, aid, ov_id).await.map_err(Fallback::after_write)?);
    }
    Ok(call.json(Value::Array(out)))
}

/// `batch_edit(true)` past the envelope checks: `interpret_batch_assignment_overrides_data`
/// (per-item "assignment not found" / "override not found" / data errors), the first
/// invalid override's `Api::Errors::Reporter` errors, else every save and each
/// assignment's `run_if_overrides_changed_later!`, then the overrides in request order.
async fn batch_update_write(
    call: &Call,
    course_id: i64,
    course_root_account_id: i64,
    me: i64,
    items: &[&Param],
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let tz = ZoneNow::of(&call.ctx).await?;
    let cmeta = store::course_write_meta(pool, course_id).await?;
    let text = |item: &Param, k: &str| match item {
        Param::Hash(h) => h.get(k).and_then(Param::text).map(str::to_string),
        _ => None,
    };
    // `a.id.to_s == assignment_id.to_s`: only a canonical integer string matches
    let canon = |s: Option<String>| s.and_then(|s| s.parse::<i64>().ok().filter(|n| n.to_string() == s));
    let mut asgs: HashMap<i64, store::AssignmentWriteMeta> = HashMap::new();
    for item in items {
        if let Some(aid) = canon(text(item, "assignment_id")) {
            if !asgs.contains_key(&aid) {
                if let Some(m) = store::find_active_assignment_meta(pool, course_id, aid).await? {
                    asgs.insert(aid, m);
                }
            }
        }
    }
    let asg_ids: Vec<i64> = asgs.keys().copied().collect();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: asg_ids.clone(),
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let (visible, visible_users): (HashMap<i64, Vec<adb::AssignmentOverride>>, HashSet<i64>) = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let mut out = HashMap::new();
            for &aid in &asg_ids {
                let ovs = visible_overrides_for_user(&av, course_id, aid, me)?;
                out.insert(aid, ovs.into_iter().cloned().collect::<Vec<_>>());
            }
            let vis_u = visible_user_ids_for(&av, course_id, me);
            Ok::<_, ProjectionError>((out, vis_u))
        })
        .await??;

    let mut errors: Vec<Value> = vec![Value::Null; items.len()];
    let mut planned: Vec<(i64, adb::AssignmentOverride, ParsedOverrideInput)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let Some(aid) = canon(text(item, "assignment_id")).filter(|a| asgs.contains_key(a)) else {
            errors[i] = json!(["assignment not found"]);
            continue;
        };
        let ov_id = canon(text(item, "id"));
        let Some(ov) = ov_id.and_then(|id| visible[&aid].iter().find(|o| o.id == id)) else {
            errors[i] = json!(["override not found"]);
            continue;
        };
        let st = ov.set_type.as_deref().unwrap_or("ADHOC");
        match interpret_override_input(
            pool,
            course_id,
            asgs[&aid].group_category_id,
            Some(st),
            Some(&ov.title),
            Some(item),
            &mut perm,
            me,
            &tz,
        )
        .await?
        {
            Ok(parsed) => planned.push((aid, ov.clone(), parsed)),
            Err(errs) => errors[i] = json!(errs),
        }
    }
    if errors.iter().any(|e| !e.is_null()) {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
    }

    // Merge repeated override IDs in request order: one record taking each item's
    // attributes in turn, saved once, rendered once per request slot.
    let mut merged: Vec<(i64, adb::AssignmentOverride, ParsedOverrideInput)> = Vec::new();
    let mut merged_idx: HashMap<i64, usize> = HashMap::new();
    for (aid, ov, parsed) in &planned {
        if let Some(&idx) = merged_idx.get(&ov.id) {
            let dst = &mut merged[idx].2;
            dst.title = parsed.title.clone();
            if parsed.student_ids.is_some() {
                dst.student_ids = parsed.student_ids.clone();
            }
            if parsed.due_at_overridden {
                dst.due_at_overridden = true;
                dst.due_at = parsed.due_at;
            }
            if parsed.unlock_at_overridden {
                dst.unlock_at_overridden = true;
                dst.unlock_at = parsed.unlock_at;
            }
            if parsed.lock_at_overridden {
                dst.lock_at_overridden = true;
                dst.lock_at = parsed.lock_at;
            }
            dst.unassign_item = parsed.unassign_item;
        } else {
            merged_idx.insert(ov.id, merged.len());
            merged.push((*aid, ov.clone(), parsed.clone()));
        }
    }

    // `overrides.find(&:invalid?)`: only the first invalid override carries errors
    if let Some((bad_id, bad_err)) = merged.iter().find_map(|(_, o, p)| {
        validate_parsed_override_model(p, true).map(|e| (o.id, e))
    }) {
        let mut out_errs = vec![Value::Null; items.len()];
        for (i, (_, o, _)) in planned.iter().enumerate() {
            if o.id == bad_id {
                out_errs[i] = bad_err.clone();
            }
        }
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": out_errs })));
    }

    // Check student conflicts across existing overrides and intra-batch updates.
    for (aid, existing_ov, parsed) in &merged {
        if let Some(ref sids) = parsed.student_ids {
            if store::active_override_student_conflict(pool, *aid, sids, Some(existing_ov.id)).await? {
                let mut out_errs = vec![Value::Null; items.len()];
                let err_val = json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": "already belongs to an assignment override", "type": "taken" }] } });
                for (i, (_, o, _)) in planned.iter().enumerate() {
                    if o.id == existing_ov.id {
                        out_errs[i] = err_val.clone();
                    }
                }
                return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": out_errs })));
            }
        }
    }

    let mut touched: Vec<i64> = Vec::new();
    let mut any_due_changed = false;
    for (aid, existing_ov, parsed) in &merged {
        if !touched.contains(aid) {
            touched.push(*aid);
        }
        let due_at = parsed.due_at_fm();
        if parsed.due_at_overridden != existing_ov.due_at_overridden
            || (parsed.due_at_overridden && due_at != existing_ov.due_at)
        {
            any_due_changed = true;
        }
    }
    let has_grading_periods = store::course_has_grading_periods(pool, course_id, cmeta.enrollment_term_id).await?;
    let may_notify = any_due_changed && touched.iter().any(|aid| override_may_notify(&asgs[aid], &cmeta, now));
    let broadcast_deprioritize = if may_notify {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    let mut slm: Vec<i64> = Vec::new();
    let mut relock_map: HashMap<i64, Vec<i64>> = HashMap::new();
    for &aid in &touched {
        let mods = super::relock::plan(call, aid).await?;
        if !mods.is_empty() {
            relock_map.insert(aid, mods);
        }
        if store::assignment_has_any_submissions(pool, aid).await? {
            slm.push(aid);
        }
    }

    // `run_if_overrides_changed!` (`delay_if_production`): inline in test mode.
    // Checked before the writes, so a fallback doesn't make Rails redo them.
    let checkpoints =
        slm.iter().any(|aid| asgs[aid].has_sub_assignments) && super::slm::checkpoints(call, course_id, &slm).await?;
    let deprioritize = if call.ctx.app.test_mode && !slm.is_empty() {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    // `assignment_overrides_json` reuses `preloaded_student_ids` captured before the update.
    let mut preloaded_students_map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (_, existing_ov, _) in &merged {
        if existing_ov.set_type.as_deref() == Some("ADHOC") {
            let pre = rows.override_students.get(&existing_ov.id).cloned().unwrap_or_default();
            let want: HashSet<i64> = pre.iter().copied().filter(|u| visible_users.contains(u)).collect();
            let mut ordered = store::adhoc_preloaded_student_ids(pool, existing_ov.id, course_id).await?;
            ordered.retain(|u| want.contains(u));
            preloaded_students_map.insert(existing_ov.id, ordered);
        }
    }
    let mut ov_versions = Vec::with_capacity(merged.len());
    for (aid, existing_ov, parsed) in &merged {
        let asg = &asgs[aid];
        let is_adhoc = existing_ov.set_type.as_deref() == Some("ADHOC");
        let mut lead: Vec<&str> = vec!["assignment_id", "set_type"];
        if is_adhoc {
            if parsed.student_ids.is_some() {
                lead.push("set_id");
            }
            lead.push("title");
        }
        lead.extend(&DATES_LEAD[2..]);
        lead.extend(["workflow_state", "assignment_version", "quiz_id"]);
        if !is_adhoc {
            lead.extend(["title", "set_id"]);
        }
        ov_versions.push((existing_ov.id, override_attrs(pool, existing_ov.id).await?, parsed.precise(), lead));
        let due_at = parsed.due_at_fm();
        let lock_at = parsed.lock_at_fm();
        let (all_day, all_day_date) = if parsed.due_at_overridden {
            let (ad, add) = parsed.all_day(
                due_at,
                existing_ov.due_at,
                existing_ov.all_day.unwrap_or(false),
                existing_ov.all_day_date,
            );
            (Some(ad), add)
        } else {
            (Some(false), None)
        };
        store::update_assignment_override(
            pool,
            existing_ov.id,
            &store::OverrideWrite {
                assignment_id: *aid,
                assignment_version: asg.version_number.unwrap_or(0),
                quiz_id: existing_ov.quiz_id,
                quiz_version: None,
                root_account_id: asg.root_account_id.or(Some(course_root_account_id)),
                set_type: existing_ov.set_type.as_deref().unwrap_or("ADHOC"),
                set_id: existing_ov.set_id,
                title: &parsed.title,
                due_at_overridden: parsed.due_at_overridden,
                due_at,
                all_day,
                all_day_date,
                unlock_at_overridden: parsed.unlock_at_overridden,
                unlock_at: parsed.unlock_at,
                lock_at_overridden: parsed.lock_at_overridden,
                lock_at,
                unassign_item: parsed.unassign_item,
                student_ids: parsed.student_ids.as_deref(),
                now,
            },
        )
        .await?;
        // `notify_change?`, each save's broadcast after the earlier saves' messages
        let notify_change = parsed.due_at_overridden != existing_ov.due_at_overridden
            || (parsed.due_at_overridden && !due_dates_equal(due_at, existing_ov.due_at));
        if notify_change && override_may_notify(asg, &cmeta, now) {
            let set_type = existing_ov.set_type.as_deref().unwrap_or("ADHOC");
            let adhoc = if set_type == "ADHOC" {
                canvas_db::assignment_slm::override_student_ids(pool, existing_ov.id).await.map_err(Fallback::after_write)?
            } else {
                Vec::new()
            };
            let planned_b =
                plan_override_broadcast(pool, course_id, course_root_account_id, set_type, existing_ov.set_id, &adhoc, now)
                    .await
                    .map_err(Fallback::after_write)?;
            if let Some(b) = planned_b {
                let saved = SavedOverride { id: existing_ov.id, title: &parsed.title, due_at };
                b.send(call, course_id, *aid, asg.title.as_deref().unwrap_or(""), &saved, broadcast_deprioritize, now).await?;
            }
        }
        if asg.workflow_state == "published" {
            match due_at.filter(|d| *d > now) {
                Some(d) => {
                    canvas_db::checkpoint_writes::upsert_override_smart_alert(
                        pool,
                        existing_ov.id,
                        d.into(),
                        asg.root_account_id.unwrap_or(course_root_account_id),
                        now,
                    )
                    .await?;
                }
                None => {
                    canvas_db::checkpoint_writes::delete_override_smart_alert(pool, existing_ov.id).await?;
                }
            }
        }
    }
    for (id, before, precise, lead) in &ov_versions {
        version_override(pool, *id, Some((before, lead)), &tz.zone, precise, now).await?;
    }
    for mods in relock_map.values() {
        super::relock::apply(call, course_id, mods, None, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    for &aid in &slm {
        if call.ctx.app.test_mode {
            // each override's `after_commit` recompute runs outside
            // `with_executing_user`; `run_if_overrides_changed_later!` then finds
            // nothing left to audit
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id,
                    root_account_id: course_root_account_id,
                    assignment_ids: &[aid],
                    update_grades: asgs[&aid].only_visible_to_overrides,
                    deprioritize_nonactive: deprioritize,
                    checkpoints,
                    executing_user: None,
                    late_policy: true,
                },
                now,
            )
            .await?;
        } else {
            super::enqueue_slm_recompute(
                pool,
                course_id,
                vec![aid],
                asgs[&aid].only_visible_to_overrides,
                Some(me),
                "rust:assignment_overrides#batch_update",
                now,
            )
            .await?;
        }
    }
    if has_grading_periods && any_due_changed && store::course_has_student_enrollments(pool, course_id).await.map_err(Fallback::after_write)? {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course_id, super::RecomputeFrom::AfterSave, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    let mut out = Vec::with_capacity(planned.len());
    for (aid, ov, _) in &planned {
        let mut body = serialize_one_override(call, course_id, *aid, ov.id).await.map_err(Fallback::after_write)?;
        if let (Some(pre), Some(obj)) = (preloaded_students_map.get(&ov.id), body.as_object_mut()) {
            if obj.contains_key("student_ids") {
                obj.insert("student_ids".into(), json!(pre));
            }
        }
        out.push(body);
    }
    Ok(call.json(Value::Array(out)))
}
