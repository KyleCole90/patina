//! `AccountsController#courses_api` (`GET /api/v1/accounts/:account_id/courses`).

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::accounts_rows::{self as adb, CoursesApiFilter};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, Unported};
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use serde_json::{Value, json};

use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::accounts::{
    Outcome, Perm, accept_language, apply_test_mode_default_tz, english, english_account,
    ordinal_no_total_links, param_to_bool, reject_student_view, require_user, resolve_account,
    ruby_array, status_json, unauthorized, view,
};
use crate::{AppState, Source};

/// `Enrollment::WORKFLOW_STATES` (exact Ruby constant, including its typo on `"inactive\""`).
const ENROLLMENT_WORKFLOW_STATES: &[&str] = &[
    "active",
    "completed",
    "deleted",
    "invited",
    "pending",
    "creation_pending",
    "rejected",
    "inactive\"",
];

/// `Enrollment::SIS_TYPES` inverted (`sis_type -> enrollment.type`).
fn sis_type_to_enrollment_type(s: &str) -> Option<&'static str> {
    Some(match s {
        "teacher" => "TeacherEnrollment",
        "ta" => "TaEnrollment",
        "designer" => "DesignerEnrollment",
        "student" => "StudentEnrollment",
        "observer" => "ObserverEnrollment",
        _ => return None,
    })
}

pub async fn index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| courses_api_action(call, account_id, lang)).await
}

