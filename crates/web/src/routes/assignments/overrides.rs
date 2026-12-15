//! `AssignmentOverridesController`:
//! `index`, `show`, `group_alias`, `section_alias`, `create`, `update`,
//! `destroy`, `batch_retrieve`, `batch_create`, `batch_update`.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::assignment_versions as av;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::Unported;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use chrono::NaiveDateTime;
use crate::routes::calendar::tz::CalTz;
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized, view,
};
use super::{
    CwPerm, all_day_interpretation, encryption_key, fancy_midnight, jwt_encryption_key,
    param_to_bool, parse_id, strip_json,
};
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
) -> Result<Vec<&'a adb::AssignmentOverride>, Unported> {
    let a = av
        .rows
        .assignments
        .get(&asg_id)
        .ok_or(Unported("assignment not loaded"))?;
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
        return Err(Unported("overrides_for_assignment_and_user observer"));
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

    let body = perm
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
            Ok::<Vec<Value>, Unported>(out)
        })
        .await??;

    Ok(call.json(Value::Array(body)))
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
            Ok::<Option<Value>, Unported>(Some(Value::Object(av.assignment_override_json(ov)?)))
        })
        .await??;

    match found {
        Some(v) => Ok(call.json(v)),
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
            Ok::<Option<i64>, Unported>(
                ovs.into_iter()
                    .find(|o| o.set_type.as_deref() == Some("Group") && o.set_id == Some(group_id))
                    .map(|o| o.id),
            )
        })
        .await??;

    let Some(oid) = ov_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let loc = format!("{}/api/v1/courses/{course_id}/assignments/{asg_id}/overrides/{oid}", call.origin);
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
            Ok::<Option<i64>, Unported>(
                ovs.into_iter()
                    .find(|o| o.set_type.as_deref() == Some("CourseSection") && o.set_id == Some(sec_id))
                    .map(|o| o.id),
            )
        })
        .await??;

    let Some(oid) = ov_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let loc = format!("{}/api/v1/courses/{course_id}/assignments/{asg_id}/overrides/{oid}", call.origin);
    Ok(crate::redirect::found(&loc))
}

/// Deserialize `params[:assignment_overrides]` matching `Api::V1::AssignmentOverride#deserialize_overrides`.
pub(super) fn deserialize_overrides_param(param: Option<&Param>) -> Option<Vec<&Param>> {
    match param? {
        Param::List(items) => Some(items.iter().collect()),
        Param::Hash(map) => {
            if map.is_empty() {
                return Some(vec![]);
            }
            let mut pairs: Vec<(usize, &Param)> = Vec::with_capacity(map.len());
            for (k, v) in map {
                let idx = k.parse::<usize>().ok()?;
                if idx.to_string() != *k {
                    return None;
                }
                pairs.push((idx, v));
            }
            pairs.sort_by_key(|(i, _)| *i);
            for (expected, (actual, _)) in pairs.iter().enumerate() {
                if *actual != expected {
                    return None;
                }
            }
            Some(pairs.into_iter().map(|(_, v)| v).collect())
        }
        _ => None,
    }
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
            Ok::<Vec<Value>, Unported>(out)
        })
        .await??;

    Ok(call.json(Value::Array(body)))
}

#[derive(Clone)]
pub(super) struct ParsedOverrideInput {
    set_type: String,
    set_id: Option<i64>,
    title: String,
    student_ids: Option<Vec<i64>>,
    due_at_overridden: bool,
    due_at: Option<NaiveDateTime>,
    unlock_at_overridden: bool,
    unlock_at: Option<NaiveDateTime>,
    lock_at_overridden: bool,
    lock_at: Option<NaiveDateTime>,
    unassign_item: bool,
    /// `Time.zone`, which `fancy_midnight` and `all_day` read.
    zone: CalTz,
}

impl ParsedOverrideInput {
    /// `due_at=`'s `CanvasTime.fancy_midnight` in `Time.zone`.
    fn due_at_fm(&self) -> Option<NaiveDateTime> {
        self.due_at.map(|d| fancy_midnight_in(&self.zone, d))
    }

    /// `lock_at=`'s `CanvasTime.fancy_midnight` in `Time.zone`.
    fn lock_at_fm(&self) -> Option<NaiveDateTime> {
        self.lock_at.map(|d| fancy_midnight_in(&self.zone, d))
    }

    /// The fancy-midnight times the save assigned, which the version records
    /// with Ruby's nanoseconds.
    fn precise(&self) -> Vec<(&'static str, canvas_core::yaml::Value)> {
        let mem = |t: Option<NaiveDateTime>, overridden: bool| {
            t.filter(|_| overridden).map(|d| self.zone.local_to_utc(super::fancy_midnight_mem(self.zone.utc_to_local(d))))
        };
        super::api_crud::precise_times(&[
            ("due_at", mem(self.due_at, self.due_at_overridden)),
            ("lock_at", mem(self.lock_at, self.lock_at_overridden)),
        ])
    }

    /// `Assignment.all_day_interpretation` in `Time.zone`.
    fn all_day(
        &self,
        due_at: Option<NaiveDateTime>,
        was: Option<NaiveDateTime>,
        all_day_was: bool,
        date_was: Option<chrono::NaiveDate>,
    ) -> (bool, Option<chrono::NaiveDate>) {
        let local = |d: NaiveDateTime| self.zone.utc_to_local(d);
        all_day_interpretation(due_at.map(local), was.map(local), all_day_was, date_was)
    }
}

/// `Time.zone` and its `now`, for parsing override dates.
pub(crate) struct ZoneNow {
    pub zone: CalTz,
    pub now: NaiveDateTime,
}

