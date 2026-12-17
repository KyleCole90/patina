//! `SectionsController`: `#index`, `#show` (JSON), `#user_count`, `#create`,
//! `#update`, `#destroy`, `#crosslist_check`, `#crosslist`, `#uncrosslist`.

use std::collections::HashMap;

use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::enrollments_store::{self as store, CourseRow, NewSection, SectionRow, UpdateSection};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, ProjectionError};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{
    api_find_course, api_find_course_in_root, api_find_course_section, api_find_section,
    check_english, check_english_course, format_iso8601_opt, local_id,
    unauthorized_with_no_cache,
};
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::env_helpers::insert_student_context_cards_js_env;
use crate::page::rce::ToolContext;
use crate::page::{self, CourseShell, Crumb, Page as HtmlPage, Req, Shell};
use crate::redirect::html_escape;
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, english_context, find_course, require_user,
    ruby_array, unauthorized, view,
};

fn section_web_json(s: &SectionRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), s.id.into());
    m.insert("sis_source_id".into(), s.sis_source_id.clone().map_or(Value::Null, Into::into));
    m.insert("sis_batch_id".into(), s.sis_batch_id.map_or(Value::Null, Into::into));
    m.insert("course_id".into(), s.course_id.into());
    m.insert("root_account_id".into(), s.root_account_id.into());
    m.insert("enrollment_term_id".into(), s.enrollment_term_id.map_or(Value::Null, Into::into));
    m.insert("name".into(), s.name.clone().into());
    m.insert("default_section".into(), s.default_section.map_or(Value::Null, Into::into));
    m.insert("accepting_enrollments".into(), s.accepting_enrollments.map_or(Value::Null, Into::into));
    m.insert("can_manually_enroll".into(), s.can_manually_enroll.map_or(Value::Null, Into::into));
    m.insert("start_at".into(), format_iso8601_opt(s.start_at));
    m.insert("end_at".into(), format_iso8601_opt(s.end_at));
    m.insert("created_at".into(), format_iso8601_opt(Some(s.created_at)));
    m.insert("updated_at".into(), format_iso8601_opt(Some(s.updated_at)));
    m.insert("workflow_state".into(), s.workflow_state.clone().into());
    m.insert(
        "restrict_enrollments_to_section_dates".into(),
        s.restrict_enrollments_to_section_dates.map_or(Value::Null, Into::into),
    );
    m.insert("nonxlist_course_id".into(), s.nonxlist_course_id.map_or(Value::Null, Into::into));
    let stuck: Vec<Value> = s
        .stuck_sis_fields
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter(|f| !f.is_empty())
        .map(|f| Value::String(f.to_string()))
        .collect();
    m.insert("stuck_sis_fields".into(), Value::Array(stuck));
    m.insert("integration_id".into(), s.integration_id.clone().map_or(Value::Null, Into::into));
    json!({ "course_section": Value::Object(m) })
}

/// Renders one or more sections using the shared `canvas_serializers::View::section_json`,
/// also handling `include[]=students` (and `include[]=enrollments`) in Rails' exact key order.
async fn render_sections_json(
    call: &Call,
    course_id: i64,
    section_ids: &[i64],
    includes: &[String],
) -> Result<Vec<Value>, Fallback> {
    let want_passback = includes.iter().any(|i| i == "passback_status");
    let want_students = includes.iter().any(|i| i == "students");
    let want_enrollments = want_students && includes.iter().any(|i| i == "enrollments");
    let pool = call.ctx.app.db.default_pool();

    let mut passback_by_section: HashMap<i64, Value> = HashMap::new();
    if want_passback {
        for &sid in section_ids {
            let val = match store::section_passback_status(pool, sid).await? {
                Some(r) => json!({
                    "id": r.id,
                    "course_id": r.course_id,
                    "course_section_id": r.course_section_id,
                    "status": r.status,
                    "message": r.message,
                    "grades_posted_at": format_iso8601_opt(r.grades_posted_at),
                }),
                None => Value::Null,
            };
            passback_by_section.insert(sid, val);
        }
    }

    let mut students_by_section: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    let mut student_enrollment_ids = Vec::new();
    let mut student_user_ids = Vec::new();
    if want_students && !section_ids.is_empty() {
        for (sid, eid, uid) in store::section_student_enrollments(pool, section_ids).await? {
            students_by_section.entry(sid).or_default().push((eid, uid));
            student_enrollment_ids.push(eid);
            student_user_ids.push(uid);
        }
    }

    let base_includes: Vec<String> = includes
        .iter()
        .filter(|i| !matches!(i.as_str(), "students" | "passback_status"))
        .cloned()
        .collect();
    let need = Need {
        course: Some(course_id),
        sections: section_ids.to_vec(),
        users: student_user_ids,
        enrollments: if want_enrollments { student_enrollment_ids } else { vec![] },
        section_counts: includes.iter().any(|i| i == "total_students" || i == "user_count"),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    Perm::load(call, &rows.policy_scope(me, call.ctx.domain_root_account.id))
        .await?
        .ask(|p| {
            let v = view(call, p, &rows);
            section_ids
                .iter()
                .map(|&sid| {
                    let base = v.section_json(sid, &base_includes)?;
                    if !want_students && !want_passback {
                        return Ok(Value::Object(base));
                    }
                    let students_val = if want_students {
                        Some(match students_by_section.get(&sid) {
                            Some(pairs) if !pairs.is_empty() => {
                                let mut arr = Vec::with_capacity(pairs.len());
                                for &(eid, uid) in pairs {
                                    let e_slice = [eid];
                                    let enr = want_enrollments.then_some(&e_slice[..]);
                                    let u = v.user_json(&UserArgs {
                                        user: uid,
                                        includes,
                                        course: Some(course_id),
                                        enrollments: enr,
                                        excludes: &[],
                                    })?;
                                    arr.push(Value::Object(u));
                                }
                                Value::Array(arr)
                            }
                            _ => Value::Null,
                        })
                    } else {
                        None
                    };
                    let passback_val = want_passback.then(|| {
                        passback_by_section.get(&sid).cloned().unwrap_or(Value::Null)
                    });
                    // Insert `"students"` before `total_students`/`user_count`/`permissions`
                    // and `"passback_status"` right after `total_students` (before `user_count`/`permissions`).
                    let mut out = Map::with_capacity(base.len() + 2);
                    let mut ins_students = students_val.is_none();
                    let mut ins_passback = passback_val.is_none();
                    for (k, val) in base {
                        if !ins_students && matches!(k.as_str(), "total_students" | "user_count" | "permissions") {
                            if let Some(sv) = &students_val {
                                out.insert("students".into(), sv.clone());
                            }
                            ins_students = true;
                        }
                        if !ins_passback && matches!(k.as_str(), "user_count" | "permissions") {
                            if let Some(pv) = &passback_val {
                                out.insert("passback_status".into(), pv.clone());
                            }
                            ins_passback = true;
                        }
                        out.insert(k, val);
                    }
                    if !ins_students {
                        if let Some(sv) = students_val {
                            out.insert("students".into(), sv);
                        }
                    }
                    if !ins_passback {
                        if let Some(pv) = passback_val {
                            out.insert("passback_status".into(), pv);
                        }
                    }
                    Ok(Value::Object(out))
                })
                .collect::<Result<Vec<_>, ProjectionError>>()
        })
        .await?
        .map_err(Into::into)
}

/// `GET /api/v1/courses/:course_id/sections(.json)` (`SectionsController#index`).
pub async fn index(call: Call, raw: String, lang: Option<String>) -> Outcome {
    let params = &call.params;
    // the sections JSON has no translated text, so a course locale that wins
    // `infer_locale` (before any user or browser source) answers as English
    let wins = crate::api::locale::course_locale_wins_for(&call, &raw).await?;
    if !wins {
        english(&call, lang.as_deref()).await?;
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !wins {
        english_context(&call, &course).await?;
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let (allowed, roster) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let roster = can("read_roster") || can("view_all_grades") || can("manage_grades");
            (can("read") || roster, roster)
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let search_term = params.get("search_term").filter(|t| !t.is_empty());
    if let Some(t) = search_term {
        if t.chars().count() < 2 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": [{"field": "search_term", "code": "invalid", "message": "2 or more characters is required"}]}),
            )));
        }
    }

    let includes = if roster { ruby_array(params, "include").unwrap_or_default() } else { vec![] };
    let all = store::active_section_ids_matching(pool, course.id, search_term).await?;
    let (shown, link) = if params.get("all").is_some_and(|a| !a.is_empty()) {
        (&all[..], String::new())
    } else {
        let page = Page::from_params(params, all.len()).ok_or(Fallback::INVALID_PAGE)?;
        let base = format!("{}/api/v1/courses/{raw}/sections", call.origin);
        (page.slice(&all), page.link_header(&base, params))
    };
    let body = render_sections_json(&call, course.id, shown, &includes).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

