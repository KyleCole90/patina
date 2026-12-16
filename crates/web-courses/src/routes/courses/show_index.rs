//! `CoursesController#show` (API), `#index` (API), and `#user_index` (API).

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::courses_rows::{self as cdb, UserCourseEnrollment};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, ProjectionError};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::courses::settings::{english_context_full, param_to_bool, resolve_inherited_bool};
use crate::routes::courses::{
    Outcome, Perm, accept_language, apply_test_mode_default_tz, english, find_course_full,
    require_user, ruby_array, strip_json, unauthorized, view,
};

pub async fn api_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| api_show_action(call, None, id, lang)).await
}

pub async fn api_account_show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        api_show_action(call, Some(account_id), id, lang)
    })
    .await
}

pub async fn api_index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| api_index_action(call, lang)).await
}

pub async fn api_user_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| api_user_index_action(call, user_id, lang)).await
}

// ============================================================================
// `GET /api/v1/courses/:id` and `GET /api/v1/accounts/:account_id/courses/:id`
// ============================================================================

async fn api_show_action(
    call: Call,
    raw_account: Option<String>,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    let mut includes = ruby_array(params, "include").unwrap_or_default();
    let include_all = includes.iter().any(|i| i == "all_courses");
    let include_observed = includes.iter().any(|i| i == "observed_users");
    includes.retain(|i| i != "all_courses");

    // If account_id is given, validate Account.active first
    let account_id = if let Some(raw_acct) = raw_account {
        let Some(gid) = crate::api::find::account_id(&call.ctx, &raw_acct).await?.map(GlobalId) else {
            return Ok(call.error(ApiError::NotFound));
        };
        let chain = cdb::account_chain(pool, gid.0).await?;
        let Some(acct) = chain.first() else {
            return Ok(call.error(ApiError::NotFound));
        };
        if acct.workflow_state == "deleted" {
            return Ok(call.error(ApiError::NotFound));
        }
        Some(gid.0)
    } else {
        None
    };

    let clean_id = strip_json(&raw_id);
    // `api_find(scope.not_deleted, params[:id])`: no token exception here
    let course = match find_course_full(&call, clean_id, true).await? {
        Ok(c) if c.workflow_state == "deleted" && !include_all => return Ok(call.error(ApiError::NotFound)),
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if let Some(acct_id) = account_id {
        if !cdb::course_in_account(pool, acct_id, course.id).await? {
            return Ok(call.error(ApiError::NotFound));
        }
    }
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let mut enrollment_ids = Vec::new();
    if let Some(uid) = me {
        let cur = cdb::course_current_enrollments_for_user(pool, course.id, uid).await?;
        let mut observed_uids = Vec::new();
        for (eid, kind, assoc) in cur {
            enrollment_ids.push(eid);
            if kind == "ObserverEnrollment" {
                if let Some(a) = assoc {
                    observed_uids.push(a);
                }
            }
        }
        if include_observed && !observed_uids.is_empty() {
            let obs = cdb::observed_enrollments_in_course(pool, course.id, &observed_uids).await?;
            enrollment_ids.extend(obs);
        }
    }

    crate::after_write::note_context("Course", course.id);
    includes.push("hide_final_grades".into());

    let need = Need {
        course: Some(course.id),
        enrollments: enrollment_ids.clone(),
        course_json: vec![course.id],
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_default_tz(&call, &mut rows);
    super::load_final_grades_override(&call, &mut rows).await?;
    super::load_course_json_flags(&call, &mut rows, &includes).await?;
    // `needs_grading_count` when an enrollment is a participating instructor's
    if includes.iter().any(|i| i == "needs_grading_count") {
        let states = cdb::enrollment_participation(pool, &enrollment_ids).await?;
        let instructor = states.iter().any(|(kind, state, restricted)| {
            matches!(kind.as_str(), "TeacherEnrollment" | "TaEnrollment")
                && state.as_deref() == Some("active")
                && *restricted != Some(true)
        });
        let count = match me {
            Some(uid) if instructor => Some(needs_grading_total(pool, course.id, uid).await?),
            _ => None,
        };
        rows.course_needs_grading = Some(HashMap::from([(course.id, count)]));
    }
    if includes.iter().any(|i| i == "tabs") {
        if let Some(full) = cdb::course_by_id(pool, course.id).await? {
            if let Some(tabs) = super::tabs::course_tabs_values(&call, &full).await? {
                rows.course_tabs.insert(course.id, Value::Array(tabs));
            }
        }
    }
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;

    let body = if includes.iter().any(|i| i == "access_restricted_by_date")
        && canvas_db::serializer_course_rows::all_inactive(pool, &enrollment_ids).await?
        && !perm.ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read_as_admin")).await?
    {
        json!({ "id": course.id, "access_restricted_by_date": true })
    } else {
        let mut extras = super::course_extras(&call, &mut rows, &includes, &[course.id], me).await?;
        includes.retain(|s| !matches!(s.as_str(), "post_manually" | "favorites" | "passback_status"));
        let mut body = perm
            .ask(|p| {
                let v = view(&call, p, &rows);
                v.course_json(&CourseArgs {
                    course: course.id,
                    includes: &includes,
                    enrollments: Some(&enrollment_ids),
                    prefer_friendly_name: true,
                })
            })
            .await??;

        body.extend(extras.remove(&course.id).unwrap_or_default());
        if includes.iter().any(|i| i == "course_progress") && let Some(uid) = me {
            body.insert("course_progress".into(), super::misc::course_progress_with_preload(&call, course.id, uid, false).await?);
        }
        Value::Object(body)
    };
    // `log_asset_access` on courses#show, once no Fallback can follow
    if let Some(uid) = me {
        let membership_type = cdb::first_course_enrollment_type(pool, course.id, uid).await?;
        let _ = cdb::log_course_asset_access(
            pool,
            uid,
            course.id,
            course.root_account_id,
            &format!("home:course_{}", GlobalId(course.id).local()),
            "home",
            "other",
            // `@context_membership.class.to_s`: "NilClass" without one
            Some(membership_type.as_deref().unwrap_or("NilClass")),
            course.name.as_deref(),
            call.ctx.clock.now_naive(),
        )
        .await;
    }

    Ok(call.json(body))
}

/// `Assignments::NeedsGradingCountQuery` summed over the course's active
/// assignments, limited to the viewer's sections when every visibility is
/// section-limited.
async fn needs_grading_total(pool: &canvas_db::PgPool, cid: i64, viewer: i64) -> Result<i64, Fallback> {
    use canvas_db::serializer_assignment_rows as adb;
    let mut vis = canvas_db::serializer_rows::visibilities(pool, cid, viewer).await?;
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let vis_secs = (!vis.is_empty() && vis.iter().all(|v| v.1)).then(|| vis.into_iter().map(|v| v.0).collect::<Vec<_>>());
    let asgs = canvas_db::courses_self_enroll::course_grading_assignments(pool, cid).await?;
    let moderated: Vec<i64> = asgs.iter().filter(|a| a.1).map(|a| a.0).collect();
    let subs: Vec<i64> = asgs.iter().filter(|a| !a.1 && a.2).map(|a| a.0).collect();
    let normal: Vec<i64> = asgs.iter().filter(|a| !a.1 && !a.2).map(|a| a.0).collect();
    let sum = |rows: Vec<(i64, i64)>| rows.iter().map(|(_, c)| c).sum::<i64>();
    Ok(sum(adb::needs_grading_counts(pool, cid, &normal, vis_secs.as_deref()).await?)
        + sum(adb::needs_grading_counts_for_sub_assignments(pool, cid, &subs, vis_secs.as_deref()).await?)
        + sum(adb::needs_moderated_grading_counts(pool, cid, &moderated, viewer, vis_secs.as_deref()).await?))
}

// ============================================================================
// `GET /api/v1/courses` and `GET /api/v1/users/:user_id/courses`
// ============================================================================

async fn api_index_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    courses_for_user_response(&call, me, "/api/v1/courses").await
}

async fn api_user_index_action(call: Call, raw_user: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    let target_uid = if raw_user == "self" {
        me
    } else {
        match crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), &raw_user).await? {
            Some(id) if cdb::user_exists(pool, id).await? => id,
            _ => return Ok(call.error(ApiError::NotFound)),
        }
    };

    if target_uid != me {
        let target_accounts = cdb::user_associated_account_ids(pool, target_uid).await?;
        let mut scope = GroupScope {
            users: vec![UserId(me), UserId(target_uid)],
            accounts: target_accounts.iter().copied().map(AccountId).collect(),
            ..Default::default()
        };
        scope.accounts.push(AccountId(call.ctx.domain_root_account.id));
        let mut perm = Perm::load(&call, &scope).await?;
        let allowed = perm
            .ask(|p| {
                let u = &p.facts.users[&UserId(target_uid)];
                if p.grants(u, Some(UserId(me)), "read") {
                    return true;
                }
                const ACCEPTABLE: &[&str] = &[
                    "read_roster",
                    "manage_students",
                    "allow_course_admin_actions",
                    "temporary_enrollments_add",
                    "temporary_enrollments_edit",
                    "temporary_enrollments_delete",
                ];
                target_accounts.iter().any(|aid| {
                    p.facts.accounts.get(&AccountId(*aid)).is_some_and(|a| {
                        ACCEPTABLE.iter().any(|r| p.grants(a, Some(UserId(me)), r))
                    })
                })
            })
            .await?;
        if !allowed {
            return Ok(unauthorized(&call));
        }
    }

    let path = format!("/api/v1/users/{target_uid}/courses");
    courses_for_user_response(&call, target_uid, &path).await
}

