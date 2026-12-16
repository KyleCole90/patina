//! `AccountsController#courses_api` (`GET /api/v1/accounts/:account_id/courses`).

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::accounts_rows::{self as adb, CoursesApiFilter};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, ProjectionError};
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

    let mut sort = params.get("sort");
    if matches!(sort, Some("a11y_active_issue_count" | "a11y_resolved_issue_count")) {
        let site = crate::site_admin::id(&call.ctx).await?;
        if !(perm.feature_enabled_account(site, "a11y_checker_account_statistics").await?
            && (perm.feature_enabled_account(account.id, "a11y_checker").await?
                || perm.feature_enabled_account(site, "a11y_checker_ga2_features").await?))
        {
            sort = Some("id");
        }
    }
    let copied_asset = if let Some(asset) = params.value("copied_asset")
        && !matches!(asset, api::Param::Null | api::Param::Bool(false))
        && perm.ask(|p| p.horizon_account(AccountId(account.id))).await?
    {
        use adb::CopiedAsset as Asset;
        let api::Param::Str(asset) = asset else {
            return Err(Fallback::no_method_on("rpartition", asset));
        };
        let (kind, raw) = asset.rsplit_once('_').unwrap_or(("", asset));
        let (source, key) = match kind {
            "page" => (Asset::Page, "wiki_page"),
            "assignment" => (Asset::Assignment, "assignment"),
            "external_tool" => (Asset::Tool, "context_external_tool"),
            "file" => (Asset::File, "attachment"),
            "module_item" => (Asset::ModuleItem, "content_tag"),
            _ => return Err(Fallback::nil_method("[]")),
        };
        let id = api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
        if !source.exists(pool, id).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        Some((source, crate::routes::migrations::cc_create_key(&format!("{key}_{id}"), "", true)))
    } else {
        None
    };

    // Parse starts_before / ends_after (`CanvasTime.try_parse`)
    let starts_before = crate::time_parse::param_try_parse(&call.ctx, params.get("starts_before")).await?;
    let ends_after = crate::time_parse::param_try_parse(&call.ctx, params.get("ends_after")).await?;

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
                let raw = p.ruby_to_s();
                let raw = raw.as_str();
                if raw == "self" {
                    ids.push(me);
                } else if !raw.contains(':') {
                    // `Api::ID_REGEX`; anything else maps to no id
                    ids.extend(crate::api::find::plain_id(raw)?);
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
                let raw = p.ruby_to_s();
                let raw = raw.as_str();
                if !raw.contains(':') {
                    ids.extend(crate::api::find::plain_id(raw)?);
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
        let can_sis = raw_terms.iter().any(|t| t.contains(':')) && perm
            .ask(|p| {
                let r = p.account(AccountId(root_id));
                p.grants(r, Some(UserId(me)), "read_sis")
                    || p.grants(r, Some(UserId(me)), "manage_sis")
            })
            .await?;
        let mut numeric_ids = Vec::new();
        for t in &raw_terms {
            numeric_ids.extend(api::find::enrollment_term_id(&call.ctx, root_id, t, can_sis).await?);
        }
        let resolved = adb::find_enrollment_terms(pool, root_id, &numeric_ids).await?;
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
    // No enrollment list is passed here, so access_restricted_by_date cannot
    // shorten this response. These computed fields are added after course_json.
    let has = |name: &str| includes.iter().any(|s| s == name);
    let json_includes: Vec<_> = includes.iter().filter(|s| !matches!(s.as_str(),
        "course_progress" | "passback_status" | "favorites" | "post_manually" | "access_restricted_by_date"
    )).cloned().collect();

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
        copied_asset,
        sort: sort.map(str::to_string),
        order_desc: params.get("order").map(|o| o == "desc"),
        now: call.ctx.clock.now_naive(),
    };

    // Pagination: `in_app?` uses total_entries (count), token API uses `total_entries: nil` (limit+1)
    let in_app = matches!(call.ctx.login.as_ref().unwrap().source, Source::Session);
    // `api_v1_account_courses_url` fills `account_id` from the path params
    let route_path = format!("/api/v1/accounts/{}/courses", crate::routes::pages::json::escape_url_segment(&raw_account));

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
    let extras = crate::routes::courses::course_extras(&call, &mut rows, &includes, &page_course_ids, Some(me)).await?;
    for &cid in &page_course_ids {
        if has("tabs") && let Some(course) = canvas_db::courses_rows::course_by_id(pool, cid).await? {
            let tabs = crate::routes::courses::tabs::course_tabs_values(&call, &course).await?;
            rows.course_tabs.insert(cid, json!(tabs.unwrap_or_default()));
        }
    }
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

    // PermissionsHelper#precalculate_permissions_for_courses uses the
    // course's account ancestry for SIS fields, without the site-admin
    // account. User#roles uses Account#all_account_users_for, which
    // considers only User#associated_shards (the default shard in OSS).
    // Direct course authorization still uses Account#account_users_for.
    let site = perm.facts.site_admin;
    let excluded = |id: AccountId| id == site || id.0 >= canvas_core::id::IDS_PER_SHARD;
    let sis = if perm.facts.account_users.iter().any(|au| au.user == UserId(me) && excluded(au.account)) {
        let scope = rows.policy_scope(Some(me), call.ctx.domain_root_account.id);
        let mut scoped = Perm::load(&call, &scope).await?;
        scoped.facts.account_users.retain(|au| !excluded(au.account));
        scoped.ask(|p| {
            let v = view(&call, p, &rows);
            page_course_ids.iter().map(|&id| {
                let manage = v.course_can(id, "manage_sis");
                (id, (manage || v.course_can(id, "read_sis"), manage))
            }).collect::<std::collections::HashMap<_, _>>()
        }).await?
    } else {
        Default::default()
    };
    let mut body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            page_course_ids
                .iter()
                .map(|cid| {
                    let mut obj = v.course_json(&CourseArgs {
                        course: *cid,
                        includes: &json_includes,
                        enrollments: None,
                        prefer_friendly_name: false,
                    })?;
                    if let Some(&(read, manage)) = sis.get(cid) {
                        if !read {
                            obj.remove("sis_course_id");
                            obj.remove("integration_id");
                        }
                        if !manage {
                            obj.remove("sis_import_id");
                        }
                    }
                    obj.extend(extras[cid].clone());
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
                .collect::<Result<Vec<Value>, ProjectionError>>()
        })
        .await??;

    if has("course_progress") {
        for (obj, &cid) in body.iter_mut().zip(&page_course_ids) {
            obj["course_progress"] = crate::routes::courses::course_progress_evaluated(&call, cid, me)
                .await.map_err(Fallback::after_write)?;
        }
    }
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