/// `GET /api/v1/courses/:course_id/sections/:id(.json)` and `GET /api/v1/sections/:id(.json)`.
pub async fn api_show(call: Call, raw_course: Option<String>, raw_id: String, lang: Option<String>) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let clean_id = crate::api::format::api_id(&raw_id)?;
    let (course, section) = match load_course_and_section(&call, raw_course.as_deref(), clean_id).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    // This payload has no translated fields. Preserve the browser locale
    // save when no account or user preference already settled the locale.
    if crate::api::locale::settled_locale(&call, Some((course.locale.as_deref(), course.account_id))).await?.is_none() {
        check_english(&call, lang.as_deref()).await?;
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        course_sections: vec![section.id],
        ..Default::default()
    };
    let allowed = Perm::load(&call, &scope)
        .await?
        .ask(|p| p.grants(&p.facts.group_facts.course_sections[&section.id], me.map(UserId), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let mut list = render_sections_json(&call, course.id, &[section.id], &includes).await?;
    Ok(call.json(list.remove(0)))
}

/// `GET /api/v1/sections/:id/users(.json)` (`SectionsController#users`).
pub async fn api_users(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let clean_id = crate::api::format::api_segment(&raw_id)?;
    let (course, section) = match load_course_and_section(&call, None, clean_id).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        course_sections: vec![section.id],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    struct Rights {
        sec_read: bool,
        read_roster: bool,
        has_admin: bool,
        view_user_logins: bool,
        read_email_addresses: bool,
        read_or_manage_sis: bool,
    }
    let rights = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            Rights {
                sec_read: p.grants(&p.facts.group_facts.course_sections[&section.id], me.map(UserId), "read"),
                read_roster: can("read_roster"),
                has_admin: [
                    "read_as_admin",
                    "view_all_grades",
                    "manage_grades",
                    "manage_students",
                    "allow_course_admin_actions",
                ]
                .iter()
                .any(|r| can(r)),
                view_user_logins: can("view_user_logins"),
                read_email_addresses: can("read_email_addresses"),
                read_or_manage_sis: can("read_sis") || can("manage_sis"),
            }
        })
        .await?;
    if !rights.sec_read || !rights.read_roster {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let mut vis = match me {
        Some(m) => canvas_db::serializer_rows::visibilities(pool, course.id, m).await?,
        None => Vec::new(),
    };
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_section = !vis.is_empty() && vis.iter().all(|v| v.1);
    let only_student_or_observer = !vis.is_empty()
        && vis.iter().all(|v| {
            matches!(
                v.2.as_str(),
                "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"
            )
        });
    let section_visible = if (limited_to_section && rights.has_admin) || only_student_or_observer {
        vis.iter().any(|v| v.0 == section.id)
    } else {
        true
    };
    if !section_visible {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "error": "section is not visible to the current user" }),
        )));
    }

    let params = &call.params;
    let include_inactive = if params.get("exclude_inactive").is_some_and(|s| !s.is_empty()) {
        !params.boolean("exclude_inactive")
    } else {
        true
    };
    let types = match ruby_array(params, "enrollment_type").filter(|v| !v.is_empty()) {
        Some(raw) => match crate::routes::courses::parse_enrollment_types(&raw) {
            Ok(v) => Some(v),
            Err(bad) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "status": "bad_request",
                        "message": format!("Invalid enrollment type: {bad}")
                    }),
                )));
            }
        },
        None => None,
    };

    let raw_search = params.get("search_term").filter(|t| !t.is_empty());
    let (search_empty, search_pattern, search_id) = match raw_search {
        None => (false, None, None),
        Some(term) if term.trim().is_empty() => (true, None, None),
        Some(term) if term.chars().count() < 2 => {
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
        Some(term) => {
            let lower = term.to_lowercase();
            let escaped = lower.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            let pat = format!("%{escaped}%");
            let parsed_id = if term.bytes().all(|b| b.is_ascii_digit()) {
                term.parse::<i64>().ok().filter(|&n| n >= 0)
            } else {
                None
            };
            (false, Some(pat), parsed_id)
        }
    };

    let page = Page::from_params(params, 0).ok_or(Fallback::INVALID_PAGE)?;
    // a page past i64 rows is past the end: Postgres' largest OFFSET reads none
    let offset = i64::try_from((page.current - 1) * i128::from(page.per_page)).unwrap_or(i64::MAX);
    let (ids, total) = if search_empty {
        (Vec::new(), 0)
    } else {
        canvas_db::courses_rows::section_users_page(
            pool,
            &canvas_db::courses_rows::SectionUsersQuery {
                section_id: section.id,
                root_account_id: course.root_account_id,
                include_inactive,
                types: types.as_deref(),
                search_pattern: search_pattern.as_deref(),
                search_id,
                // `UserSearch` checks rights on `@context` (`CourseSection`), which grants none of these.
                search_login: false,
                search_sis: false,
                search_email: false,
                collation: crate::api::locale::collation("en"),
                limit: page.per_page,
                offset,
            },
        )
        .await?
    };
    let link = crate::routes::courses::links_total(&call, &format!("/api/v1/sections/{raw_id}/users"), &page, total);

    let mut includes = ruby_array(params, "include").unwrap_or_default();
    let excludes = ruby_array(params, "exclude").unwrap_or_default();
    let uuid = includes.iter().any(|i| i == "uuid");
    let lti_id = includes.iter().any(|i| i == "lti_id");
    let mut user_ids = HashMap::new();
    if uuid || lti_id {
        for row in canvas_db::courses_rows::section_user_ids(pool, section.id, &ids).await? {
            user_ids.insert(row.id, row);
        }
    }
    // Section rights do not include read_email_addresses. users_json is
    // passed nil enrollments even when the include parameter names them.
    includes.retain(|i| !matches!(i.as_str(), "uuid" | "lti_id" | "email" | "enrollments"));

    let need = Need {
        course: Some(course.id),
        users: ids.clone(),
        observed: includes.iter().any(|i| i == "observed_users"),
        current_period_scores: includes.iter().any(|i| i == "current_grading_period_scores"),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(&call, &rows.policy_scope(me, call.ctx.domain_root_account.id)).await?;
    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            ids.iter()
                .map(|&id| {
                    let mut obj = v.user_json(&UserArgs {
                        user: id,
                        includes: &includes,
                        // `users_json(..., @context)` passes the `CourseSection`, not the `Course`.
                        course: None,
                        enrollments: None,
                        excludes: &excludes,
                    })?;
                    if lti_id {
                        obj.insert("lti_id".into(), json!(user_ids.get(&id).and_then(|u| u.lti_id.as_deref())));
                    }
                    if uuid {
                        if let Some(past) = user_ids.get(&id).and_then(|u| u.past_uuid.as_deref()) {
                            obj.insert("past_uuid".into(), json!(past));
                        }
                        obj.insert("uuid".into(), json!(rows.users.get(&id).and_then(|u| u.uuid.as_deref())));
                        let root = rows.accounts.get(&call.ctx.domain_root_account.id);
                        obj.insert("account_uuid".into(), json!(root.and_then(|a| a.row.uuid.as_deref())));
                    }
                    Ok(Value::Object(obj))
                })
                .collect::<Result<Vec<_>, ProjectionError>>()
        })
        .await??;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

/// `GET /courses/:course_id/sections/user_count` (`SectionsController#user_count`).
pub async fn user_count(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    require_login(&call, false)?;
    let course = match api_find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;

    let search = call.params.get("search").filter(|s| !s.is_empty());
    let exclude_raw = ruby_array(&call.params, "exclude").unwrap_or_default();
    // `where.not(id: exclude_ids)`: an id `where` can't cast binds NULL, so
    // `NOT (id IN (..., NULL))` matches no section. "-1" casts (to an id no section has).
    let casts = |s: &str| {
        let t = s.trim_start();
        t.strip_prefix(['+', '-']).unwrap_or(t).starts_with(|c: char| c.is_ascii_digit())
    };
    let raw_ids: Vec<String> = exclude_raw.iter().map(|item| item.replace("section_", "")).collect();
    let exclude_ids: Option<Vec<i64>> = raw_ids
        .iter()
        .all(|r| casts(r))
        .then(|| raw_ids.iter().filter_map(|r| crate::api::find::where_id(r)).collect());
    let pool = call.ctx.app.db.default_pool();
    let rows = match exclude_ids {
        Some(ids) => store::sections_with_user_count(pool, course.id, search, &ids).await?,
        None => Vec::new(),
    };
    let avatar_url = format!("{}/images/messages/avatar-group-50.png", call.origin);
    let sections: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, cnt)| {
            json!({
                "id": id,
                "name": name,
                "user_count": cnt,
                "avatar_url": avatar_url,
                "type": "context"
            })
        })
        .collect();
    Ok(no_store(call.json(json!({"sections": sections}))))
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    res.headers_mut().insert(
        axum::http::header::PRAGMA,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    res
}

/// `start_at=`/`end_at=` with a param: the time-zone-aware attribute cast
/// in `Time.zone`.
async fn parse_section_datetime(call: &Call, param: Option<&Param>) -> Result<Option<crate::time_parse::WideTime>, Fallback> {
    match param {
        None | Some(Param::Null) => Ok(None),
        // StrongParameters drops non-scalar values.
        Some(p) => match p.text() {
            None => Ok(None),
            Some(s) => {
                let zone = crate::time_parse::request_zone(&call.ctx).await?;
                Ok(crate::time_parse::wide_ar_cast(&zone, s, call.ctx.clock.now_naive()))
            }
        },
    }
}

fn parse_opt_bool(params: &crate::api::Params, key: &str) -> Option<Option<bool>> {
    match params.value(key) {
        None => None,
        Some(Param::Null) => Some(None),
        Some(Param::Str(s)) if s.is_empty() => Some(None),
        Some(_) => Some(Some(params.boolean(key))),
    }
}