async fn courses_for_user_response(call: &Call, subject_user_id: i64, paginate_path: &str) -> Outcome {
    let params = &call.params;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);

    // Check unported params / includes up front
    let teacher_limit = params
        .get("teacher_limit")
        .filter(|s| !s.is_empty())
        .map(api::paginate::ruby_to_i);
    let mut includes = ruby_array(params, "include").unwrap_or_default();
    includes.retain(|i| i != "permissions");
    let include_observed = includes.iter().any(|i| i == "observed_users");
    let all_enrollments = cdb::user_all_course_enrollments(pool, subject_user_id).await?;
    let state_param = ruby_array(params, "state");
    let enrollment_state_param = params.get("enrollment_state");

    let mut filtered: Vec<UserCourseEnrollment> = if let Some(raw_states) = &state_param {
        let mut expanded = Vec::new();
        for s in raw_states {
            match s.as_str() {
                "unpublished" => {
                    expanded.push("created");
                    expanded.push("claimed");
                }
                "current_and_concluded" => {
                    expanded.push("available");
                    expanded.push("completed");
                }
                other => expanded.push(other),
            }
        }
        all_enrollments
            .into_iter()
            .filter(|e| {
                // Enrollment::QueryBuilder matching for `params[:state]`
                let state_ok = expanded.iter().any(|&st| {
                    if e.course_workflow_state != st {
                        return false;
                    }
                    let strict = !matches!(st, "created" | "claimed" | "completed");
                    match st {
                        "available" => {
                            e.workflow_state == "active" || e.workflow_state == "invited"
                        }
                        "created" | "claimed" => {
                            if strict {
                                is_admin_or_sv(&e.kind)
                                    && matches!(e.workflow_state.as_str(), "active" | "invited")
                            } else {
                                matches!(
                                    e.workflow_state.as_str(),
                                    "active" | "invited" | "creation_pending"
                                )
                            }
                        }
                        "completed" => {
                            matches!(e.workflow_state.as_str(), "active" | "completed")
                        }
                        "deleted" => e.workflow_state == "deleted",
                        _ => false,
                    }
                });
                if !state_ok {
                    return false;
                }
                match enrollment_state_param {
                    Some("active") => {
                        e.state_based_on_date.as_deref() == Some("active")
                            && e.restricted_access != Some(true)
                    }
                    Some("invited_or_pending") => matches!(
                        e.state_based_on_date.as_deref(),
                        Some("invited" | "pending_invited" | "pending_active")
                    ),
                    Some("completed") => e.state_based_on_date.as_deref() == Some("completed"),
                    _ => true,
                }
            })
            .collect()
    } else if enrollment_state_param == Some("active") {
        // `participating_enrollments` = `current.active_by_date`
        all_enrollments
            .into_iter()
            .filter(|e| {
                is_current_enrollment(e)
                    && e.state_based_on_date.as_deref() == Some("active")
                    && e.restricted_access != Some(true)
            })
            .collect()
    } else {
        // `cached_currentish_enrollments` = `current_and_invited`
        let mut list: Vec<UserCourseEnrollment> = all_enrollments
            .into_iter()
            .filter(|e| is_current_or_invited_enrollment(e))
            .collect();
        list.extend(cdb::user_course_enrollments(pool, subject_user_id, true).await?);
        if let Some(es) = enrollment_state_param {
            match es {
                "invited_or_pending" => {
                    list.retain(|e| {
                        matches!(e.workflow_state.as_str(), "invited" | "active")
                            && matches!(
                                e.state_based_on_date.as_deref(),
                                Some("invited" | "pending_invited" | "pending_active")
                            )
                    });
                }
                "completed" => {
                    list.retain(|e| e.state_based_on_date.as_deref() == Some("completed"));
                }
                _ => {}
            }
        }
        list
    };

    if include_observed {
        let filter_obs_uid: Option<i64> = match params.get("observed_user_id") {
            Some(s) => Some(s.parse().unwrap_or(-1)),
            None => None,
        };
        let mut obs_cids = Vec::new();
        let mut obs_uids = Vec::new();
        for e in &filtered {
            if e.kind == "ObserverEnrollment" {
                if let Some(auid) = e.associated_user_id {
                    if filter_obs_uid.is_none_or(|want| want == auid) {
                        obs_cids.push(e.course_id);
                        obs_uids.push(auid);
                    }
                }
            }
        }
        if !obs_cids.is_empty() {
            let obs_enrolls = cdb::observed_student_course_enrollments(
                pool,
                &obs_cids,
                &obs_uids,
                enrollment_state_param == Some("active"),
            )
            .await?;
            filtered.extend(obs_enrolls);
        }
    }

    // Role / type filters
    if let Some(role_name) = params.get("enrollment_role") {
        filtered.retain(|e| e.role_name == role_name);
    } else if let Some(role_id_str) = params.get("enrollment_role_id") {
        let rid: i64 = role_id_str.parse().unwrap_or(-1);
        filtered.retain(|e| e.role_id == rid);
    } else if let Some(etype) = params.get("enrollment_type") {
        let mut chars = etype.chars();
        let cap = chars.next().map_or(String::new(), |c| {
            c.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
        });
        let target = format!("{cap}Enrollment");
        filtered.retain(|e| e.kind == target);
    }

    // Domain / root account filter
    if param_to_bool(params.value("current_domain_only"))? {
        filtered.retain(|e| e.root_account_id == call.ctx.domain_root_account.id);
    } else if let Some(raw_ra) = params.get("root_account_id") {
        // `api_find_all(Account, [id]).take`, `Enrollment.none` when it finds nothing
        let ra = crate::api::find::account_id(&call.ctx, raw_ra).await?;
        filtered.retain(|e| Some(e.root_account_id) == ra);
    }

    // Honor `restrict_future_listing?` when `params[:state]` is set and `enrollment_state` is not active/completed
    if state_param.is_some()
        && !matches!(enrollment_state_param, Some("active" | "completed"))
    {
        let acct_ids: HashSet<i64> = filtered.iter().map(|e| e.course_account_id).collect();
        let mut restricted_accounts = HashSet::new();
        for aid in acct_ids {
            let chain = cdb::account_chain(pool, aid).await?;
            if resolve_inherited_bool(&chain, "restrict_student_future_listing", false)?.0 {
                restricted_accounts.insert(aid);
            }
        }
        if !restricted_accounts.is_empty() {
            filtered.retain(|e| {
                let pending = matches!(
                    e.state_based_on_date.as_deref(),
                    Some("pending_active" | "pending_invited")
                );
                let is_admin = matches!(
                    e.kind.as_str(),
                    "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                );
                let unpublished = matches!(e.course_workflow_state.as_str(), "created" | "claimed");
                !(pending
                    && (e.restricted_access == Some(true) || (!is_admin && unpublished))
                    && restricted_accounts.contains(&e.course_account_id))
            });
        }
    }

    // `exclude_blueprint_courses`
    if !filtered.is_empty() && param_to_bool(params.value("exclude_blueprint_courses"))? {
        let cids: Vec<i64> = filtered.iter().map(|e| e.course_id).collect();
        let mcs: HashSet<i64> = cdb::master_course_ids(pool, &cids).await?.into_iter().collect();
        filtered.retain(|e| !mcs.contains(&e.course_id));
    }

    // `homeroom`
    if param_to_bool(params.value("homeroom"))? {
        filtered.retain(|e| e.course_homeroom);
    }

    // `account_id`
    if let Some(raw_aid) = params.get("account_id") {
        // `api_find(Account.active, params[:account_id])`
        let Some(aid) = crate::api::find::account_id(&call.ctx, raw_aid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let chain = cdb::account_chain(pool, aid).await?;
        if chain.first().is_none_or(|a| a.workflow_state == "deleted") {
            return Ok(call.error(ApiError::NotFound));
        }
        filtered.retain(|e| e.course_account_id == aid);
    }

    // Group by course_id
    let mut by_course: HashMap<i64, Vec<UserCourseEnrollment>> = HashMap::new();
    for e in filtered {
        by_course.entry(e.course_id).or_default().push(e);
    }

    // Sort by `Canvas::ICU.collation_key(course.nickname_for(@current_user))`
    let nicknames: HashMap<i64, String> = if let Some(uid) = me {
        cdb::user_course_nicknames(pool, uid)
            .await?
            .into_iter()
            .filter_map(|(k, v)| k.parse::<i64>().ok().map(|id| (id, v)))
            .collect()
    } else {
        HashMap::new()
    };

    let mut groups: Vec<(i64, String, Vec<UserCourseEnrollment>)> = by_course
        .into_iter()
        .map(|(cid, list)| {
            let first = &list[0];
            let sort_name = nicknames
                .get(&cid)
                .cloned()
                .or_else(|| first.course_name.clone())
                .unwrap_or_default();
            (cid, sort_name, list)
        })
        .collect();
    groups.sort_by_key(|(cid, _, _)| *cid);
    let keys: Vec<String> = groups.iter().map(|(_, k, _)| k.clone()).collect();
    let order = cdb::icu_sort_order(pool, &keys).await?;
    let mut ordered_groups = Vec::with_capacity(groups.len());
    let mut slots: Vec<Option<(i64, String, Vec<UserCourseEnrollment>)>> =
        groups.into_iter().map(Some).collect();
    for idx in order {
        if let Some(item) = slots[idx].take() {
            ordered_groups.push(item);
        }
    }
    let groups = ordered_groups;

    // Paginate
    let total = groups.len();
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(page) = Page::from_params(params, total) else {
        return Ok(call.error(api::ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    let link = page.link_header(&format!("{}{paginate_path}", call.origin), params);
    let page_slice = page.slice(&groups);

    if page_slice.is_empty() {
        return Ok(api::with_link(call.json(Value::Array(vec![])), &link));
    }

    let page_course_ids: Vec<i64> = page_slice.iter().map(|(cid, _, _)| *cid).collect();
    let page_enrollment_ids: Vec<i64> = page_slice
        .iter()
        .flat_map(|(_, _, list)| list.iter().map(|e| e.id))
        .collect();

    let need = Need {
        course_json: page_course_ids.clone(),
        enrollments: page_enrollment_ids,
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_default_tz(&call, &mut rows);
    super::load_final_grades_override(&call, &mut rows).await?;
    super::load_course_json_flags(&call, &mut rows, &includes).await?;
    // `course_progress` is computed (and evaluated) for each course up front
    let extras = super::course_extras(call, &mut rows, &includes, &page_course_ids, Some(subject_user_id)).await?;
    let json_includes: Vec<String> = includes.iter()
        .filter(|i| !matches!(i.as_str(), "course_progress" | "post_manually" | "favorites" | "passback_status"))
        .cloned().collect();
    let mut progress: HashMap<i64, Value> = HashMap::new();
    if includes.iter().any(|i| i == "course_progress") {
        for &cid in &page_course_ids {
            progress.insert(cid, super::misc::course_progress_evaluated(call, cid, subject_user_id).await?);
        }
    }
    // `needs_grading_count` for a participating instructor (full visibility)
    if includes.iter().any(|i| i == "needs_grading_count") {
        let mut counts = HashMap::new();
        for (cid, _, list) in page_slice.iter() {
            let instructor: Vec<_> = list
                .iter()
                .filter(|e| matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment"))
                .filter(|e| e.state_based_on_date.as_deref() == Some("active") && e.restricted_access != Some(true))
                .collect();
            if instructor.is_empty() {
                counts.insert(*cid, None);
                continue;
            }
            let n = needs_grading_total(pool, *cid, me.unwrap_or(subject_user_id)).await?;
            counts.insert(*cid, Some(n));
        }
        rows.course_needs_grading = Some(counts);
    }
    if includes.iter().any(|i| i == "tabs") {
        for &cid in &page_course_ids {
            let Some(course) = cdb::course_by_id(pool, cid).await? else { continue };
            if let Some(tabs) = super::tabs::course_tabs_values(call, &course).await? {
                rows.course_tabs.insert(cid, Value::Array(tabs));
            }
        }
    }
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;

    let body = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            page_slice
                .iter()
                .map(|(cid, _, list)| {
                    // Check `access_restricted_by_date`:
                    // `enrollments.all?(&:inactive?) && !course.grants_right?(user, :read_as_admin)`
                    let all_inactive = !list.is_empty()
                        && list.iter().all(|e| {
                            e.workflow_state == "inactive"
                                || e.state_based_on_date.as_deref() == Some("inactive")
                                || e.restricted_access == Some(true)
                        });
                    let read_as_admin = p.grants(
                        &p.facts.courses[&CourseId(*cid)],
                        me.map(UserId),
                        "read_as_admin",
                    );
                    if all_inactive && !read_as_admin {
                        return Ok(json!({ "id": cid, "access_restricted_by_date": true }));
                    }
                    let eids: Vec<i64> = list.iter().map(|e| e.id).collect();
                    let obj = v.course_json(&CourseArgs {
                        course: *cid,
                        includes: &json_includes,
                        enrollments: Some(&eids),
                        prefer_friendly_name: true,
                    })?;
                    let mut obj = apply_teacher_limit(obj, teacher_limit);
                    obj.extend(extras[cid].clone());
                    let Some(prog) = progress.get(cid) else { return Ok(Value::Object(obj)) };
                    // `hash["course_progress"]` lands just before `apply_assignment_group_weights`
                    let mut out = serde_json::Map::new();
                    for (k, val) in obj {
                        if k == "apply_assignment_group_weights" {
                            out.insert("course_progress".into(), prog.clone());
                        }
                        out.insert(k, val);
                    }
                    if !out.contains_key("course_progress") {
                        out.insert("course_progress".into(), prog.clone());
                    }
                    Ok(Value::Object(out))
                })
                .collect::<Result<Vec<Value>, ProjectionError>>()
        })
        .await??;

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

fn apply_teacher_limit(
    obj: serde_json::Map<String, Value>,
    limit: Option<i64>,
) -> serde_json::Map<String, Value> {
    let Some(threshold) = limit else { return obj };
    let count = match obj.get("teachers") {
        Some(Value::Array(arr)) if !arr.is_empty() && (arr.len() as i64) > threshold => arr.len(),
        _ => return obj,
    };
    let mut out = serde_json::Map::with_capacity(obj.len());
    for (k, v) in obj {
        if k == "teachers" {
            out.insert("teacher_count".into(), json!(count));
        } else {
            out.insert(k, v);
        }
    }
    out
}

fn is_admin_or_sv(kind: &str) -> bool {
    matches!(
        kind,
        "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" | "StudentViewEnrollment"
    )
}

fn is_current_enrollment(e: &UserCourseEnrollment) -> bool {
    e.workflow_state == "active"
        && (e.course_workflow_state == "available"
            || (matches!(e.course_workflow_state.as_str(), "created" | "claimed")
                && is_admin_or_sv(&e.kind)))
}

fn is_current_or_invited_enrollment(e: &UserCourseEnrollment) -> bool {
    is_current_enrollment(e)
        || (e.workflow_state == "invited"
            && (e.course_workflow_state == "available"
                || (e.course_workflow_state != "deleted" && is_admin_or_sv(&e.kind))))
}