impl ZoneNow {
    /// `set_time_zone`'s zone for this request.
    pub(crate) async fn of(ctx: &crate::ctx::Ctx) -> Result<ZoneNow, Fallback> {
        Ok(ZoneNow { zone: crate::time_parse::request_zone(ctx).await?, now: ctx.clock.now_naive() })
    }
}

/// `CanvasTime.fancy_midnight` for a time held in `zone`.
fn fancy_midnight_in(zone: &CalTz, dt: NaiveDateTime) -> NaiveDateTime {
    zone.local_to_utc(fancy_midnight(zone.utc_to_local(dt)))
}

fn title_from_student_count(n: usize) -> String {
    if n == 0 {
        "No Students".into()
    } else if n == 1 {
        "1 student".into()
    } else {
        format!("{n} students")
    }
}

fn decode_hex_str(hex: &str) -> Option<String> {
    if hex.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let s = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(s, 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

fn parse_sis_lookup(raw: &str, prefixes: &[(&str, &'static str)]) -> Option<(&'static str, String)> {
    let owned;
    let s = if let Some(h) = raw.strip_prefix("hex:") {
        owned = decode_hex_str(h)?;
        owned.as_str()
    } else {
        raw
    };
    for &(prefix, col) in prefixes {
        if let Some(val) = s.strip_prefix(prefix) {
            return Some((col, val.to_string()));
        }
    }
    None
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
            let due: HashMap<i64, Option<NaiveDateTime>> =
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

fn validate_parsed_override_model_map(p: &ParsedOverrideInput, allow_due_at: bool) -> serde_json::Map<String, Value> {
    let mut errors = serde_json::Map::new();
    if p.title.trim().is_empty() {
        errors.insert(
            "title".into(),
            json!([{ "attribute": "title", "type": "blank", "message": "can't be blank" }]),
        );
    } else if p.title.chars().count() > 255 {
        errors.insert(
            "title".into(),
            json!([{ "attribute": "title", "type": "too_long", "message": "is too long (maximum is 255 characters)" }]),
        );
    }
    if p.set_type == "Course" && p.unassign_item {
        let msg = "must be false with set_type Course";
        errors.insert(
            "unassign_item".into(),
            json!([{ "attribute": "unassign_item", "type": msg, "message": msg }]),
        );
    }
    if !allow_due_at && p.due_at.is_some() {
        let msg = "cannot be set for pages, discussions, or files";
        errors.insert(
            "due_at".into(),
            json!([{ "attribute": "due_at", "type": msg, "message": msg }]),
        );
    }
    errors
}

fn validate_parsed_override_model(p: &ParsedOverrideInput, allow_due_at: bool) -> Option<Value> {
    let errors = validate_parsed_override_model_map(p, allow_due_at);
    (!errors.is_empty()).then(|| json!({ "errors": errors }))
}

async fn interpret_override_input(
    pool: &canvas_db::PgPool,
    course_id: i64,
    effective_group_category_id: Option<i64>,
    existing_set_type: Option<&str>,
    existing_title: Option<&str>,
    data_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<ParsedOverrideInput, Vec<String>>, Fallback> {
    let empty_hash = indexmap::IndexMap::new();
    let data = match data_param {
        None | Some(Param::Null) if existing_set_type.is_some() => &empty_hash,
        None | Some(Param::Null) => {
            return Ok(Err(vec!["one of student_ids, group_id, or course_section_id is required".into()]));
        }
        Some(Param::Hash(h)) => h,
        _ => return Ok(Err(vec!["invalid override data".into()])),
    };

    let mut errors: Vec<String> = Vec::new();
    let mut set_type: Option<String> = existing_set_type.map(str::to_string);
    let mut set_id: Option<i64> = None;
    let mut set_name: Option<String> = None;
    let mut student_ids: Option<Vec<i64>> = None;

    if set_type.is_none() && data.get("student_ids").is_some_and(|v| !matches!(v, Param::Null)) {
        set_type = Some("ADHOC".into());
    }

    if set_type.as_deref() == Some("ADHOC") && data.get("student_ids").is_some_and(|v| !matches!(v, Param::Null)) {
        match data.get("student_ids") {
            Some(Param::List(list)) if !list.is_empty() => {
                const STUDENT_SIS: &[(&str, &str)] = &[
                    ("sis_user_id:", "sis_user_id"),
                    ("sis_login_id:", "unique_id"),
                    ("sis_integration_id:", "integration_id"),
                ];
                let mut raw_strs: Vec<String> = Vec::with_capacity(list.len());
                let mut numeric_ids: Vec<i64> = Vec::new();
                let mut sis_entries: Vec<(usize, &'static str, String)> = Vec::new();
                for (idx, item) in list.iter().enumerate() {
                    let s = item.text().unwrap_or("").to_string();
                    if let Some((col, val)) = parse_sis_lookup(&s, STUDENT_SIS) {
                        sis_entries.push((idx, col, val));
                    } else if let Ok(n) = s.parse::<i64>() {
                        numeric_ids.push(n);
                    }
                    raw_strs.push(s);
                }
                let mut sis_resolved: HashMap<usize, i64> = HashMap::new();
                if !sis_entries.is_empty() {
                    let root_acct = canvas_db::page_env_store::course_env(pool, course_id)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?
                        .root_account_id;
                    for (idx, col, val) in sis_entries {
                        if let Some(uid) = store::find_course_student_by_sis(pool, course_id, root_acct, col, &val).await? {
                            sis_resolved.insert(idx, uid);
                        }
                    }
                }
                let found = store::course_all_student_ids(pool, course_id, &numeric_ids).await?;
                let found_set: HashSet<i64> = found.iter().copied().collect();
                let mut bad: Vec<String> = Vec::new();
                let mut uniq: Vec<i64> = Vec::new();
                for (idx, s) in raw_strs.iter().enumerate() {
                    let resolved_uid = if let Some(&uid) = sis_resolved.get(&idx) {
                        Some(uid)
                    } else {
                        s.parse::<i64>().ok().filter(|id| found_set.contains(id))
                    };
                    if let Some(uid) = resolved_uid {
                        if !uniq.contains(&uid) {
                            uniq.push(uid);
                        }
                    } else {
                        bad.push(s.clone());
                    }
                }
                if !bad.is_empty() {
                    let formatted: Vec<String> = bad.iter().map(|b| format!("\"{b}\"")).collect();
                    errors.push(format!("unknown student ids: [{}]", formatted.join(", ")));
                }
                student_ids = Some(uniq);
            }
            other => {
                let repr = match other {
                    Some(Param::List(_)) => "[]".to_string(),
                    Some(p) => format!("{:?}", p.text().unwrap_or("")),
                    None => "nil".to_string(),
                };
                errors.push(format!("invalid student_ids {repr}"));
                student_ids = Some(vec![]);
            }
        }
    }

    if set_type.is_none() && data.get("group_id").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        let raw_gid = data["group_id"].text().unwrap();
        let parsed_gid = raw_gid.parse::<i64>().ok();
        let group_opt = match parsed_gid {
            Some(gid) => store::find_active_group_for_course(pool, gid, Some(course_id)).await?,
            None => None,
        };
        match group_opt {
            Some(g) => {
                if g.non_collaborative {
                    let cenv = canvas_db::page_env_store::course_env(pool, course_id)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?;
                    let chain = canvas_db::page_env_store::account_chain_settings(pool, cenv.account_id).await?;
                    let allow_tags = crate::page::env_helpers::account_inherited_bool(
                        &chain,
                        "allow_assign_to_differentiation_tags",
                        false,
                    );
                    if allow_tags {
                        set_type = Some("Group".into());
                        set_id = Some(g.id);
                        set_name = g.name;
                    } else {
                        errors.push("group_id is not valid".into());
                    }
                } else if effective_group_category_id.is_some()
                    && g.group_category_id == effective_group_category_id
                {
                    set_type = Some("Group".into());
                    set_id = Some(g.id);
                    set_name = g.name;
                } else {
                    errors.push("group_id is not valid".into());
                }
            }
            None => {
                let formatted_gid = match &data["group_id"] {
                    Param::Num(n) => n.clone(),
                    _ => format!("{raw_gid:?}"),
                };
                errors.push(format!("unknown group id {formatted_gid}"));
            }
        }
    }

    if set_type.is_none() && data.get("course_section_id").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        set_type = Some("CourseSection".into());
        let raw_sid = data["course_section_id"].text().unwrap();
        const SECTION_SIS: &[(&str, &str)] = &[
            ("sis_section_id:", "sis_source_id"),
            ("sis_integration_id:", "integration_id"),
        ];
        let sec_opt = if let Some((col, val)) = parse_sis_lookup(raw_sid, SECTION_SIS) {
            let root_acct = canvas_db::page_env_store::course_env(pool, course_id)
                .await?
                .ok_or(Fallback::NOT_FOUND)?
                .root_account_id;
            store::find_active_section_by_sis(pool, Some(course_id), root_acct, col, &val).await?
        } else {
            match raw_sid.parse::<i64>() {
                Ok(sid) => store::find_active_section(pool, sid, Some(course_id)).await?,
                Err(_) => None,
            }
        };
        let can_read_sec = match &sec_opt {
            Some(sec) => perm
                .ask(|p| {
                    p.facts
                        .group_facts
                        .course_sections
                        .get(&sec.id)
                        .is_some_and(|ps| p.grants(ps, Some(UserId(me)), "read"))
                })
                .await?,
            None => false,
        };
        if let (Some(sec), true) = (sec_opt, can_read_sec) {
            set_id = Some(sec.id);
            set_name = Some(sec.name);
        } else {
            let formatted_sid = match &data["course_section_id"] {
                Param::Num(n) => n.clone(),
                _ => format!("{raw_sid:?}"),
            };
            errors.push(format!("unknown section id {formatted_sid}"));
        }
    }

    if set_type.is_none() && data.get("course_id").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        let cenv = canvas_db::page_env_store::course_env(pool, course_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        set_type = Some("Course".into());
        set_id = Some(course_id);
        set_name = cenv.name;
    }

    if set_type.is_none() && data.contains_key("noop_id") {
        // `override.set_id = noop_id`: Switchman `Shard.integral_id_for` accepts strict integers only
        let nid = match data.get("noop_id") {
            None | Some(Param::Null) => None,
            Some(Param::Bool(_)) => None,
            Some(p) => p.text().and_then(|raw| raw.trim().parse::<i64>().ok()),
        };
        set_type = Some("Noop".into());
        set_id = nid;
    }

    if set_type.is_none() && errors.is_empty() {
        errors.push("one of student_ids, group_id, or course_section_id is required".into());
    }

    let parse_ov_date = |field: &str, errs: &mut Vec<String>| -> (bool, Option<NaiveDateTime>) {
        if !data.contains_key(field) {
            return (false, None);
        }
        match data.get(field) {
            None | Some(Param::Null) => (true, None),
            Some(p) => match p.text() {
                None | Some("") => (true, None),
                // `Time.zone.parse(data[field].to_s)`; a raise or nil is invalid
                Some(s) => match crate::time_parse::zone_parse(&tz.zone, s, tz.now).ok().flatten() {
                    Some(dt) => (true, Some(dt)),
                    None => {
                        errs.push(format!("invalid {field} \"{s}\""));
                        (true, None)
                    }
                },
            },
        }
    };

    let (due_at_overridden, due_at) = parse_ov_date("due_at", &mut errors);
    let (unlock_at_overridden, unlock_at) = parse_ov_date("unlock_at", &mut errors);
    let (lock_at_overridden, lock_at) = parse_ov_date("lock_at", &mut errors);

    if !errors.is_empty() {
        return Ok(Err(errors));
    }

    let st = set_type.unwrap();
    let title = if st == "ADHOC" || st == "Noop" {
        if let Some(t) = data.get("title").and_then(Param::text) {
            t.to_string()
        } else if st == "ADHOC" {
            if let Some(ref sids) = student_ids {
                title_from_student_count(sids.len())
            } else if let Some(prev) = existing_title {
                prev.to_string()
            } else {
                "No Title".into()
            }
        } else if let Some(prev) = existing_title {
            prev.to_string()
        } else {
            "No Title".into()
        }
    } else {
        set_name
            .or_else(|| existing_title.map(str::to_string))
            .unwrap_or_else(|| "No Title".into())
    };
    let unassign_item = data.get("unassign_item").is_some_and(param_to_bool);

    Ok(Ok(ParsedOverrideInput {
        set_type: st,
        set_id,
        title,
        student_ids,
        due_at_overridden,
        due_at,
        unlock_at_overridden,
        unlock_at,
        lock_at_overridden,
        lock_at,
        unassign_item,
        zone: tz.zone.clone(),
    }))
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
                .ok_or(Unported("created/updated override not reloaded"))?;
            Ok::<Value, Unported>(Value::Object(av.assignment_override_json(ov)?))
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
                d,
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
            Ok::<(bool, Option<adb::AssignmentOverride>, HashSet<i64>), Unported>((true, found, visible))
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
                    d,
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
            Ok::<(bool, Option<Value>), Unported>((true, Some(Value::Object(av.assignment_override_json(ov)?))))
        })
        .await??;

    if !can_edit {
        return Ok(unauthorized(&call));
    }
    let Some(body) = rendered_before else {
        return Ok(call.error(ApiError::NotFound));
    };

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

/// `AssignmentOverride#destroy`'s rows: its child overrides, then the
/// override and its students, each override versioned, and their smart
/// alerts. `lead` is what the caller assigned before the save
/// ([`DESTROY_LEAD`] here, [`RELOADED_DESTROY_LEAD`] from a model callback).
pub(crate) async fn destroy_override_rows(
    pool: &canvas_db::PgPool,
    ov_id: i64,
    asg_id: i64,
    lead: &[&'static str],
    zone: &CalTz,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let before = override_attrs(pool, ov_id).await?;
    let child_ids = canvas_db::checkpoint_writes::child_override_ids(pool, ov_id).await?;
    let mut child_befores = Vec::with_capacity(child_ids.len());
    for cid in child_ids {
        child_befores.push((cid, override_attrs(pool, cid).await?));
    }
    store::destroy_child_overrides(pool, ov_id, now).await?;
    const CHILD_DESTROY_LEAD: [&str; 5] = ["parent_override_id", "workflow_state", "assignment_version", "quiz_id", "title"];
    for (cid, cbefore) in &child_befores {
        version_override(pool, *cid, Some((cbefore, destroy_lead(&CHILD_DESTROY_LEAD, cbefore))), zone, &[], now).await?;
        canvas_db::checkpoint_writes::delete_override_smart_alert(pool, *cid).await?;
    }
    store::destroy_assignment_override(pool, ov_id, asg_id, now).await?;
    version_override(pool, ov_id, Some((&before, destroy_lead(lead, &before))), zone, &[], now).await?;
    canvas_db::checkpoint_writes::delete_override_smart_alert(pool, ov_id).await?;
    Ok(())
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
                    d,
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
            Ok::<_, Unported>((out, vis_u))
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
                        d,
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

// ---------------------------------------------------------------------------
// Shared `batch_update_assignment_overrides` helper for `api_crud` & `date_details`
// ---------------------------------------------------------------------------

pub(crate) struct PreparedOverrideSync {
    course_id: i64,
    pub(super) to_delete: Vec<i64>,
    pub(super) to_update: Vec<(i64, adb::AssignmentOverride, ParsedOverrideInput)>,
    pub(super) to_create: Vec<ParsedOverrideInput>,
    /// `Time.zone`, which the override versions' times are written in.
    pub(super) zone: CalTz,
}

pub(super) struct PlannedParentOverride {
    pub(super) set_type: String,
    pub(super) set_id: Option<i64>,
    pub(super) student_ids: Vec<i64>,
    pub(super) due_at: Option<NaiveDateTime>,
    pub(super) unlock_at: Option<NaiveDateTime>,
    pub(super) lock_at: Option<NaiveDateTime>,
}

impl PreparedOverrideSync {
    /// What `gather_override_data` reads from the batch: creates and updates
    /// as assigned, deletes as stored. Returns the batch's ids and each row's
    /// `(due_at_overridden, due_at)`.
    pub(super) fn sis_due_rows(&self) -> (Vec<i64>, Vec<(bool, Option<NaiveDateTime>)>) {
        let mut ids: Vec<i64> = self.to_delete.clone();
        let mut rows: Vec<(bool, Option<NaiveDateTime>)> = Vec::new();
        for (id, ex, p) in &self.to_update {
            ids.push(*id);
            rows.push(if p.due_at_overridden { (true, p.due_at) } else { (ex.due_at_overridden, ex.due_at) });
        }
        for p in &self.to_create {
            rows.push((p.due_at_overridden, p.due_at));
        }
        (ids, rows)
    }

    pub(crate) fn affected_count(&self) -> usize {
        self.to_delete.len() + self.to_update.len() + self.to_create.len()
    }

    /// `grading_periods_allow_assignment_overrides_batch_update?`'s refusal for
    /// a user it constrains: the error message, or `None` when allowed.
    pub(super) async fn closed_grading_period_error(
        &self,
        pool: &canvas_db::PgPool,
        periods: &[canvas_db::quizzes_store::GradingPeriodRow],
        now: NaiveDateTime,
    ) -> Result<Option<&'static str>, Fallback> {
        use crate::routes::quizzes::common::date_in_closed_grading_period as closed;
        let assigned = |p: &ParsedOverrideInput| if p.due_at_overridden { p.due_at_fm() } else { None };
        // `can_create_overrides?`
        if self.to_create.iter().any(|p| closed(assigned(p), periods, now)) {
            return Ok(Some("Cannot set override due date to a date within a closed grading period"));
        }
        // `can_update_overrides?`: those whose due date changes (`to_i`)
        let secs = |d: Option<NaiveDateTime>| d.map_or(0, |d| d.and_utc().timestamp());
        let changed: Vec<(Option<NaiveDateTime>, Option<NaiveDateTime>)> = self
            .to_update
            .iter()
            .map(|(_, ex, p)| (ex.due_at, assigned(p)))
            .filter(|(was, is)| secs(*was) != secs(*is))
            .collect();
        if changed.iter().any(|(was, _)| closed(*was, periods, now)) {
            return Ok(Some("Cannot change the due date of an override in a closed grading period"));
        }
        if changed.iter().any(|(_, is)| closed(*is, periods, now)) {
            return Ok(Some("Cannot change an override due date to a date within a closed grading period"));
        }
        // `can_delete_overrides?`
        for id in &self.to_delete {
            let due = canvas_db::assignment_slm::override_due_at(pool, *id).await?;
            if closed(due, periods, now) {
                return Ok(Some("Cannot delete an override with a due date within a closed grading period"));
            }
        }
        Ok(None)
    }

    pub(super) async fn planned_parent_overrides(
        &self,
        pool: &canvas_db::PgPool,
    ) -> Result<Vec<PlannedParentOverride>, Fallback> {
        let mut out = Vec::with_capacity(self.to_update.len() + self.to_create.len());
        for (_, ex, parsed) in &self.to_update {
            let st = ex.set_type.as_deref().unwrap_or(&parsed.set_type).to_string();
            let sids = if st == "ADHOC" {
                let mut list = match &parsed.student_ids {
                    Some(v) => v.clone(),
                    None => adb::override_students(pool, &[ex.id])
                        .await?
                        .into_iter()
                        .map(|r| r.user_id)
                        .collect(),
                };
                list.sort();
                list.dedup();
                list
            } else {
                vec![]
            };
            out.push(PlannedParentOverride {
                set_type: st,
                set_id: ex.set_id.or(parsed.set_id),
                student_ids: sids,
                due_at: if parsed.due_at_overridden {
                    parsed.due_at_fm()
                } else {
                    None
                },
                unlock_at: if parsed.unlock_at_overridden {
                    parsed.unlock_at
                } else {
                    None
                },
                lock_at: if parsed.lock_at_overridden {
                    parsed.lock_at_fm()
                } else {
                    None
                },
            });
        }
        for parsed in &self.to_create {
            let mut sids = parsed.student_ids.clone().unwrap_or_default();
            sids.sort();
            sids.dedup();
            out.push(PlannedParentOverride {
                set_type: parsed.set_type.clone(),
                set_id: parsed.set_id,
                student_ids: sids,
                due_at: if parsed.due_at_overridden {
                    parsed.due_at_fm()
                } else {
                    None
                },
                unlock_at: if parsed.unlock_at_overridden {
                    parsed.unlock_at
                } else {
                    None
                },
                lock_at: if parsed.lock_at_overridden {
                    parsed.lock_at_fm()
                } else {
                    None
                },
            });
        }
        Ok(out)
    }
}

/// Format an `AssignmentOverride` validation error JSON (`{"errors": {...}}`) as
/// `update_api_assignment`'s `rescue ActiveRecord::RecordInvalid => e; assignment.errors.add("invalid_record", e)`.
pub(super) fn invalid_record_errors_from_override_json(err_json: &Value) -> Value {
    fn human_attr(attr: &str) -> &'static str {
        match attr {
            "set_id" => "Set",
            "due_at" => "Due at",
            "unlock_at" => "Unlock at",
            "lock_at" => "Lock at",
            "title" => "Title",
            "assignment_override_students" => "Assignment override students",
            "base" => "",
            _ => "",
        }
    }
    let mut parts: Vec<String> = Vec::new();
    let mut base_entries: Vec<Value> = Vec::new();
    match err_json.get("errors") {
        Some(Value::Array(arr)) => {
            for item in arr {
                let msg = item
                    .as_str()
                    .or_else(|| item.get("message").and_then(Value::as_str));
                if let Some(m) = msg {
                    parts.push(m.to_string());
                    base_entries.push(json!({
                        "attribute": Value::Null,
                        "message": m,
                        "type": m,
                    }));
                }
            }
        }
        Some(Value::Object(map)) => {
            for (attr, vals) in map {
                let human = human_attr(attr);
                if let Some(arr) = vals.as_array() {
                    for item in arr {
                        if let Some(msg) = item.get("message").and_then(Value::as_str) {
                            if human.is_empty() {
                                parts.push(msg.to_string());
                            } else {
                                parts.push(format!("{human} {msg}"));
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    let inv = format!("Validation failed: {}", parts.join(", "));
    let mut errors = serde_json::Map::new();
    if !base_entries.is_empty() {
        errors.insert("base".into(), Value::Array(base_entries));
    }
    errors.insert(
        "invalid_record".into(),
        json!([{
            "attribute": "invalid_record",
            "message": inv,
            "type": inv,
        }]),
    );
    json!({ "errors": errors })
}

/// Read-only validation and planning for `assignment_overrides` batch sync
/// (`prepare_assignment_overrides_for_batch_update`) for an assignment, returning
/// `Ok(Err(err_json))` on validation failure instead of falling back.
#[allow(clippy::too_many_arguments)]
pub(super) async fn try_prepare_sync_assignment_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg: &store::AssignmentWriteMeta,
    effective_group_category_id: Option<i64>,
    allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    let existing = store::all_active_overrides_for_assignment(pool, asg.id).await?;
    prepare_sync_object_overrides_inner(
        pool,
        course_id,
        existing,
        effective_group_category_id,
        true,
        allow_peer_review_children,
        raw_param,
        perm,
        me,
        tz,
    )
    .await
}

/// Read-only validation and planning for `assignment_overrides` batch sync
/// (`prepare_assignment_overrides_for_batch_update`) for any learning object.
#[allow(clippy::too_many_arguments)]
pub(super) async fn try_prepare_sync_object_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    existing: Vec<adb::AssignmentOverride>,
    effective_group_category_id: Option<i64>,
    allow_due_at: bool,
    allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    prepare_sync_object_overrides_inner(
        pool,
        course_id,
        existing,
        effective_group_category_id,
        allow_due_at,
        allow_peer_review_children,
        raw_param,
        perm,
        me,
        tz,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn prepare_sync_object_overrides_inner(
    pool: &canvas_db::PgPool,
    course_id: i64,
    existing: Vec<adb::AssignmentOverride>,
    effective_group_category_id: Option<i64>,
    allow_due_at: bool,
    _allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    // `pull_overrides_from_params`: non-array treated as empty list
    let items = deserialize_overrides_param(raw_param).unwrap_or_default();

    if items.is_empty() && existing.is_empty() {
        return Ok(Ok(PreparedOverrideSync {
            course_id,
            to_delete: vec![],
            to_update: vec![],
            to_create: vec![],
            zone: tz.zone.clone(),
        }));
    }

    let limited_vis = store::user_has_limited_section_visibility(pool, course_id, me).await?;
    let (visible_sections, visible_students): (Option<HashSet<i64>>, Option<Vec<i64>>) = if limited_vis {
        let vis_rows = canvas_db::gradebook_rows::user_course_visibilities(pool, course_id, me).await?;
        let sec_set: HashSet<i64> = vis_rows.iter().map(|v| v.course_section_id).collect();
        let vis = canvas_db::gradebook_rows::EnrollmentVisibilityFilter::from_rights(me, &vis_rows, true, true);
        let stu_ids = canvas_db::gradebook_rows::visible_student_user_ids(pool, course_id, true, true, &vis).await?;
        (Some(sec_set), Some(stu_ids))
    } else {
        (None, None)
    };

    // Collect requested IDs and split existing into keep vs delete.
    let mut keep_ids: HashSet<i64> = HashSet::new();
    for item in &items {
        let Param::Hash(h) = item else {
            continue;
        };
        if let Some(id) = h
            .get("id")
            .and_then(Param::text)
            .and_then(|s| s.parse::<i64>().ok())
        {
            keep_ids.insert(id);
        }
    }

    let mut existing_by_id: HashMap<i64, adb::AssignmentOverride> = HashMap::new();
    let mut to_delete: Vec<i64> = Vec::new();
    for ov in existing {
        if ov.context_module_id.is_some() {
            // `learning_object.assignment_overrides` only mutates direct overrides, never module overrides.
            continue;
        }
        if let Some(ref vis_secs) = visible_sections {
            if ov.set_type.as_deref() == Some("CourseSection") {
                if ov.set_id.is_none_or(|sid| !vis_secs.contains(&sid)) {
                    continue;
                }
            } else if ov.set_type.as_deref() == Some("ADHOC") {
                if let Some(ref vis_stus) = visible_students {
                    let existing_stus = adb::override_students(pool, &[ov.id]).await?;
                    if !existing_stus.iter().any(|r| vis_stus.contains(&r.user_id)) {
                        continue;
                    }
                }
            }
        }
        if keep_ids.contains(&ov.id) {
            existing_by_id.insert(ov.id, ov);
        } else {
            to_delete.push(ov.id);
        }
    }

    let mut to_update: Vec<(i64, adb::AssignmentOverride, ParsedOverrideInput)> = Vec::new();
    let mut to_create: Vec<ParsedOverrideInput> = Vec::new();
    let mut seen_sets: HashSet<(String, i64)> = HashSet::new();
    let mut seen_adhoc_students: HashSet<i64> = HashSet::new();
    let mut seen_existing_ids: HashSet<i64> = HashSet::new();

    for item in &items {
        let Param::Hash(h) = item else {
            continue;
        };
        let req_id = h
            .get("id")
            .and_then(Param::text)
            .and_then(|s| s.parse::<i64>().ok());
        let matched = req_id.and_then(|id| {
            if seen_existing_ids.insert(id) {
                existing_by_id.get(&id).cloned()
            } else {
                None
            }
        });

        let mut parsed = match interpret_override_input(
            pool,
            course_id,
            effective_group_category_id,
            matched.as_ref().and_then(|o| o.set_type.as_deref()),
            matched.as_ref().map(|o| o.title.as_str()),
            Some(*item),
            perm,
            me,
            tz,
        )
        .await?
        {
            Ok(p) => p,
            Err(errs) => return Ok(Err(json!({ "errors": errs }))),
        };

        // Preserve invisible students on section-limited ADHOC override updates.
        if let (Some(ex), Some(vis_stus)) = (&matched, &visible_students) {
            if parsed.set_type == "ADHOC" {
                if let Some(ref mut sids) = parsed.student_ids {
                    let invis = store::invisible_adhoc_override_students(pool, ex.id, vis_stus).await?;
                    for uid in invis {
                        if !sids.contains(&uid) {
                            sids.push(uid);
                        }
                    }
                    if h.get("title").and_then(Param::text).is_none() {
                        parsed.title = title_from_student_count(sids.len());
                    }
                }
            }
        }

        if let Some(err_json) = validate_parsed_override_model(&parsed, allow_due_at) {
            return Ok(Err(err_json));
        }

        // Check duplicate set_type + set_id across final set of overrides
        let eff_set_id = parsed.set_id.or_else(|| matched.as_ref().and_then(|o| o.set_id));
        if matches!(parsed.set_type.as_str(), "CourseSection" | "Group" | "Course") {
            if let Some(sid) = eff_set_id {
                if !seen_sets.insert((parsed.set_type.clone(), sid)) {
                    return Ok(Err(json!({ "errors": { "set_id": [{ "attribute": "set_id", "message": "has already been taken", "type": "taken" }] } })));
                }
            }
        }
        if parsed.set_type == "ADHOC" {
            let sids = match &parsed.student_ids {
                Some(list) => list.clone(),
                None => {
                    if let Some(ref ex) = matched {
                        adb::override_students(pool, &[ex.id])
                            .await?
                            .into_iter()
                            .map(|r| r.user_id)
                            .collect()
                    } else {
                        vec![]
                    }
                }
            };
            if sids.is_empty() {
                let msg = "must have at least one student";
                return Ok(Err(json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": msg, "type": msg }] } })));
            }
            for uid in sids {
                if !seen_adhoc_students.insert(uid) {
                    return Ok(Err(json!({ "errors": { "assignment_override_students": [{ "attribute": "assignment_override_students", "message": "already belongs to an assignment override", "type": "taken" }] } })));
                }
            }
        }

        match matched {
            Some(ex) => to_update.push((ex.id, ex, parsed)),
            None => to_create.push(parsed),
        }
    }

    Ok(Ok(PreparedOverrideSync {
        course_id,
        to_delete,
        to_update,
        to_create,
        zone: tz.zone.clone(),
    }))
}

/// Apply a validated [`PreparedOverrideSync`] for any learning object (`Assignment`, `Quiz`, `WikiPage`, `DiscussionTopic`, `Attachment`).
pub(super) async fn apply_sync_object_overrides(
    pool: &canvas_db::PgPool,
    root_account_id: Option<i64>,
    target: store::OverrideObjectTarget,
    plan: &PreparedOverrideSync,
    now: NaiveDateTime,
) -> Result<(usize, Vec<OverrideSave>), Fallback> {
    if plan.affected_count() == 0 {
        return Ok((0, vec![]));
    }
    // AssignmentOverride#update_due_date_smart_alerts runs for published
    // assignments in an active course when the cached due date changes.
    let alert_root = match target {
        store::OverrideObjectTarget::Assignment { id, .. }
            if canvas_db::checkpoint_writes::assignment_workflow_state(pool, id).await?.as_deref() == Some("published")
                && canvas_db::quizzes_store::course_active_now(pool, plan.course_id, now).await? => root_account_id,
        _ => None,
    };
    let mut saves = Vec::new();

    // `perform_batch_update_assignment_overrides` saves each override, so each
    // destroy, update and create writes a version
    for &del_id in &plan.to_delete {
        let before = override_attrs(pool, del_id).await?;
        store::destroy_child_overrides(pool, del_id, now).await?;
        store::destroy_override_and_peer_review_children(pool, del_id, now).await?;
        let lead = destroy_lead(&DESTROY_LEAD, &before);
        saves.push(OverrideSave { id: del_id, before: Some((before, lead)), zone: plan.zone.clone(), precise: vec![] });
    }

    for (ov_id, ex, parsed) in &plan.to_update {
        let due_at = parsed.due_at_fm();
        let lock_at = parsed.lock_at_fm();
        let (all_day, all_day_date) = if parsed.due_at_overridden {
            let (ad, add) = parsed.all_day(
                due_at,
                ex.due_at,
                ex.all_day.unwrap_or(false),
                ex.all_day_date,
            );
            (Some(ad), add)
        } else {
            (Some(false), None)
        };
        let before = override_attrs(pool, *ov_id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        store::update_object_override(
            pool,
            *ov_id,
            &store::ObjectOverrideWrite {
                target,
                root_account_id,
                set_type: ex.set_type.as_deref().unwrap_or(&parsed.set_type),
                set_id: ex.set_id,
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
        if let Some(root) = alert_root
            && (ex.due_at_overridden != parsed.due_at_overridden || (parsed.due_at_overridden && ex.due_at != due_at))
        {
            store::sync_due_date_smart_alert_for_type(pool, "AssignmentOverride", *ov_id, root, due_at, now).await?;
        }
        saves.push(OverrideSave { id: *ov_id, before: Some((before, &DATES_LEAD[..])), zone: plan.zone.clone(), precise: parsed.precise() });
    }

    for parsed in &plan.to_create {
        let due_at = parsed.due_at_fm();
        let lock_at = parsed.lock_at_fm();
        let (all_day, all_day_date) = if parsed.due_at_overridden {
            let (ad, add) = parsed.all_day(due_at, None, false, None);
            (Some(ad), add)
        } else {
            (Some(false), None)
        };
        let created = store::create_object_override(
            pool,
            &store::ObjectOverrideWrite {
                target,
                root_account_id,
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
        if let Some(root) = alert_root {
            store::sync_due_date_smart_alert_for_type(pool, "AssignmentOverride", created.id, root, due_at, now).await?;
        }
        saves.push(OverrideSave { id: created.id, before: None, zone: plan.zone.clone(), precise: parsed.precise() });
    }

    store::touch_override_object(pool, target, now).await?;
    Ok((plan.affected_count(), saves))
}

/// Read-only validation and planning for `assignment_overrides` batch sync on an Assignment.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare_sync_assignment_overrides(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg: &store::AssignmentWriteMeta,
    effective_group_category_id: Option<i64>,
    allow_peer_review_children: bool,
    raw_param: Option<&Param>,
    perm: &mut CwPerm<'_>,
    me: i64,
    tz: &ZoneNow,
) -> Result<Result<PreparedOverrideSync, Value>, Fallback> {
    let plan = try_prepare_sync_assignment_overrides(
        pool,
        course_id,
        asg,
        effective_group_category_id,
        allow_peer_review_children,
        raw_param,
        perm,
        me,
        tz,
    )
    .await?;
    Ok(plan.map_err(|validation| invalid_record_errors_from_override_json(&validation)))
}

/// Apply a validated [`PreparedOverrideSync`] (delete -> update -> create -> touch assignment).
pub(crate) async fn apply_sync_assignment_overrides(
    pool: &canvas_db::PgPool,
    course_root_account_id: i64,
    asg_id: i64,
    asg_version: i32,
    asg_root_account_id: Option<i64>,
    plan: &PreparedOverrideSync,
    now: NaiveDateTime,
) -> Result<usize, Fallback> {
    if plan.affected_count() == 0 {
        return Ok(0);
    }
    let root_acct = asg_root_account_id.or(Some(course_root_account_id));
    let quiz_info = store::find_quiz_for_assignment(pool, asg_id).await?;
    let target = store::OverrideObjectTarget::Assignment {
        id: asg_id,
        version: asg_version,
        quiz_id: quiz_info.map(|(qid, _)| qid),
        quiz_version: quiz_info.map(|(_, qv)| qv),
    };
    // the caller versions these from `override_stamps`
    Ok(apply_sync_object_overrides(pool, root_acct, target, plan, now).await?.0)
}

async fn override_attrs(pool: &canvas_db::PgPool, id: i64) -> Result<av::RowAttrs, Fallback> {
    // an override row versions every column; only a database error fails here
    av::load_override_attrs(pool, id).await.map_err(crate::api::Fallback::after_write)
}

/// An override a batch saved, with its attributes before the save (none for a
/// create) and what the save assigned first. [`write_override_versions`]
/// versions it once the caller's own writes to it are done.
pub(super) struct OverrideSave {
    pub(super) id: i64,
    before: Option<(av::RowAttrs, &'static [&'static str])>,
    zone: CalTz,
    precise: Vec<(&'static str, canvas_core::yaml::Value)>,
}

pub(super) async fn write_override_versions(
    pool: &canvas_db::PgPool,
    saves: &[OverrideSave],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    for s in saves {
        version_override(pool, s.id, s.before.as_ref().map(|(b, lead)| (b, *lead)), &s.zone, &s.precise, now).await?;
    }
    Ok(())
}

/// What `destroy` assigns before its save, in order.
const DESTROY_LEAD: [&str; 6] = ["assignment_id", "set_type", "workflow_state", "assignment_version", "quiz_id", "title"];

/// [`DESTROY_LEAD`] for an override a model callback loads and destroys
/// (`destroy_if_empty_set`, `CoursePacing::RemoveOverridesService`), which
/// reads neither `assignment_id` nor `set_type` first.
pub(crate) const RELOADED_DESTROY_LEAD: [&str; 4] = ["workflow_state", "assignment_version", "quiz_id", "title"];

/// `default_values`' `set_title_if_needed` on a destroy assigns `title` unless
/// an ADHOC override (its students already gone) keeps the title it has.
fn destroy_lead<'a>(lead: &'a [&'static str], before: &av::RowAttrs) -> &'a [&'static str] {
    use canvas_core::yaml::Value as Y;
    let adhoc = matches!(before.get("set_type"), Some(Y::Str(t)) if t == "ADHOC");
    let titled = matches!(before.get("title"), Some(Y::Str(_)));
    if adhoc && titled { &lead[..lead.len() - 1] } else { lead }
}

/// What `interpret_assignment_override_data` assigns, in order.
const DATES_LEAD: [&str; 10] = [
    "assignment_id",
    "set_type",
    "due_at_overridden",
    "due_at",
    "all_day",
    "all_day_date",
    "unlock_at_overridden",
    "unlock_at",
    "lock_at_overridden",
    "lock_at",
];

/// `AssignmentOverride`'s `simply_versioned keep: 10`: a version on create,
/// and on a save that changed more than `updated_at`.
pub(crate) async fn version_override(
    pool: &canvas_db::PgPool,
    id: i64,
    before: Option<(&av::RowAttrs, &[&str])>,
    zone: &CalTz,
    precise: &[(&str, canvas_core::yaml::Value)],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let mut after = override_attrs(pool, id).await?;
    if before.is_some_and(|(b, _)| b.same_except_updated_at(&after)) {
        return Ok(());
    }
    for (k, v) in precise {
        after.set(k, v.clone());
    }
    if !zone.is_utc() {
        after.in_zone(&zone.iana, |t| zone.utc_to_local(t));
    }
    let body = match before {
        None => after.new_record_version_yaml(),
        // the attributes the save touched first lead the yaml
        Some((_, lead)) => after.version_yaml(lead),
    };
    let mut tx = pool.begin().await?;
    av::insert_typed_version(&mut tx, "AssignmentOverride", id, &body, av::OVERRIDE_KEEP, now).await?;
    tx.commit().await?;
    Ok(())
}