/// `POST /api/v1/courses/:course_id/sections(.json)` and `POST /courses/:course_id/sections`.
pub async fn create(call: Call, raw_course: String, is_api: bool, lang: Option<String>, accept_json: bool) -> Outcome {
    let html = !is_api && !accept_json;
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_login(&call, is_api)? {
        return Ok(res);
    }
    let course = match api_find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) if html => return html_not_found(&call, None, res).await,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.root_account_id)],
        ..Default::default()
    };
    let (can_create, can_manage_sis) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let root = p.account(AccountId(course.root_account_id));
            (
                p.grants(c, me.map(UserId), "manage_sections_add"),
                is_api && p.grants(root, me.map(UserId), "manage_sis"),
            )
        })
        .await?;
    if !can_create {
        if html {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
        }
        return Ok(unauthorized(&call));
    }
    // `respond_to`: a failed save's `flash[:error]`, and HTML's redirect to the settings
    let failed = |errors: Value| -> Outcome {
        let msg = crate::i18n::t("en", "sections.section_creation_failed", "Section creation failed", &[]);
        if html {
            let url = format!("{}/courses/{}/settings", call.origin, course.id);
            let res = crate::routes::modules::redirect_302(&url, true)?;
            return Ok(crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg));
        }
        let mut res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, errors));
        if !is_api {
            res = crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg);
            // the action rendered: `discard_flash_if_xhr` runs
            res.extensions_mut().insert(crate::session_sync::Filters::Ran);
        }
        Ok(res)
    };

    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;
    let sis_section_id = params
        .get("course_section[sis_section_id]")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let integration_id = params
        .get("course_section[integration_id]")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let override_sis_stickiness_false =
        params.has("override_sis_stickiness") && !params.boolean("override_sis_stickiness");

    let start_at = if override_sis_stickiness_false {
        None
    } else {
        parse_section_datetime(&call, params.value("course_section[start_at]")).await?
    };
    let end_at = if override_sis_stickiness_false {
        None
    } else {
        parse_section_datetime(&call, params.value("course_section[end_at]")).await?
    };
    let restrict = parse_opt_bool(params, "course_section[restrict_enrollments_to_section_dates]").flatten();

    let now = call.ctx.clock.now_naive();

    // Check `enable_sis_reactivation`
    if can_manage_sis && sis_section_id.is_some() && params.boolean("enable_sis_reactivation") {
        let sis = sis_section_id.as_deref().unwrap();
        if let Some(deleted) = store::find_deleted_section_by_sis(pool, course.id, sis).await? {
            if let Some(ref int_id) = integration_id {
                if store::section_integration_taken(pool, course.root_account_id, int_id, Some(deleted.id)).await? {
                    let msg = format!("INTEGRATION ID \"{int_id}\" is already in use");
                    return failed(json!({"errors": {"integration_id": [{"attribute": "integration_id", "message": msg, "type": msg}]}}));
                }
            }
            let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), course.id).await?;
            let local_deleted = scope.stored(deleted.id)?;
            let local_course = scope.stored(course.id)?;
            let mut section = store::reactivate_section(
                &mut *scope.tx,
                local_deleted,
                Some(sis),
                integration_id.as_deref(),
                now,
            )
            .await?;
            store::touch_course(&mut *scope.tx, local_course, now).await?;
            section.id = scope.returned(section.id)?;
            section.course_id = scope.returned(section.course_id)?;
            section.root_account_id = scope.returned(section.root_account_id)?;
            section.nonxlist_course_id = section.nonxlist_course_id.map(|id| scope.returned(id)).transpose()?;
            scope.tx.commit().await?;
            return render_written_section(&call, &course, &section, is_api).await.map_err(Fallback::after_write);
        }
    }

    // Build new section
    let raw_name = if override_sis_stickiness_false {
        None
    } else {
        params.get("course_section[name]").map(str::to_string)
    };
    let name = match raw_name {
        Some(n) if n.is_empty() => {
            return failed(json!({"errors": {"name": [{"attribute": "name", "message": "is too short (minimum is 1 character)", "type": "is too short (minimum is 1 character)"}]}}));
        }
        Some(n) => {
            // `validates :name, length: { maximum: maximum_string_length }`
            if n.chars().count() > 255 {
                return failed(json!({"errors": {"name": [{"attribute": "name", "message": "is too long (maximum is 255 characters)", "type": "too_long"}]}}));
            }
            n
        }
        None => {
            let course_name = course.name.as_deref().unwrap_or("");
            format!("{course_name} {}", now.format("%Y-%m-%d"))
        }
    };

    if let (Some(s), Some(e)) = (start_at, end_at) {
        if e < s {
            let msg = "End date cannot be before start date";
            return failed(json!({"errors": {"end_at": [{"attribute": "end_at", "message": msg, "type": msg}]}}));
        }
    }

    let final_sis = if can_manage_sis { sis_section_id } else { None };
    let final_int = if can_manage_sis { integration_id } else { None };

    if let Some(ref sis) = final_sis {
        if store::section_sis_taken(pool, course.root_account_id, sis, None).await? {
            let msg = format!("SIS ID \"{sis}\" is already in use");
            return failed(json!({"errors": {"sis_source_id": [{"attribute": "sis_source_id", "message": msg, "type": msg}]}}));
        }
    }
    if let Some(ref int_id) = final_int {
        if store::section_integration_taken(pool, course.root_account_id, int_id, None).await? {
            let msg = format!("INTEGRATION ID \"{int_id}\" is already in use");
            return failed(json!({"errors": {"integration_id": [{"attribute": "integration_id", "message": msg, "type": msg}]}}));
        }
    }

    // `update_account_associations_if_changed`: the new section joins the course's account chain
    let chain = store::account_chain_ids(pool, course.account_id).await?;
    let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), course.id).await?;
    let local_course = scope.stored(course.id)?;
    let local_root = scope.stored(course.root_account_id)?;
    let depths: Vec<(i64, i32)> = chain
        .iter()
        .enumerate()
        .map(|(i, &a)| Ok((scope.stored(a)?, i as i32)))
        .collect::<Result<_, canvas_db::Error>>()?;
    let mut section = store::insert_section(
        &mut *scope.tx,
        &NewSection {
            course_id: local_course,
            root_account_id: local_root,
            name: &name,
            sis_source_id: final_sis.as_deref(),
            integration_id: final_int.as_deref(),
            start_at,
            end_at,
            restrict_enrollments_to_section_dates: restrict,
            default_section: None,
        },
        now,
    )
    .await?;
    store::sync_section_account_associations(&mut *scope.tx, section.id, local_course, local_root, &depths, now).await?;
    store::touch_course(&mut *scope.tx, local_course, now).await?;
    section.id = scope.returned(section.id)?;
    section.course_id = scope.returned(section.course_id)?;
    section.root_account_id = scope.returned(section.root_account_id)?;
    section.nonxlist_course_id = section.nonxlist_course_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;

    let mut res = if html {
        // an action's redirect: `cache_buster` runs
        crate::routes::modules::redirect_302(&format!("{}/courses/{}/settings", call.origin, course.id), true)
            .map_err(Fallback::after_write)?
    } else {
        render_written_section(&call, &course, &section, is_api).await.map_err(Fallback::after_write)?
    };
    if !is_api {
        // `flash[:notice] = t("section_created", ...)`, whatever the format
        let msg = crate::i18n::t("en", "sections.section_created", "Section successfully created!", &[]);
        res = crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", &msg);
    }
    Ok(res)
}

/// `PUT /api/v1/sections/:id(.json)` and `PUT|PATCH /courses/:course_id/sections/:id`.
fn section_id(raw: &str, is_api: bool) -> Result<&str, Fallback> {
    if is_api {
        api::format::api_id(raw)
    } else {
        Ok(api::format::split(raw)?.0)
    }
}

pub async fn update(
    call: Call,
    raw_course: Option<String>,
    raw_id: String,
    is_api: bool,
    lang: Option<String>,
    accept_json: bool,
    headers: axum::http::HeaderMap,
) -> Outcome {
    // a locale settled before the browser source (`api::locale`): the
    // section JSON and redirect have no translated text, its errors do
    // SectionsController only establishes a course context for nested routes.
    let peek = match (&raw_course, section_id(&raw_id, is_api)) {
        (Some(_), Ok(id)) => load_course_and_section(&call, raw_course.as_deref(), id).await?.ok().map(|(c, _)| c),
        _ => None,
    };
    let locale =
        crate::api::locale::settled_locale(&call, peek.as_ref().map(|c| (c.locale.as_deref(), c.account_id))).await?;
    let ctx = call.ctx.clone();
    let error_locale = locale.clone().unwrap_or_else(|| "en".into());
    let mut res = update_in(call, raw_course, raw_id, is_api, lang, accept_json, locale, headers).await?;
    // a failed save sets `flash[:error]`; the HTML form's redirect has it already
    if !is_api && res.status() == axum::http::StatusCode::BAD_REQUEST {
        let msg = crate::i18n::t(&error_locale, "sections.section_update_error", "Section update failed", &[]);
        res = crate::routes::auth::session_cookie::with_flash(&ctx, res, "error", &msg);
        // the action rendered: `discard_flash_if_xhr` runs
        res.extensions_mut().insert(crate::session_sync::Filters::Ran);
    }
    Ok(res)
}

async fn update_in(
    call: Call,
    raw_course: Option<String>,
    raw_id: String,
    is_api: bool,
    lang: Option<String>,
    accept_json: bool,
    locale: Option<String>,
    _headers: axum::http::HeaderMap,
) -> Outcome {
    let settled = locale.is_some();
    if !settled {
        check_english(&call, lang.as_deref()).await?;
    }
    let html = !is_api && !accept_json;
    if let Some(res) = require_login(&call, is_api)? {
        return Ok(res);
    }
    let clean_id = section_id(&raw_id, is_api)?;
    let (course, section) = match load_course_and_section(&call, raw_course.as_deref(), clean_id).await? {
        Ok(pair) => pair,
        Err(res) if html => return html_not_found(&call, raw_course.as_deref(), res).await,
        Err(res) => return Ok(res),
    };
    if !settled && raw_course.is_some() {
        check_english_course(&call, &course).await?;
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        course_sections: vec![section.id],
        accounts: vec![AccountId(section.root_account_id)],
        ..Default::default()
    };
    let (can_update, can_manage_sis) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let s = &p.facts.group_facts.course_sections[&section.id];
            let root = p.account(AccountId(section.root_account_id));
            (
                p.grants(s, me.map(UserId), "update"),
                p.grants(root, me.map(UserId), "manage_sis"),
            )
        })
        .await?;
    if !can_update {
        if html {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
        }
        return Ok(unauthorized(&call));
    }

    let params = &call.params;
    let sis_id = if is_api {
        params.get("course_section[sis_section_id]")
    } else {
        params.get("course_section[sis_source_id]")
    };
    let integration_id = params.get("course_section[integration_id]");

    let mut new_sis = section.sis_source_id.clone();
    let mut new_int = section.integration_id.clone();
    if sis_id.is_some() || integration_id.is_some() {
        if can_manage_sis {
            if let Some(s) = sis_id {
                new_sis = if s.is_empty() { None } else { Some(s.to_string()) };
            }
            if let Some(i) = integration_id {
                new_int = if i.is_empty() { None } else { Some(i.to_string()) };
            }
        } else if is_api {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({"message": "You must have manage_sis permission to update sis attributes"}),
            )));
        }
    }

    let override_sis_stickiness_false =
        params.has("override_sis_stickiness") && !params.boolean("override_sis_stickiness");

    let language = locale.as_deref().unwrap_or("en");
    let new_name = if !override_sis_stickiness_false && params.has("course_section[name]") {
        let n = params.get("course_section[name]").unwrap_or("").to_string();
        if n.is_empty() {
            if !is_api && !accept_json {
                return failed_save_redirect(&call, &course, &section, locale.as_deref());
            }
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": {"name": [{"attribute": "name", "message": crate::i18n::t_count(language, "errors.messages.too_short", "is too short (minimum is 1 character)", "is too short (minimum is %{count} characters)", 1, &[]), "type": "too_short"}]}}),
            )));
        }
        // `validates :name, length: { maximum: maximum_string_length }`
        if n.chars().count() > 255 {
            if !is_api && !accept_json {
                return failed_save_redirect(&call, &course, &section, locale.as_deref());
            }
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"errors": {"name": [{"attribute": "name", "message": crate::i18n::t_count(language, "errors.messages.too_long", "is too long (maximum is 1 character)", "is too long (maximum is %{count} characters)", 255, &[]), "type": "too_long"}]}}))));
        }
        n
    } else {
        section.name.clone()
    };

    let new_start = if !override_sis_stickiness_false && params.has("course_section[start_at]") {
        parse_section_datetime(&call, params.value("course_section[start_at]")).await?
    } else {
        section.start_at
    };
    let new_end = if !override_sis_stickiness_false && params.has("course_section[end_at]") {
        parse_section_datetime(&call, params.value("course_section[end_at]")).await?
    } else {
        section.end_at
    };
    let new_restrict = match parse_opt_bool(params, "course_section[restrict_enrollments_to_section_dates]") {
        Some(v) => v,
        None => section.restrict_enrollments_to_section_dates,
    };

    if let (Some(s), Some(e)) = (new_start, new_end) {
        if e < s {
            if !is_api && !accept_json {
                return failed_save_redirect(&call, &course, &section, locale.as_deref());
            }
            let msg = crate::i18n::t_inferred(language, "End date cannot be before start date", &[]);
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": {"end_at": [{"attribute": "end_at", "message": msg, "type": msg}]}}),
            )));
        }
    }

    let pool = call.ctx.app.db.default_pool();
    if new_sis != section.sis_source_id {
        if let Some(ref s) = new_sis {
            if store::section_sis_taken(pool, section.root_account_id, s, Some(section.id)).await? {
                if !is_api && !accept_json {
                    return failed_save_redirect(&call, &course, &section, locale.as_deref());
                }
                let msg = crate::i18n::t(language, "course_section.sis_id_taken", "SIS ID \"%{sis_id}\" is already in use", &[("sis_id", s)]);
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({"errors": {"sis_source_id": [{"attribute": "sis_source_id", "message": msg, "type": msg}]}}),
                )));
            }
        }
    }
    if new_int != section.integration_id {
        if let Some(ref i) = new_int {
            if store::section_integration_taken(pool, section.root_account_id, i, Some(section.id)).await? {
                if !is_api && !accept_json {
                    return failed_save_redirect(&call, &course, &section, locale.as_deref());
                }
                let msg = crate::i18n::t(language, "course_section.integration_id_taken", "INTEGRATION ID \"%{integration_id}\" is already in use", &[("integration_id", i)]);
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({"errors": {"integration_id": [{"attribute": "integration_id", "message": msg, "type": msg}]}}),
                )));
            }
        }
    }

    let dates_changed = new_start != section.start_at
        || new_end != section.end_at
        || new_restrict != section.restrict_enrollments_to_section_dates;
    // `republish_course_pace_if_needed` watches `conclude_at`, which sections
    // don't have, so an end date change alone republishes nothing
    let republish = (new_start != section.start_at
        || new_restrict != section.restrict_enrollments_to_section_dates)
        && canvas_policy::facts::Settings::parse(course.settings.as_deref()).truthy("enable_course_paces");

    let now = call.ctx.clock.now_naive();
    let term = if dates_changed {
        store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?
    } else {
        None
    };
    let overrides = if dates_changed {
        store::term_overrides(pool, &[course.enrollment_term_id]).await?
    } else {
        vec![]
    };
    // `are_sis_sticky :course_id, :name, :start_at, :end_at,
    // :restrict_enrollments_to_section_dates`: a changed field sticks. The
    // column is the sorted list; the model (and its JSON) keeps the stuck
    // ones first, then the newly changed in declaration order.
    let stuck: Vec<String> = section
        .stuck_sis_fields
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter(|f| !f.is_empty())
        .map(str::to_string)
        .collect();
    let mut model_stuck = stuck.clone();
    for (field, changed) in [
        ("name", new_name != section.name),
        ("start_at", new_start != section.start_at),
        ("end_at", new_end != section.end_at),
        ("restrict_enrollments_to_section_dates", new_restrict != section.restrict_enrollments_to_section_dates),
    ] {
        if changed && !model_stuck.iter().any(|f| f == field) {
            model_stuck.push(field.to_string());
        }
    }
    let column = (model_stuck.len() != stuck.len()).then(|| {
        let mut sorted = model_stuck.clone();
        sorted.sort();
        sorted.join(",")
    });
    let mut expired = Vec::new();
    let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), course.id).await?;
    let local_section = scope.stored(section.id)?;
    let local_course = scope.stored(course.id)?;
    let mut updated = store::update_section(
        &mut *scope.tx,
        local_section,
        &UpdateSection {
            name: &new_name,
            sis_source_id: new_sis.as_deref(),
            integration_id: new_int.as_deref(),
            start_at: new_start,
            end_at: new_end,
            restrict_enrollments_to_section_dates: new_restrict,
            stuck_sis_fields: column.as_deref(),
        },
        now,
    )
    .await?;
    if column.is_some() {
        updated.stuck_sis_fields = Some(model_stuck.join(","));
    }
    if dates_changed {
        let mut scoped_course = course.clone();
        scoped_course.id = local_course;
        scoped_course.root_account_id = scope.stored(course.root_account_id)?;
        let enrollments = store::section_enrollments_for_recalc(&mut *scope.tx, local_section).await?;
        expired = recalculate_section_enrollment_states(
            &mut *scope.tx,
            &scoped_course,
            &updated,
            term.as_ref(),
            &overrides,
            &enrollments,
            now,
        )
        .await?
        .into_iter()
        .map(|id| scope.returned(id))
        .collect::<Result<Vec<_>, _>>()?;
        store::touch_section_enrollments_and_users(&mut *scope.tx, local_section, now).await?;
    }
    // `@context.touch`: the section itself on `/sections/:id`, saved just above
    if raw_course.is_some() {
        store::touch_course(&mut *scope.tx, local_course, now).await?;
    }
    updated.id = scope.returned(updated.id)?;
    updated.course_id = scope.returned(updated.course_id)?;
    updated.root_account_id = scope.returned(updated.root_account_id)?;
    updated.nonxlist_course_id = updated.nonxlist_course_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;
    for id in expired {
        super::current_state::ensure_current(pool, id, now).await.map_err(Fallback::after_write)?;
    }
    if republish {
        let paces = store::section_published_pace_ids(pool, section.id).await.map_err(Fallback::after_write)?;
        super::create_publish_progresses(&call, &paces).await?;
    }

    let mut res = if !is_api && !accept_json {
        // an action's redirect: `cache_buster` runs
        crate::routes::modules::redirect_302(&format!("{}/courses/{}/sections/{}", call.origin, course.id, updated.id), true)
            .map_err(Fallback::after_write)?
    } else {
        render_written_section(&call, &course, &updated, is_api).await.map_err(Fallback::after_write)?
    };
    if !is_api {
        // `flash[:notice] = t("section_updated", ...)`, whatever the format
        let msg = crate::i18n::t(locale.as_deref().unwrap_or("en"), "sections.section_updated", "Section successfully updated!", &[]);
        res = crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", &msg);
    }
    Ok(res)
}