async fn courses_api_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(root_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "read_course_list"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let params = &call.params;

    // Fallback on a11y sorts or copied_asset (rare)
    if matches!(
        params.get("sort"),
        Some("a11y_active_issue_count" | "a11y_resolved_issue_count")
    ) {
        return Err(Fallback("courses_api a11y sort"));
    }
    if params.has("copied_asset") {
        return Err(Fallback("courses_api copied_asset"));
    }

    // Parse starts_before / ends_after (`CanvasTime.try_parse`)
    let starts_before = match params.get("starts_before") {
        Some(s) if !s.is_empty() => Some(parse_canvas_time(s)?),
        _ => None,
    };
    let ends_after = match params.get("ends_after") {
        Some(s) if !s.is_empty() => Some(parse_canvas_time(s)?),
        _ => None,
    };

    // States
    let mut states: Vec<String> = match ruby_array(params, "state") {
        Some(list) if !list.is_empty() => {
            if list.iter().any(|s| s == "all") {
                vec![
                    "created".into(),
                    "claimed".into(),
                    "available".into(),
                    "completed".into(),
                    "deleted".into(),
                ]
            } else {
                list
            }
        }
        _ => vec![
            "created".into(),
            "claimed".into(),
            "available".into(),
            "completed".into(),
        ],
    };

    if params.has("published") {
        if param_to_bool(params.value("published"))? {
            states.retain(|s| !matches!(s.as_str(), "created" | "claimed" | "completed" | "deleted"));
        } else if !matches!(params.value("published"), Some(crate::api::Param::Null)) {
            states.retain(|s| s != "available");
        }
    }

    // `with_enrollments` / `hide_enrollmentless_courses`
    let with_enrollments = if params.has("hide_enrollmentless_courses")
        || param_to_bool(params.value("with_enrollments"))?
    {
        Some(true)
    } else if params.has("with_enrollments")
        && !matches!(params.value("with_enrollments"), Some(crate::api::Param::Null))
    {
        Some(false)
    } else {
        None
    };

    // `enrollment_type[]` and `enrollment_workflow_state[]` (only Array params!)
    let raw_etypes = match params.value("enrollment_type") {
        Some(crate::api::Param::List(list)) => Some(
            list.iter()
                .filter_map(|p| match p {
                    crate::api::Param::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        ),
        _ => None,
    };
    let raw_ewf = match params.value("enrollment_workflow_state") {
        Some(crate::api::Param::List(list)) => Some(
            list.iter()
                .filter_map(|p| match p {
                    crate::api::Param::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        ),
        _ => None,
    };
    if let Some(ref wf) = raw_ewf {
        if wf
            .iter()
            .any(|s| !ENROLLMENT_WORKFLOW_STATES.contains(&s.as_str()))
        {
            return Ok(status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({ "message": "Invalid value provided to 'enrollment_workflow_state'" }),
            ));
        }
    }
    let enrollment_types = if let Some(ref et) = raw_etypes {
        let mut mapped = Vec::with_capacity(et.len());
        for s in et {
            match sis_type_to_enrollment_type(s) {
                Some(t) => mapped.push(t.to_string()),
                None => {
                    return Ok(status_json(
                        &call,
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Invalid value provided to 'enrollment_type'" }),
                    ));
                }
            }
        }
        Some(mapped)
    } else {
        None
    };

    let completed = if params.has("completed") {
        if param_to_bool(params.value("completed"))? {
            Some(true)
        } else if !matches!(params.value("completed"), Some(crate::api::Param::Null)) {
            Some(false)
        } else {
            None
        }
    } else {
        None
    };

    let blueprint = if params.has("blueprint") {
        if param_to_bool(params.value("blueprint"))? {
            Some(true)
        } else if !matches!(params.value("blueprint"), Some(crate::api::Param::Null)) {
            Some(false)
        } else {
            None
        }
    } else {
        None
    };

    let blueprint_associated = if params.has("blueprint_associated") {
        if param_to_bool(params.value("blueprint_associated"))? {
            Some(true)
        } else if !matches!(
            params.value("blueprint_associated"),
            Some(crate::api::Param::Null)
        ) {
            Some(false)
        } else {
            None
        }
    } else {
        None
    };

    let public = if params.has("public") {
        if param_to_bool(params.value("public"))? {
            Some(true)
        } else if !matches!(params.value("public"), Some(crate::api::Param::Null)) {
            Some(false)
        } else {
            None
        }
    } else {
        None
    };

    let homeroom = param_to_bool(params.value("homeroom"))?;

    let career_learning_library_only = if params.has("career_learning_library_only")
        && perm
            .feature_enabled_account(root_id, "horizon_learning_library_ms2")
            .await?
    {
        Some(param_to_bool(params.value("career_learning_library_only"))?)
    } else {
        None
    };

    let domain_root_id = call.ctx.domain_root_account.id;
    let mut checked_domain_sis: Option<bool> = None;

    // `by_teachers[]` (`Api.map_ids(params[:by_teachers], User, @domain_root_account, @current_user)`)
    let by_teachers = match params.value("by_teachers") {
        Some(crate::api::Param::List(list)) => {
            let mut ids = Vec::with_capacity(list.len());
            for p in list {
                let raw = match p {
                    crate::api::Param::Str(s) => s.as_str(),
                    _ => return Err(Fallback("courses_api non-string by_teachers")),
                };
                if raw == "self" {
                    ids.push(me);
                } else if let Some(gid) = GlobalId::parse(raw) {
                    if gid.shard() != 0 {
                        return Err(Fallback("cross-shard by_teachers"));
                    }
                    ids.push(gid.0);
                } else if let Some((kind, val)) = raw.split_once(':') {
                    if matches!(kind, "sis_user_id" | "sis_login_id" | "sis_integration_id") {
                        let allowed = match checked_domain_sis {
                            Some(b) => b,
                            None => {
                                let b = perm
                                    .ask(|p| {
                                        let r = p.account(AccountId(domain_root_id));
                                        p.grants(r, Some(UserId(me)), "read_sis")
                                            || p.grants(r, Some(UserId(me)), "manage_sis")
                                    })
                                    .await?;
                                checked_domain_sis = Some(b);
                                b
                            }
                        };
                        if allowed {
                            if let Some(uid) =
                                adb::resolve_user_id_by_sis(pool, domain_root_id, kind, val).await?
                            {
                                ids.push(uid);
                            }
                        }
                    }
                }
            }
            Some(ids)
        }
        _ => None,
    };

    // `by_subaccounts[]` (`Api.map_ids(params[:by_subaccounts], Account, @domain_root_account, @current_user)`)
    let by_subaccounts = match params.value("by_subaccounts") {
        Some(crate::api::Param::List(list)) => {
            let mut ids = Vec::with_capacity(list.len());
            for p in list {
                let raw = match p {
                    crate::api::Param::Str(s) => s.as_str(),
                    _ => return Err(Fallback("courses_api non-string by_subaccounts")),
                };
                if let Some(gid) = GlobalId::parse(raw) {
                    if gid.shard() != 0 {
                        return Err(Fallback("cross-shard by_subaccounts"));
                    }
                    ids.push(gid.0);
                } else if let Some((kind, val)) = raw.split_once(':') {
                    if matches!(kind, "sis_account_id" | "sis_integration_id") {
                        let allowed = match checked_domain_sis {
                            Some(b) => b,
                            None => {
                                let b = perm
                                    .ask(|p| {
                                        let r = p.account(AccountId(domain_root_id));
                                        p.grants(r, Some(UserId(me)), "read_sis")
                                            || p.grants(r, Some(UserId(me)), "manage_sis")
                                    })
                                    .await?;
                                checked_domain_sis = Some(b);
                                b
                            }
                        };
                        if allowed {
                            if let Some(aid) =
                                adb::resolve_account_id_by_sis(pool, domain_root_id, kind, val)
                                    .await?
                            {
                                ids.push(aid);
                            }
                        }
                    }
                }
            }
            Some(ids)
        }
        _ => None,
    };

    // `enrollment_term_id` (single or array)
    let enrollment_term_ids = if params.has("enrollment_term_id") {
        let raw_terms = ruby_array(params, "enrollment_term_id").unwrap_or_default();
        let is_array = matches!(
            params.value("enrollment_term_id"),
            Some(crate::api::Param::List(_))
        );
        let mut numeric_ids = Vec::new();
        let mut sis_ids = Vec::new();
        for t in &raw_terms {
            if let Some(sis) = t.strip_prefix("sis_term_id:") {
                sis_ids.push(sis.to_string());
            } else if let Some(gid) = GlobalId::parse(t) {
                if gid.shard() != 0 {
                    return Err(Fallback("cross-shard enrollment_term_id"));
                }
                numeric_ids.push(gid.0);
            } else {
                return Err(Fallback("non-numeric enrollment_term_id"));
            }
        }
        let mut resolved = Vec::new();
        if !numeric_ids.is_empty() {
            let found = adb::find_enrollment_terms(pool, root_id, &numeric_ids).await?;
            resolved.extend(found);
        }
        if !sis_ids.is_empty() {
            let can_sis = perm
                .ask(|p| {
                    let r = p.account(AccountId(root_id));
                    p.grants(r, Some(UserId(me)), "read_sis")
                        || p.grants(r, Some(UserId(me)), "manage_sis")
                })
                .await?;
            if can_sis {
                for sis in &sis_ids {
                    if let Some(tid) = adb::find_enrollment_term_by_sis(pool, root_id, sis).await? {
                        resolved.push(tid);
                    }
                }
            }
        }
        if !is_array && resolved.is_empty() {
            return Ok(call.error(ApiError::NotFound));
        }
        Some(resolved)
    } else {
        None
    };

    // `search_term`
    let (search_term, search_id, search_can_read_sis) = if let Some(st) = params.get("search_term")
    {
        if st.chars().count() < 2 {
            return Ok(status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": [{
                        "field": "search_term",
                        "code": "invalid",
                        "message": "2 or more characters is required"
                    }]
                }),
            ));
        }
        let sid = if !st.is_empty() && st.bytes().all(|b| b.is_ascii_digit()) {
            st.parse::<i64>().ok().filter(|&n| (1..=i64::MAX).contains(&n))
        } else {
            None
        };
        let can_sis = perm
            .ask(|p| {
                let a = p.account(AccountId(account.id));
                p.grants(a, Some(UserId(me)), "read_sis")
                    || p.grants(a, Some(UserId(me)), "manage_sis")
            })
            .await?;
        (Some(st.to_string()), sid, can_sis)
    } else {
        (None, None, false)
    };

    // Includes
    let mut includes = ruby_array(params, "include").unwrap_or_default();
    includes.retain(|i| {
        !matches!(
            i.as_str(),
            "permissions" | "sections" | "needs_grading_count" | "total_scores"
        )
    });
    for unported in [
        "course_progress",
        "passback_status",
        "favorites",
        "tabs",
        "post_manually",
        "html_url",
        "access_restricted_by_date",
    ] {
        if includes.iter().any(|i| i == unported) {
            return Err(Fallback("courses_api unported include"));
        }
    }

    let filter = CoursesApiFilter {
        account_id: account.id,
        is_root: account.is_root(),
        include_crosslisted: param_to_bool(params.value("include_crosslisted_courses"))?,
        states,
        with_enrollments,
        enrollment_workflow_states: raw_ewf,
        enrollment_types,
        completed,
        blueprint,
        blueprint_associated,
        public,
        homeroom,
        career_learning_library_only,
        starts_before,
        ends_after,
        by_teachers,
        by_subaccounts,
        enrollment_term_ids,
        search_term,
        search_by_teacher: params.get("search_by") == Some("teacher"),
        search_can_read_sis,
        search_id,
        sort: params.get("sort").map(str::to_string),
        order_desc: params.get("order").map(|o| o == "desc"),
        now: call.ctx.clock.now_naive(),
    };

    // Pagination: `in_app?` uses total_entries (count), token API uses `total_entries: nil` (limit+1)
    let in_app = matches!(call.ctx.login.as_ref().unwrap().source, Source::Session);
    let route_path = format!("/api/v1/accounts/{}/courses", account.id);

    let (page_course_ids, link) = if in_app {
        let total = adb::count_account_courses(pool, &filter).await? as usize;
        let Some(page) = Page::from_params(params, total) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let offset = ((page.current - 1).saturating_mul(i128::from(page.per_page)))
            .min(i128::from(i64::MAX)) as i64;
        let ids = adb::query_account_courses(pool, &filter, offset, page.per_page).await?;
        let link = page.link_header(&format!("{}{route_path}", call.origin), params);
        (ids, link)
    } else {
        let Some(page) = Page::from_params(params, 0) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let offset = ((page.current - 1).saturating_mul(i128::from(page.per_page)))
            .min(i128::from(i64::MAX)) as i64;
        let mut ids = adb::query_account_courses(pool, &filter, offset, page.per_page + 1).await?;
        let has_next = ids.len() > page.per_page as usize;
        if has_next {
            ids.truncate(page.per_page as usize);
        }
        let link = ordinal_no_total_links(&call, &route_path, &page, has_next);
        (ids, link)
    };

    if page_course_ids.is_empty() {
        return Ok(api::with_link(call.json(Value::Array(vec![])), &link));
    }

    let need = Need {
        course_json: page_course_ids.clone(),
        viewer: Some(me),
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_default_tz(&call, &mut rows);
    crate::routes::courses::load_course_json_flags(&call, &mut rows, &includes).await?;
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(Some(me), call.ctx.domain_root_account.id),
    )
    .await?;

    let teacher_limit: Option<usize> = if includes.iter().any(|i| i == "teachers") {
        params
            .get("teacher_limit")
            .filter(|s| !s.is_empty())
            .map(|s| crate::api::paginate::ruby_to_i(s).max(0) as usize)
    } else {
        None
    };
    let no_avatar_fallback = param_to_bool(params.value("no_avatar_fallback"))?;
    let fallback_avatar_url = format!("{}/images/messages/avatar-50.png", call.origin);

    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            page_course_ids
                .iter()
                .map(|cid| {
                    let mut obj = v.course_json(&CourseArgs {
                        course: *cid,
                        includes: &includes,
                        enrollments: None,
                        prefer_friendly_name: false,
                    })?;
                    if no_avatar_fallback {
                        if let Some(Value::Array(list)) = obj.get_mut("teachers") {
                            for t in list {
                                if let Some(m) = t.as_object_mut() {
                                    if m.get("avatar_image_url").and_then(Value::as_str)
                                        == Some(fallback_avatar_url.as_str())
                                    {
                                        m.insert("avatar_image_url".into(), Value::Null);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(limit) = teacher_limit {
                        let count = obj
                            .get("teachers")
                            .and_then(|v| v.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0);
                        if count > 0 && count > limit {
                            obj.remove("teachers");
                            obj.insert("teacher_count".into(), (count as i64).into());
                        }
                    }
                    Ok(Value::Object(obj))
                })
                .collect::<Result<Vec<Value>, Unported>>()
        })
        .await??;

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

fn parse_canvas_time(raw: &str) -> Result<NaiveDateTime, Fallback> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Ok(dt.naive_utc());
    }
    if let Ok(d) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return Ok(d.and_hms_opt(0, 0, 0).unwrap());
    }
    Err(Fallback("courses_api non-ISO date param"))
}