/// The HTML form's failed save: `flash[:error]` and the redirect back to
/// the section.
fn failed_save_redirect(call: &Call, course: &CourseRow, section: &SectionRow, locale: Option<&str>) -> Outcome {
    let msg = crate::i18n::t(locale.unwrap_or("en"), "sections.section_update_error", "Section update failed", &[]);
    let res = crate::routes::modules::redirect_302(&format!("{}/courses/{}/sections/{}", call.origin, course.id, section.id), true)?;
    Ok(crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg))
}

/// `DELETE /api/v1/sections/:id(.json)` and `DELETE /courses/:course_id/sections/:id`.
/// CourseSection#destroy also runs destroy callbacks on rejected enrollments
/// and on overrides which have already been soft-deleted.
async fn destroy_section_children(call: &Call, course: &CourseRow, id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
    use crate::routes::assignments::overrides::destroy_override_rows;
    const SECTION_LEAD: [&str; 5] = ["set_id", "workflow_state", "assignment_version", "quiz_id", "title"];
    let pool = call.ctx.app.db.default_pool();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let enrollments = store::section_enrollments_for_recalc(&mut *pool.acquire().await?, id).await?;
    for row in enrollments {
        if row.workflow_state == "rejected" && row.kind != "StudentViewEnrollment" {
            if let Some(e) = store::enrollment_in_course(pool, course.id, row.id).await? {
                super::callbacks::transition(call.ctx.app.db.login_pool(), course, &e, super::callbacks::Event::Destroy, &zone, now).await?;
            }
        }
    }
    for (ov, assignment, state) in store::section_overrides(pool, id).await? {
        if state == "deleted" {
            if let Some(aid) = assignment {
                canvas_db::checkpoint_writes::touch_assignment(pool, aid, now).await?;
            }
            canvas_db::checkpoint_writes::delete_override_smart_alert(pool, ov).await?;
        } else if let Some(aid) = assignment {
            destroy_override_rows(pool, ov, aid, &SECTION_LEAD, &zone, now).await?;
        } else {
            canvas_db::assignments_store::destroy_object_override(pool, ov, now).await?;
            canvas_db::checkpoint_writes::delete_override_smart_alert(pool, ov).await?;
        }
    }
    Ok(())
}

async fn remove_section_from_filters(call: &Call, section: &SectionRow, now: NaiveDateTime) -> Result<(), Fallback> {
    use canvas_core::yaml::{self, Value as Yaml};
    use canvas_jobs::queue::{Strand, priority};
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
    let pool = call.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let gid = crate::routes::gradebook::global_id(shard, section.course_id).to_string();
    if !call.ctx.app.test_mode {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("CourseSection", section.id, "remove_from_gradebook_filters")
                .sender(ruby::Sender::SelfObject),
        );
        let opts = RubyOptions {
            priority: priority::LOW,
            strand: Strand::One(format!("RemoveSectionFromGradebookFilters:{gid}")),
            shard_id: ruby::shard_id_from_default(shard),
            ..RubyOptions::default()
        };
        ruby::enqueue(&mut *pool.acquire().await?, &job, &opts, now).await.map_err(Fallback::after_write)?;
        return Ok(());
    }

    fn field<'a>(value: &'a mut Yaml, name: &str) -> Option<&'a mut Yaml> {
        let (Yaml::Hash(rows) | Yaml::HashWithIndifferentAccess(rows)) = value else { return None };
        rows.iter_mut().find(|(k, _)| matches!(k, Yaml::Str(s) if s == name)).map(|(_, v)| v)
    }
    let id = section.id.to_string();
    for (user, raw) in store::section_gradebook_settings(pool, &gid).await? {
        let mut value = api::raised::yaml(&raw)?;
        if let Some(filter) = field(&mut value, "filter_rows_by").and_then(|r| field(r, "section_id"))
            && filter.as_str() == Some(&id)
        {
            *filter = Yaml::Nil;
            canvas_db::gradebook_rows::upsert_user_pref_value(pool, user, "gradebook_settings", Some(&gid), &yaml::encode(&value)).await?;
        }
    }
    Ok(())
}

pub async fn destroy(
    call: Call,
    raw_course: Option<String>,
    raw_id: String,
    is_api: bool,
    lang: Option<String>,
    accept_json: bool,
) -> Outcome {
    let html = !is_api && !accept_json;
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_login(&call, is_api)? {
        return Ok(res);
    }
    let clean_id = section_id(&raw_id, is_api)?;
    let (course, section) = match load_course_and_section(&call, raw_course.as_deref(), clean_id).await? {
        Ok(pair) => pair,
        Err(res) if html => return html_not_found(&call, raw_course.as_deref(), res).await,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        course_sections: vec![section.id],
        ..Default::default()
    };
    let can_delete = Perm::load(&call, &scope)
        .await?
        .ask(|p| p.grants(&p.facts.group_facts.course_sections[&section.id], me.map(UserId), "delete"))
        .await?;
    if !can_delete {
        if html {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
        }
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    if !store::section_is_deletable(pool, section.id).await? {
        let msg = crate::i18n::t("en", "sections.section_delete_not_allowed", "You can't delete a section that has enrollments", &[]);
        if html {
            let url = format!("{}/courses/{}/sections/{}", call.origin, course.id, section.id);
            let res = crate::routes::modules::redirect_302(&url, true)?;
            return Ok(crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg));
        }
        let body = if is_api {
            json!({"message": "You can't delete a section that has enrollments"})
        } else {
            section_web_json(&section)
        };
        let mut res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, body));
        if !is_api {
            res = crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg);
            // the action rendered: `discard_flash_if_xhr` runs
            res.extensions_mut().insert(crate::session_sync::Filters::Ran);
        }
        return Ok(res);
    }
    let now = call.ctx.clock.now_naive();
    destroy_section_children(&call, &course, section.id, now).await.map_err(Fallback::after_write)?;
    let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), course.id).await?;
    let local_section = scope.stored(section.id)?;
    let local_course = scope.stored(course.id)?;
    let mut deleted = store::soft_delete_section(&mut *scope.tx, local_section, now).await?;
    // `@context.touch`: the course under `/courses/:course_id`; on
    // `/api/v1/sections/:id` the context is the section, already touched
    if raw_course.is_some() {
        store::touch_course(&mut *scope.tx, local_course, now).await?;
    }
    deleted.id = scope.returned(deleted.id)?;
    deleted.course_id = scope.returned(deleted.course_id)?;
    deleted.root_account_id = scope.returned(deleted.root_account_id)?;
    deleted.nonxlist_course_id = deleted.nonxlist_course_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;
    remove_section_from_filters(&call, &section, now).await.map_err(Fallback::after_write)?;

    let mut res = if html {
        // an action's redirect: `cache_buster` runs
        crate::routes::modules::redirect_302(&format!("{}/courses/{}/settings", call.origin, course.id), true)
            .map_err(Fallback::after_write)?
    } else {
        render_written_section(&call, &course, &deleted, is_api).await.map_err(Fallback::after_write)?
    };
    if !is_api {
        // `flash[:notice] = t("section_deleted", ...)`, whatever the format
        let msg = crate::i18n::t("en", "sections.section_deleted", "Course section successfully deleted!", &[]);
        res = crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", &msg);
    }
    Ok(res)
}

/// `GET /courses/:course_id/sections/:id/crosslist/confirm/:new_course_id`.
pub async fn crosslist_check(
    call: Call,
    raw_course: String,
    raw_section: String,
    raw_new_course: String,
    lang: Option<String>,
) -> Outcome {
    check_english(&call, lang.as_deref()).await?;
    require_login(&call, false)?;
    let (course, section) = match load_course_and_section(&call, Some(&raw_course), api::format::segment(&raw_section)?).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();

    let new_course_str = api::format::split(&raw_new_course)?.0;
    let mut new_course = None;
    if new_course_str.chars().all(|c| c.is_ascii_digit()) && !new_course_str.is_empty() {
        if let Ok(id) = new_course_str.parse::<i64>() {
            new_course = store::course_in_root_by_id(pool, section.root_account_id, id).await?;
        }
    }
    if new_course.is_none() && !new_course_str.is_empty() {
        new_course = store::course_in_root_by_sis(pool, section.root_account_id, new_course_str).await?;
    }

    let Some(nc) = new_course else {
        return Ok(no_store(call.json(json!({"allowed": false}))));
    };
    // Check master course on raw param (matches Ruby `where(course_id: params[:new_course_id])`)
    let is_master = if let Ok(id) = new_course_str.parse::<i64>() {
        store::is_master_course(pool, id).await?
    } else {
        false
    };
    if is_master {
        return Ok(no_store(call.json(json!({"allowed": false}))));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id), CourseId(nc.id)],
        course_sections: vec![section.id],
        ..Default::default()
    };
    let allowed = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            p.grants(&p.facts.group_facts.course_sections[&section.id], me.map(UserId), "update")
                && p.grants(&p.facts.courses[&CourseId(nc.id)], me.map(UserId), "manage")
        })
        .await?;
    if !allowed {
        return Ok(no_store(call.json(json!({"allowed": false}))));
    }
    let course_raw = store::course_row_json(pool, nc.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_raw = store::account_row_json(pool, nc.account_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let mut course_obj = normalize_ar_row_json(&course_raw, &["settings", "tab_configuration"], true)?;
    let mut account_obj = normalize_ar_row_json(&account_raw, &["settings"], true)?;
    // Apply Account default getters matching ActiveRecord `as_json`
    if account_obj.get("default_storage_quota").is_none_or(Value::is_null) {
        account_obj.insert("default_storage_quota".into(), json!(500_000_000_i64));
    }
    if account_obj.get("default_user_storage_quota").is_none_or(Value::is_null) {
        account_obj.insert("default_user_storage_quota".into(), json!(50_000_000_i64));
    }
    if account_obj.get("default_group_storage_quota").is_none_or(Value::is_null) {
        account_obj.insert("default_group_storage_quota".into(), json!(50_000_000_i64));
    }
    if account_obj.get("default_time_zone").is_none_or(Value::is_null) {
        account_obj.insert("default_time_zone".into(), json!("Etc/UTC"));
    }
    // Apply Course default getters matching ActiveRecord `as_json`
    let acct_quota = account_obj
        .get("default_storage_quota")
        .cloned()
        .unwrap_or_else(|| json!(500_000_000_i64));
    if course_obj.get("storage_quota").is_none_or(Value::is_null) {
        course_obj.insert("storage_quota".into(), acct_quota);
    }
    let acct_tz = account_obj
        .get("default_time_zone")
        .cloned()
        .unwrap_or_else(|| json!("Etc/UTC"));
    if course_obj.get("time_zone").is_none_or(Value::is_null) {
        course_obj.insert("time_zone".into(), acct_tz);
    }
    if course_obj.get("tab_configuration").is_none_or(Value::is_null) {
        course_obj.insert("tab_configuration".into(), Value::Array(vec![]));
    }
    let forum_att = course_obj
        .get("settings")
        .and_then(|s| s.get("allow_student_forum_attachments"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    course_obj.insert("allow_student_forum_attachments".into(), json!(forum_att));
    course_obj.remove("uuid");
    let section_obj = section_web_json(&section)
        .as_object()
        .and_then(|m| m.get("course_section"))
        .cloned()
        .expect("section_web_json has course_section");
    Ok(no_store(call.json(json!({
        "allowed": true,
        "section": section_obj,
        "course": Value::Object(course_obj),
        "account": Value::Object(account_obj),
    }))))
}

fn normalize_ar_row_json(
    raw: &str,
    yaml_cols: &[&str],
    has_stuck_sis_fields: bool,
) -> Result<Map<String, Value>, Fallback> {
    let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(raw) else {
        unreachable!("row_to_json is a JSON object")
    };
    for (k, v) in m.iter_mut() {
        if let Value::String(s) = v {
            if (k.ends_with("_at") || k.ends_with("_date")) && s.len() >= 19 && s.as_bytes()[10] == b'T' {
                if let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
                    *v = Value::String(api::json::time(t.and_utc()));
                }
            }
        }
    }
    for &col in yaml_cols {
        if let Some(val) = m.get(col) {
            match val {
                Value::Null => {
                    if col == "settings" {
                        m.insert(col.into(), Value::Object(Map::new()));
                    }
                }
                Value::String(s) => {
                    let parsed = crate::api::raised::yaml(s)?;
                    m.insert(col.into(), yaml_to_json(&parsed)?);
                }
                _ => {}
            }
        }
    }
    if has_stuck_sis_fields {
        if let Some(val) = m.get("stuck_sis_fields") {
            let stuck: Vec<Value> = match val {
                Value::String(s) => s
                    .split(',')
                    .filter(|f| !f.is_empty())
                    .map(|f| Value::String(f.to_string()))
                    .collect(),
                _ => vec![],
            };
            m.insert("stuck_sis_fields".into(), Value::Array(stuck));
        }
    }
    Ok(m)
}

fn yaml_to_json(y: &canvas_core::yaml::Value) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(y)
}

/// `POST /api/v1/sections/:id/crosslist/:new_course_id(.json)` and
/// `POST /courses/:course_id/sections/:id/crosslist`.
pub async fn crosslist(
    call: Call,
    raw_course: Option<String>,
    raw_section: String,
    raw_new_course: Option<String>,
    is_api: bool,
    lang: Option<String>,
    accept_json: bool,
) -> Outcome {
    let html = !is_api && !accept_json;
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_login(&call, is_api)? {
        return Ok(res);
    }
    let (course, section) = match load_course_and_section(&call, raw_course.as_deref(), if is_api { api::format::api_segment(&raw_section)? } else { api::format::segment(&raw_section)? }).await? {
        Ok(pair) => pair,
        Err(res) if html => return html_not_found(&call, raw_course.as_deref(), res).await,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;

    let nc_raw = match raw_new_course.as_deref() {
        Some(s) => crate::api::format::api_id(s)?.to_string(),
        None => call
            .params
            .get("new_course_id")
            .unwrap_or("")
            .to_string(),
    };
    let new_course = match api_find_course_in_root(&call, section.root_account_id, &nc_raw).await? {
        Ok(c) => c,
        Err(res) if html && res.status() == StatusCode::NOT_FOUND => {
            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
        }
        Err(res) => return Ok(res),
    };

    if call.params.has("override_sis_stickiness") && !call.params.boolean("override_sis_stickiness") {
        return render_written_section(&call, &course, &section, is_api).await;
    }

    let pool = call.ctx.app.db.default_pool();
    if store::is_master_course(pool, new_course.id).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({"error": "cannot crosslist into blueprint courses"}),
        )));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id), CourseId(new_course.id)],
        course_sections: vec![section.id],
        ..Default::default()
    };
    let (can_update, can_manage_new) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            (
                p.grants(&p.facts.group_facts.course_sections[&section.id], me.map(UserId), "update"),
                p.grants(&p.facts.courses[&CourseId(new_course.id)], me.map(UserId), "manage"),
            )
        })
        .await?;
    if !can_update || !can_manage_new {
        if html {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
        }
        return Ok(unauthorized(&call));
    }
    // `flash[:notice] = t("section_crosslisted", ...)`, whatever the format
    let notice = crate::i18n::t("en", "sections.section_crosslisted", "Section successfully cross-listed!", &[]);

    if section.course_id == new_course.id {
        if html {
            return section_redirect(&call, new_course.id, section.id, &notice);
        }
        let res = render_written_section(&call, &course, &section, is_api).await?;
        return Ok(if is_api { res } else { crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", &notice) });
    }

    let nonxlist = section.nonxlist_course_id.or(Some(section.course_id));
    let updated = move_section_full(
        &call,
        pool,
        &course,
        &section,
        &new_course,
        nonxlist,
        false,
        me,
        is_api,
    )
    .await?;

    if html {
        return section_redirect(&call, new_course.id, updated.id, &notice).map_err(Fallback::after_write);
    }
    let res = render_written_section(&call, &new_course, &updated, is_api).await.map_err(Fallback::after_write)?;
    Ok(if is_api { res } else { crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", &notice) })
}

/// `DELETE /api/v1/sections/:id/crosslist(.json)` and
/// `DELETE /courses/:course_id/sections/:id/crosslist`.
pub async fn uncrosslist(
    call: Call,
    raw_course: Option<String>,
    raw_section: String,
    is_api: bool,
    lang: Option<String>,
    accept_json: bool,
) -> Outcome {
    let html = !is_api && !accept_json;
    check_english(&call, lang.as_deref()).await?;
    if let Some(res) = require_login(&call, is_api)? {
        return Ok(res);
    }
    let (course, section) = match load_course_and_section(&call, raw_course.as_deref(), if is_api { api::format::api_segment(&raw_section)? } else { api::format::segment(&raw_section)? }).await? {
        Ok(pair) => pair,
        Err(res) if html => return html_not_found(&call, raw_course.as_deref(), res).await,
        Err(res) => return Ok(res),
    };
    check_english_course(&call, &course).await?;

    let Some(orig_course_id) = section.nonxlist_course_id else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "section is not cross-listed"}),
        )));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(orig_course) = store::course_by_id(pool, orig_course_id).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "section is not cross-listed"}),
        )));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id), CourseId(orig_course.id)],
        course_sections: vec![section.id],
        ..Default::default()
    };
    let (can_update, can_manage_orig) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            (
                p.grants(&p.facts.group_facts.course_sections[&section.id], me.map(UserId), "update"),
                p.grants(&p.facts.courses[&CourseId(orig_course.id)], me.map(UserId), "manage"),
            )
        })
        .await?;
    if !can_update || !can_manage_orig {
        if html {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
        }
        return Ok(unauthorized(&call));
    }
    let notice = || crate::i18n::t_inferred("en", "Section successfully de-cross-listed!", &[]);

    if call.params.has("override_sis_stickiness") && !call.params.boolean("override_sis_stickiness") {
        if html {
            return section_redirect(&call, orig_course.id, section.id, &notice());
        }
        return render_written_section(&call, &course, &section, is_api).await;
    }

    let restore_deleted = orig_course.workflow_state == "deleted";
    let updated = move_section_full(
        &call,
        pool,
        &course,
        &section,
        &orig_course,
        None,
        restore_deleted,
        me,
        is_api,
    )
    .await?;

    if html {
        return section_redirect(&call, orig_course.id, updated.id, &notice()).map_err(Fallback::after_write);
    }
    render_written_section(&call, &orig_course, &updated, is_api).await.map_err(Fallback::after_write)
}

fn course_setting_bool(course: &CourseRow, key: &str) -> bool {
    let Some(raw) = course.settings.as_deref() else {
        return false;
    };
    let Ok(y) = canvas_core::yaml::decode(raw) else {
        return false;
    };
    let sym = format!(":{key}");
    y.get(key)
        .or_else(|| y.get(&sym))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

async fn recalculate_section_enrollment_states(
    conn: &mut canvas_db::PgConnection,
    course: &CourseRow,
    section: &SectionRow,
    term: Option<&store::TermRow>,
    overrides: &[store::TermOverrideRow],
    enrollments: &[store::SectionEnrollmentForRecalc],
    now: NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    // temporary enrollments past their end: their ending runs after the
    // caller's transaction (`ensure_current` on the invalidated state)
    let mut expired = Vec::new();
    let restrict_future = course_setting_bool(course, "restrict_student_future_view");
    let restrict_past = course_setting_bool(course, "restrict_student_past_view");
    for e in enrollments {
        let invalidateable = e.current_state.as_deref().is_none_or(|s| {
            matches!(
                s,
                "pending_invited" | "pending_active" | "invited" | "active" | "completed" | "inactive"
            )
        });
        if !invalidateable {
            continue;
        }
        let (es_state, es_start, es_until) = super::api::compute_enrollment_state(
            &e.workflow_state,
            &e.kind,
            e.start_at,
            e.end_at,
            course,
            section,
            term,
            overrides,
            now,
        );
        if e.temporary_enrollment_pairing_id.is_some() && es_state == "completed" {
            store::invalidate_enrollment_state(&mut *conn, e.id).await?;
            expired.push(e.id);
            continue;
        }
        // `invalidate_states` (update_all), then the recalculation's save
        store::invalidate_enrollment_state(&mut *conn, e.id).await?;
        let view_restrictable = matches!(e.kind.as_str(), "StudentEnrollment" | "ObserverEnrollment");
        let restricted_access = if view_restrictable {
            if matches!(es_state.as_str(), "pending_invited" | "pending_active") {
                restrict_future
            } else if es_state == "completed" {
                restrict_past
            } else {
                false
            }
        } else {
            false
        };
        store::upsert_enrollment_state(
            &mut *conn,
            e.id,
            course.root_account_id,
            &es_state,
            es_start,
            es_until,
            restricted_access,
            now,
        )
        .await?;
    }
    Ok(expired)
}

#[allow(clippy::too_many_arguments)]
async fn move_section_full(
    call: &Call,
    pool: &canvas_db::PgPool,
    old_course: &CourseRow,
    section: &SectionRow,
    target_course: &CourseRow,
    new_nonxlist: Option<i64>,
    restore_deleted: bool,
    me: Option<i64>,
    is_api: bool,
) -> Result<SectionRow, Fallback> {
    let now = call.ctx.clock.now_naive();
    let term = store::term_by_id(pool, target_course.root_account_id, target_course.enrollment_term_id).await?;
    let overrides = store::term_overrides(pool, &[target_course.enrollment_term_id]).await?;
    let target_chain_full = store::account_chain_ids(pool, target_course.account_id).await?;
    // in Rails' insert order: the target chain, then the original course's extras
    let mut account_depths: Vec<(i64, i32)> = target_chain_full.iter().enumerate().map(|(i, &a)| (a, i as i32)).collect();
    if let Some(nx_cid) = new_nonxlist {
        let nx_acct_id = if nx_cid == old_course.id {
            Some(old_course.account_id)
        } else {
            store::course_by_id(pool, nx_cid).await?.map(|c| c.account_id)
        };
        if let Some(nx_aid) = nx_acct_id {
            for (idx, &aid) in store::account_chain_ids(pool, nx_aid).await?.iter().enumerate() {
                let d = idx as i32;
                match account_depths.iter_mut().find(|(a, _)| *a == aid) {
                    Some((_, cur)) => *cur = (*cur).min(d),
                    None => account_depths.push((aid, d)),
                }
            }
        }
    }
    let target_chain = if old_course.account_id != target_course.account_id {
        target_chain_full
    } else {
        vec![]
    };

    let login_pool = call.ctx.app.db.login_pool();
    let mut effective_target = target_course.clone();
    let mut crosslist_expired = Vec::new();
    let mut slm_users = Vec::new();
    let mut foreign_touches = Vec::new();
    let mut scope = canvas_db::shards::WriteScope::for_parent(login_pool, target_course.id).await?;
    let local_section = scope.stored(section.id)?;
    let local_old_course = scope.stored(old_course.id)?;
    let local_target_course = scope.stored(target_course.id)?;
    let local_target_root = scope.stored(target_course.root_account_id)?;
    let local_target_account = scope.stored(target_course.account_id)?;
    let local_nonxlist = new_nonxlist.map(|id| scope.stored(id)).transpose()?;
    let local_depths: Vec<(i64, i32)> = account_depths
        .iter()
        .map(|&(a, d)| Ok((scope.stored(a)?, d)))
        .collect::<Result<_, canvas_db::Error>>()?;
    let local_target_chain: Vec<i64> = target_chain
        .iter()
        .map(|&a| scope.stored(a))
        .collect::<Result<_, canvas_db::Error>>()?;
    if restore_deleted {
        store::restore_deleted_course_claimed(&mut *scope.tx, local_target_course, now).await?;
        effective_target.workflow_state = "claimed".to_string();
        if let Some(uid) = me {
            let mut rnd = [0u8; 16];
            let _ = getrandom::fill(&mut rnd);
            let uuid = format!(
                "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
                u32::from_be_bytes([rnd[0], rnd[1], rnd[2], rnd[3]]),
                u16::from_be_bytes([rnd[4], rnd[5]]),
                (u16::from_be_bytes([rnd[6], rnd[7]]) & 0x0fff) | 0x4000,
                (u16::from_be_bytes([rnd[8], rnd[9]]) & 0x3fff) | 0x8000,
                u64::from_be_bytes([0, 0, rnd[10], rnd[11], rnd[12], rnd[13], rnd[14], rnd[15]]),
            );
            let rec = canvas_db::courses_rows::CourseAuditRecord {
                uuid: &uuid,
                account_id: local_target_account,
                course_id: local_target_course,
                data_json: "{}",
                event_source: if is_api { "api" } else { "manual" },
                event_type: "claimed",
                request_id: "",
                user_id: Some(scope.stored(uid)?),
                created_at: now,
            };
            let _ = canvas_db::courses_rows::insert_course_audit_record(&mut *scope.tx, &rec)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    // `maybe_touch_all_enrollments` (before_save, on the course change)
    store::touch_section_enrollments_and_users(&mut *scope.tx, local_section, now).await?;
    let mut updated = store::move_section_to_course(
        &mut *scope.tx,
        local_section,
        local_target_course,
        local_target_root,
        local_nonxlist,
        now,
    )
    .await?;
    store::sync_section_account_associations(
        &mut *scope.tx,
        local_section,
        local_target_course,
        local_target_root,
        &local_depths,
        now,
    )
    .await?;
    store::delete_section_overrides_and_visibilities(&mut *scope.tx, local_section, now).await?;

    let enrollments = store::section_enrollments_for_recalc(&mut *scope.tx, local_section).await?;
    if !enrollments.is_empty() {
        store::move_section_enrollments(&mut *scope.tx, local_section, local_target_course, local_target_root).await?;
        let mut user_ids: Vec<i64> = enrollments.iter().map(|e| e.user_id).collect();
        user_ids.sort_unstable();
        user_ids.dedup();
        slm_users = user_ids.clone();
        store::carry_over_and_auto_add_favorites(
            &mut *scope.tx,
            &user_ids,
            local_old_course,
            local_target_course,
            local_target_root,
            now,
        )
        .await?;
        let mut scoped_target = effective_target.clone();
        scoped_target.id = local_target_course;
        scoped_target.root_account_id = local_target_root;
        crosslist_expired = recalculate_section_enrollment_states(
            &mut *scope.tx,
            &scoped_target,
            &updated,
            term.as_ref(),
            &overrides,
            &enrollments,
            now,
        )
        .await?
        .into_iter()
        .map(|id| scope.returned(id))
        .collect::<Result<Vec<_>, _>>()?;
        if !local_target_chain.is_empty() {
            for &uid in &user_ids {
                store::ensure_user_account_associations(
                    &mut *scope.tx,
                    uid,
                    &local_target_chain,
                    local_target_root,
                    now,
                )
                .await?;
            }
        }
        for &uid in &user_ids {
            if canvas_core::id::GlobalId(uid).shard() == 0 {
                store::touch_user(&mut *scope.tx, uid, now).await?;
            } else {
                foreign_touches.push(scope.returned(uid)?);
            }
        }
    }
    store::touch_course_assignments(&mut *scope.tx, local_old_course, local_target_course, now).await?;
    updated.id = scope.returned(updated.id)?;
    updated.course_id = scope.returned(updated.course_id)?;
    updated.root_account_id = scope.returned(updated.root_account_id)?;
    updated.nonxlist_course_id = updated.nonxlist_course_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;
    for uid in foreign_touches {
        store::touch_home_user(login_pool, uid, now).await.map_err(Fallback::after_write)?;
    }
    for id in crosslist_expired {
        super::current_state::ensure_current(pool, id, now).await.map_err(Fallback::after_write)?;
    }
    // `SubmissionLifecycleManager.recompute_users_for_course(user_ids, course, update_grades: true)`
    let owner = canvas_db::shards::ActiveShard::for_parent(login_pool, target_course.id).await.map_err(Fallback::after_write)?;
    let aids = canvas_db::courses_rows::course_active_assignment_ids(&owner.pool, local_target_course).await.map_err(Fallback::after_write)?;
    canvas_db::modules_rows::recompute_slm_for_users_with_grades(&owner.pool, local_target_course, local_target_root, &aids, &slm_users, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(updated)
}

async fn render_written_section(
    call: &Call,
    course: &CourseRow,
    section: &SectionRow,
    is_api: bool,
) -> Outcome {
    if is_api {
        let mut list = render_sections_json(call, course.id, &[section.id], &[]).await?;
        Ok(call.json(list.remove(0)))
    } else {
        Ok(call.json(section_web_json(section)))
    }
}

/// The HTML form's `RecordNotFound` from `require_context`/`require_section`
/// (or a later `api_find`): the 404 page, in the course when it was found.
async fn html_not_found(call: &Call, raw_course: Option<&str>, res: Response) -> Outcome {
    if res.status() != StatusCode::NOT_FOUND {
        return Ok(res);
    }
    let course = match raw_course {
        Some(rc) => api_find_course(call, rc).await?.ok(),
        None => None,
    };
    Err(match course {
        Some(c) => Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", c.id, None)),
        None => Fallback::NOT_FOUND,
    })
}

/// The `require_user` ApplicationController hoists: a web request goes to
/// the login page, an API one gets its 401.
fn require_login(call: &Call, is_api: bool) -> Result<Option<Response>, Fallback> {
    if !is_api && call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    require_user(call)
}

/// `flash[:notice]` and the HTML form's redirect to the section in `course_id`.
fn section_redirect(call: &Call, course_id: i64, section_id: i64, notice: &str) -> Outcome {
    let url = format!("{}/courses/{course_id}/sections/{section_id}", call.origin);
    // an action's redirect: `cache_buster` runs
    let res = crate::routes::modules::redirect_302(&url, true)?;
    Ok(crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", notice))
}

/// Loads `(course, section)` matching `SectionsController#require_context` + `#require_section`.
async fn load_course_and_section(
    call: &Call,
    raw_course: Option<&str>,
    raw_section: &str,
) -> Result<Result<(CourseRow, SectionRow), Response>, Fallback> {
    if let Some(rc) = raw_course {
        let course = match api_find_course(call, rc).await? {
            Ok(c) => c,
            Err(res) => return Ok(Err(res)),
        };
        let section = match api_find_course_section(call, course.id, raw_section).await? {
            Ok(s) => s,
            Err(res) => return Ok(Err(res)),
        };
        Ok(Ok((course, section)))
    } else {
        let section = match api_find_section(call, raw_section).await? {
            Ok(s) => s,
            Err(res) => return Ok(Err(res)),
        };
        if section.workflow_state == "deleted" {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        let pool = call.ctx.app.db.default_pool();
        let Some(course) = store::course_by_id(pool, section.course_id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        if course.workflow_state == "deleted" {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        Ok(Ok((course, section)))
    }
}

#[allow(dead_code)]
fn _keep_imports() {
    let _ = (accept_language, local_id, unauthorized_with_no_cache);
}

// ---------------------------------------------------------------------------
// `GET /courses/:course_id/sections/:id` HTML (`SectionsController#show`)
// ---------------------------------------------------------------------------

const SECTION_SHOW_RIGHTS: &[&'static str] = &[
    "read",
    "manage",
    "read_sis",
    "read_roster",
    "manage_students",
    "allow_course_admin_actions",
    "manage_grades",
    "view_all_grades",
];

fn masked_csrf(token: &canvas_core::csrf::Raw) -> String {
    let mut pad = [0u8; 32];
    let _ = getrandom::fill(&mut pad);
    canvas_core::csrf::mask(token, pad)
}

fn friendly_datetime_html(_locale: &str, dt: crate::time_parse::WideTime, now: NaiveDateTime) -> String {
    let text = html_escape(&crate::page::dates::event(dt, now));
    let title = crate::page::dates::title(dt, now);
    format!("<time data-html-tooltip-title=\"{title}\" data-tooltip=\"top\">{text}</time>")
}

/// `t('<kind>_enrollment', {one: '1 <Kind> Enrollment', other: '%{count} <Kind> Enrollments'}, count:)`.
fn pluralize_enrollment(locale: &str, count: i64, kind: &str) -> String {
    let key = format!("sections.show.{}_enrollment", kind.to_ascii_lowercase());
    crate::i18n::t_count(locale, &key, &format!("1 {kind} Enrollment"), &format!("%{{count}} {kind} Enrollments"), count, &[])
}

pub async fn web_show_html(
    req: Req,
    raw_course: String,
    raw_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let raw_id = crate::api::format::split(&raw_id)?.0.to_string();

    let mut req = req;
    req.ctx.localized = true;
    // require_user (a logged-out viewer falls back here), require_context, then
    // require_section's `api_find(@context.active_course_sections, id)`
    let shell = Shell::load(&req).await?;
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let Some(section_id) = crate::api::find::section_id(&req.ctx, &raw_id).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    };
    let ctx = CourseShell::load(&req, &shell, course_id, SECTION_SHOW_RIGHTS).await?;
    ctx.configure_dates(&shell)?;
    // `sections/show` in the page's locale (scope `sections.show`)
    let l = shell.locale.as_str();
    let t = |key: &str, default: &str| html_escape(&crate::i18n::t(l, &format!("sections.show.{key}"), default, &[]));
    let ti = |default: &str| html_escape(&crate::i18n::t_inferred(l, default, &[]));
    let label = |key: &str, default: &str| {
        html_escape(&crate::i18n::before_label(l, &crate::i18n::t(l, &format!("sections.show.labels.{key}"), default, &[])))
    };
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let me = shell.user.id;

    // `api_find(@context.active_course_sections, id)` raises `RecordNotFound`
    let Some(section) = store::course_section_by_id(pool, course_id, section_id).await?.filter(|s| s.workflow_state != "deleted") else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    };
    let Some(course) = store::course_by_id(pool, course_id).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    };
    let nonxlist_course = match section.nonxlist_course_id {
        Some(ncid) => store::course_by_id(pool, ncid).await?,
        None => None,
    };

    // Check section & related permissions
    let mut courses_scope = vec![CourseId(course.id)];
    if let Some(ref nc) = nonxlist_course {
        if nc.id != course.id {
            courses_scope.push(CourseId(nc.id));
        }
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: courses_scope,
        course_sections: vec![section.id],
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
            AccountId(shell.site_admin),
        ],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut pf = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
    let (can_read, can_update, can_manage_nonxlist, can_manage_sis) = pf
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let s = facts.group_facts.course_sections.get(&section.id);
            let read = s.is_some_and(|sec| p.grants(sec, Some(UserId(me)), "read"));
            let upd = s.is_some_and(|sec| p.grants(sec, Some(UserId(me)), "update"));
            let nx = nonxlist_course.as_ref().is_some_and(|nc| {
                facts
                    .courses
                    .get(&CourseId(nc.id))
                    .is_some_and(|c| p.grants(c, Some(UserId(me)), "manage_sections_edit"))
            });
            let sis = p.grants(p.account(AccountId(course.root_account_id)), Some(UserId(me)), "manage_sis");
            (read, upd, nx, sis)
        })
        .await
        .map_err(crate::api::raised::db_err)?;

    if !can_read {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    }

    if matches!(crate::page::page_suffix(&req.path), Some(f) if f != "html") {
        return Err(Fallback::unknown_format_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    }
    let (active_cnt, completed_cnt, pending_cnt, student_cnt) =
        store::section_show_enrollment_counts(pool, section.id).await?;

    let mut env = Map::new();
    if ctx.can("manage") {
        let acct_chain = store::account_chain_ids(pool, course.account_id).await?;
        insert_student_context_cards_js_env(
            &mut env,
            pool,
            &shell.base_url,
            ToolContext::Course(course.id),
            &acct_chain,
            |r| Some(ctx.can(r)),
            ctx.analytics_2,
        )
        .await?;
    }

    // Build right_side
    let mut right_side = String::new();
    if can_update {
        right_side.push_str(
            &format!("<a href=\"#\" class=\"btn button-sidebar-wide edit_section_link\"><i class=\"icon-edit\"></i> {}</a>\n", t("buttons.edit_section", "Edit Section")),
        );
        if let Some(ref nc) = nonxlist_course {
            if can_manage_nonxlist {
                let props = json!({
                    "courseName": nc.name,
                    "enrollmentsCount": student_cnt,
                    "sectionId": section.id.to_string(),
                    "courseId": course.id.to_string(),
                    "nonxlistCourseId": nc.id.to_string(),
                });
                let props_esc = html_escape(&props.to_string());
                right_side.push_str(&format!(
                    "<div id=\"uncrosslist_link_button_container\" data-props=\"{props_esc}\"\n></div>\n"
                ));
            }
        }
        let crosslist_props = json!({
            "sectionId": section.id.to_string(),
            "isAlreadyCrosslisted": section.nonxlist_course_id.is_some(),
            "nonxlistCourseId": section.nonxlist_course_id.map(|id| id.to_string()),
            "nonxlistCourseName": nonxlist_course.as_ref().and_then(|c| c.name.as_deref()),
            "enrollmentsCount": student_cnt,
            "manageableCoursesUrl": format!("/users/{me}/manageable_courses.json"),
            "confirmCrosslistUrl": format!("/courses/{}/sections/{}/crosslist/confirm/:id", course.id, section.id),
            "crosslistUrl": format!("/courses/{}/sections/{}/crosslist", course.id, section.id),
        });
        let cl_esc = html_escape(&crosslist_props.to_string());
        right_side.push_str(&format!(
            "<div id=\"crosslist_link_button_container\" data-props=\"{cl_esc}\"\n></div>\n"
        ));
    }
    right_side.push_str(&format!(
        "<a href=\"/courses/{}/settings\" class=\"btn button-sidebar-wide\"><i class=\"icon-settings\"></i> {}</a>\n",
        course.id,
        t("buttons.back_to_course", "Back to Course Settings")
    ));

    // Build main content (`app/views/sections/show.html.erb`)
    let csrf_input = if req.ctx.csrf.protect {
        format!(
            "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
            html_escape(&masked_csrf(&req.ctx.csrf.token))
        )
    } else {
        String::new()
    };
    let sec_name_esc = html_escape(&section.name);
    let show_sis = (section.sis_source_id.as_deref().is_some_and(|s| !s.is_empty()) && ctx.can("read_sis"))
        || can_manage_sis;
    let start_iso = section
        .start_at
        .map(|d| d.utc_iso())
        .unwrap_or_default();
    let end_iso = section
        .end_at
        .map(|d| d.utc_iso())
        .unwrap_or_default();
    let checked_attr = if section.restrict_enrollments_to_section_dates.unwrap_or(false) {
        " checked=\"checked\""
    } else {
        ""
    };
    let can_roster = ctx.can("read_roster")
        || ctx.can("manage_students")
        || ctx.can("allow_course_admin_actions");

    let mut content = String::with_capacity(4096);
    content.push_str(&section_show_css(l));
    content.push_str(&format!(
        "<form class=\"edit_course_section\" id=\"edit_section_form\" style=\"display: none;\" action=\"/courses/{}/sections/{}\" accept-charset=\"UTF-8\" method=\"post\">\
         <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\
         <input type=\"hidden\" name=\"_method\" value=\"patch\" autocomplete=\"off\" />\
         {csrf_input}\n\
         <table class=\"formtable\">\n\
           <tr>\n\
             <td><label for=\"course_section_name\">Section Name<abbr>*</abbr>:</label></td>\n\
             <td><input aria-describedby=\"course_section_name_errors\" type=\"text\" value=\"{sec_name_esc}\" name=\"course_section[name]\" id=\"course_section_name\" /><div id=\"course_section_name_errors\"></div></td>\n\
           </tr>\n",
        course.id, section.id
    ));
    if show_sis {
        let sis_esc = html_escape(section.sis_source_id.as_deref().unwrap_or(""));
        content.push_str(&format!(
            "  <tr>\n    <td><label for=\"course_section_sis_source_id\">{}</label></td>\n    <td><span class=\"course_form\">",
            label("sis_source_id", "SIS ID")
        ));
        if can_manage_sis {
            // `f.text_field` leaves `value` out for a nil value
            let value = section.sis_source_id.as_ref().map_or(String::new(), |_| format!(" value=\"{sis_esc}\""));
            content.push_str(&format!(
                "<input style=\"width: 50px;\" title=\"SIS ID\"{value} type=\"text\" name=\"course_section[sis_source_id]\" id=\"course_section_sis_source_id\" />"
            ));
        } else {
            content.push_str(&sis_esc);
        }
        content.push_str("</span></td>\n  </tr>\n");
    }
    content.push_str(&format!(
        "  <tr>\n\
             <td></td>\n\
             <td>\n\
             <div style=\"font-size: 0.8em;\">\n\
             {changing}\n\
             </div>\n\
             </td>\n\
           </tr>\n\
           <tr>\n\
             <td>\n\
               <label for=\"course_section_start_at\">{starts}</label>\n\
               <label class=\"screenreader-only\" id=\"section_starts_at_label\">\n\
               {starts_at}\n\
               {prompt}\n\
               </label>\n\
             </td>\n\
             <td>\n\
               <input type=\"hidden\" name=\"start_datetime_value\" id=\"start_datetime_value\" value=\"{start_iso}\" autocomplete=\"off\" />\n\
               <div id=\"course_section_start_datetime_input\"></div>\n\
             </td>\n\
           </tr>\n\
           <tr>\n\
             <td>\n\
               <label for=\"course_section_end_at\">{ends}</label>\n\
               <label class=\"screenreader-only\" id=\"section_ends_at_label\">\n\
               {ends_at}\n\
               {prompt}\n\
               </label>\n\
             </td>\n\
             <td>\n\
               <input type=\"hidden\" name=\"end_datetime_value\" id=\"end_datetime_value\" value=\"{end_iso}\" autocomplete=\"off\" />\n\
               <div id=\"course_section_end_datetime_input\"></div>\n\
             </td>\n\
           </tr>\n\
           <tr>\n\
             <td></td>\n\
             <td>\n\
               <input name=\"course_section[restrict_enrollments_to_section_dates]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" />\
               <input aria-describedby=\"restrict-enrollments-description\" type=\"checkbox\" value=\"1\"{checked_attr} name=\"course_section[restrict_enrollments_to_section_dates]\" id=\"course_section_restrict_enrollments_to_section_dates\" />\n\
               <label for=\"course_section_restrict_enrollments_to_section_dates\">{restrict}</label>\n\
               <div style=\"font-size: 0.8em;\" id=\"restrict-enrollments-description\">\n\
               {read_only}\n\
               </div>\n\
             </td>\n\
           </tr>\n\
           <tr>\n\
             <td colspan=\"2\">\n\
               <div class=\"form-actions\">\n\
                 <button type=\"button\" class=\"btn cancel_button button-secondary\">{cancel}</button>\n\
                 <button type=\"submit\" class=\"btn btn-primary submit_button\">{update}</button>\n\
               </div>\n\
             </td>\n\
           </tr>\n\
         </table>\n\
         </form><h2 id=\"section_name\">{sec_name_esc}</h2>\n\
         <div style=\"margin-bottom: 20px;\">\n\
           <div id=\"enrollments_div\">\n\
             <table id=\"enrollment_table\">\n",
        changing = ti("Changing section dates may override course and term availability settings and placement in the Courses page and Dashboard. Please confirm term and course dates before modifying section dates."),
        starts = label("start_at", "Starts"),
        starts_at = ti("Section starts at"),
        ends = label("end_at", "Ends"),
        ends_at = ti("Section ends at"),
        prompt = html_escape(&crate::i18n::datepicker_screenreader_prompt(l)),
        restrict = ti("Students can only participate in the course between these dates"),
        read_only = ti("When selected, the course section is in a read-only state outside these dates."),
        cancel = t("buttons.cancel", "Cancel"),
        update = t("buttons.update_section", "Update Section"),
    ));
    if pending_cnt > 0 {
        content.push_str(&format!(
            "<tr>\n<td class=\"pending_enrollments\">{}</td>\n</tr>\n",
            html_escape(&pluralize_enrollment(l, pending_cnt, "Pending"))
        ));
    }
    if active_cnt > 0 {
        content.push_str(&format!(
            "<tr>\n<td class=\"active_enrollments\">{}</td>\n</tr>\n",
            html_escape(&pluralize_enrollment(l, active_cnt, "Active"))
        ));
    }
    if completed_cnt > 0 {
        content.push_str(&format!(
            "<tr>\n<td class=\"completed_enrollments\">{}</td>\n</tr>\n",
            html_escape(&pluralize_enrollment(l, completed_cnt, "Completed"))
        ));
    }
    content.push_str("    </table>\n  </div>\n");
    if show_sis {
        let sis_esc = html_escape(section.sis_source_id.as_deref().unwrap_or(""));
        content.push_str(&format!(
            "  <div>{} <span class=\"sis_source_id\">{sis_esc}</span></div>\n",
            label("sis_id", "SIS ID")
        ));
    }
    if section.start_at.is_some() || section.end_at.is_some() {
        content.push_str("  <div>\n");
        match (section.start_at, section.end_at) {
            (Some(s), Some(e)) => {
                let line = html_escape(&crate::i18n::t(
                    l,
                    "sections.show.run_dates",
                    "Runs from %{start_date} to %{end_date}",
                    &[("start_date", "\u{1}"), ("end_date", "\u{2}")],
                ))
                .replace('\u{1}', &friendly_datetime_html(l, s, now))
                .replace('\u{2}', &friendly_datetime_html(l, e, now));
                content.push_str(&format!("    {line}\n"));
            }
            (None, Some(e)) => {
                let line = html_escape(&crate::i18n::t(
                    l,
                    "sections.show.runs_until",
                    "Runs until %{end_date}",
                    &[("end_date", "\u{1}")],
                ))
                .replace('\u{1}', &friendly_datetime_html(l, e, now));
                content.push_str(&format!("    {line}\n"));
            }
            (Some(s), None) => {
                let line = html_escape(&crate::i18n::t(
                    l,
                    "sections.show.run_from",
                    "Runs from %{start_date} with no end date",
                    &[("start_date", "\u{1}")],
                ))
                .replace('\u{1}', &friendly_datetime_html(l, s, now));
                content.push_str(&format!("    {line}\n"));
            }
            (None, None) => {}
        }
        let dir_left = crate::i18n::direction(l, "left");
        content.push_str(&format!("  </div>\n  <div style=\"margin-{dir_left}: 10px; font-size: 0.8em;\">"));
        if section.restrict_enrollments_to_section_dates.unwrap_or(false) {
            content.push_str(&ti("Students can only participate in the course between these dates"));
        }
        content.push_str("</div>\n");
    }
    content.push_str("</div>\n");
    if can_roster {
        content.push_str(&format!(
            "<div class=\"enrollments-lists\">\n\
               <h3>{current}</h3>\n\
               <div class=\"user-list-wrapper\" id=\"current-enrollment-list\">\n\
                 <ul class=\"user_list\"></ul>\n\
               </div>\n\
               <h3>{completed}</h3>\n\
               <div class=\"user-list-wrapper\" id=\"completed-enrollment-list\">\n\
                 <ul class=\"user_list\"></ul>\n\
               </div>\n\
             </div>\n",
            current = t("titles.current_enrollments", "Current Enrollments"),
            completed = t("titles.completed_enrollments", "Completed Enrollments"),
        ));
    }

    let page_spec = ctx.page(HtmlPage {
        title: Some(section.name.clone()),
        js_bundles: vec!["section"],
        env,
        crumbs: vec![Crumb::link(
            section.name,
            format!("/courses/{}/sections/{}", course.id, section.id),
        )],
        context_in_env: true,
        content,
        right_side: Some(right_side),
        ..Default::default()
    });
    page::render(&req, &shell, page_spec).await
}

fn section_show_css(locale: &str) -> String {
    let left = crate::i18n::direction(locale, "left");
    let right = crate::i18n::direction(locale, "right");
    format!(
        r#"<style>
#course_form .course_form {{ display: none; }}
#course_form.editing .course_form {{ display: inline; }}
#course_form.editing .course_info {{ display: none; }}
#course_form .date_entry {{ width: 100px; }}
.user-list-wrapper {{ margin-bottom: 32px; min-height: 32px; position: relative; }}
ul.user_list {{ list-style: none; padding-{left}: 0px; margin-top: 0px; max-width: 400px; }}
ul.user_list li.user {{ padding-{left}: 10px; color: #444; line-height: 1.5em; -moz-border-radius: 5px; }}
ul.user_list li.user:hover {{ background-color: #eee; }}
ul.user_list li.user .email {{ font-size: 0.8em; margin: -5px 10px 5px; }}
ul.user_list li.user .section {{ font-size: 0.8em; margin: -5px 10px 5px; }}
ul.user_list li.user .short_name {{ font-size: 0.8em; margin: -2px 10px 0px; }}
ul.user_list li.user .enrollment_type {{ font-size: 0.8em; margin: -2px 10px 0px; }}
ul.user_list li.user .links {{ float: {right}; padding-{right}: 20px; padding-top: 5px; visibility: hidden; }}
ul.user_list li.user .links a {{ text-decoration: none; }}
ul.user_list li.user:hover .links {{ float: {right}; padding-{right}: 20px; visibility: visible; }}
ul.user_list li.user.pending {{ color: #888; font-style: italic; }}
h3 .tally {{ font-family: arial,sans-serif; font-size: 12px; padding-{left}: 5px; }}
.associated_user {{ display: none; }}
#edit_section_form {{ margin-bottom: 20px; }}
#edit_section_form .form-actions {{ background: none; border: 0; padding: 0; text-align: {left}; }}
</style>
"#
    )
}
