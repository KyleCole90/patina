//! `Quizzes::QuizzesApiController` (`index`, `show`, `destroy`, `reorder`,
//! `validate_access_code`) and `Quizzes::QuizIpFiltersController#index`.
//!
//! Note: `PUT /api/v1/courses/{id}/quizzes` is registered by `routes/courses.rs`
//! (`new_quizzes_selection_update`), so `quizzes.rs` registers `.json` for
//! collection routes and all `/{id}` + sub-resource routes without colliding.

use crate::time_parse::WideTime;
use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::Value as YamlValue;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow};
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    QuizJsonOpts, accepts_jsonapi, date_in_closed_grading_period, eval_course_perms,
    eval_quiz_rights, group_overrides_by_quiz, load_course_perm, load_observer_context, parse_id,
    quiz_visible_to_user, quizzes_tab_enabled, serialize_quiz_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

/// Render ActiveModel/Canvas API errors matching `Api::Errors::Reporter.to_json`.
pub(super) fn render_quiz_errors(
    call: &Call,
    status: StatusCode,
    errs: &[(&str, &str, &str)],
) -> Response {
    let mut map: serde_json::Map<String, Value> = serde_json::Map::new();
    for &(key, attr, msg) in errs {
        let entry = map
            .entry(key.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(arr) = entry {
            arr.push(json!({
                "attribute": if attr == "base" { Value::Null } else { Value::String(attr.to_string()) },
                "type": msg,
                "message": msg,
            }));
        }
    }
    call.enc.render(status, json!({ "errors": Value::Object(map) }))
}

/// Validate a comma-separated IP/CIDR/netmask filter like Ruby's `IPAddr.new`.
pub(super) fn valid_ip_filter(raw: &str) -> bool {
    if raw.trim().is_empty() {
        return true;
    }
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            return false;
        }
        let ok = if let Some((addr_s, mask_s)) = token.split_once('/') {
            let Ok(ip) = addr_s.trim().parse::<std::net::IpAddr>() else {
                return false;
            };
            let m = mask_s.trim();
            if let Ok(prefix) = m.parse::<u32>() {
                match ip {
                    std::net::IpAddr::V4(_) => prefix <= 32,
                    std::net::IpAddr::V6(_) => prefix <= 128,
                }
            } else if let Ok(mask_ip) = m.parse::<std::net::IpAddr>() {
                matches!(
                    (ip, mask_ip),
                    (std::net::IpAddr::V4(_), std::net::IpAddr::V4(_))
                        | (std::net::IpAddr::V6(_), std::net::IpAddr::V6(_))
                )
            } else {
                false
            }
        } else {
            token.parse::<std::net::IpAddr>().is_ok()
        };
        if !ok {
            return false;
        }
    }
    true
}

/// A date with no time (`"Sat, 17 Mar 2018"`), as `Time.zone.parse` reads it in UTC.
fn parse_date_only(s: &str) -> Option<chrono::NaiveDateTime> {
    for fmt in ["%a, %d %b %Y", "%Y-%m-%d", "%d %b %Y", "%b %d, %Y", "%B %d, %Y", "%a %b %d %Y"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(s, fmt) {
            return d.and_hms_opt(0, 0, 0);
        }
    }
    None
}

/// SimplyVersioned sees the nanoseconds from Time#end_of_day before
/// the PostgreSQL adapter truncates them to microseconds.
pub(super) fn version_dates(
    attrs: &mut canvas_db::assignment_versions::RowAttrs,
    zone: &crate::routes::calendar::tz::CalTz,
    due: Option<WideTime>,
    lock: Option<WideTime>,
) {
    for (field, date) in [("due_at", due), ("lock_at", lock)] {
        if let Some(d) = date {
            let mut time = canvas_jobs::ruby::naive_utc_to_yaml_time(d.representative);
            time.year = d.year as i32;
            attrs.set(field, canvas_core::yaml::Value::Time(time));
        }
    }
    attrs.in_zone(&zone.iana, |d| zone.utc_to_local(d));
}

/// `CanvasTime.fancy_midnight`: midnight moves to the end of the local day.
fn fancy_midnight_in(
    zone: &crate::routes::calendar::tz::CalTz,
    t: Option<WideTime>,
) -> Option<WideTime> {
    t.map(|utc| {
        let local = zone.utc_to_local(utc.representative);
        if local.time() == chrono::NaiveTime::MIN {
            let fm = crate::routes::assignments::fancy_midnight_mem(local);
            utc.with_clock(zone.local_to_utc(fm))
        } else {
            utc
        }
    })
}

/// `Quiz#due_at=` / `Quiz#lock_at=` (`Time.zone.parse(val)` + `fancy_midnight`
/// when `val` has no `:`). Returns `(parsed_utc, was_date_only)`.
pub(super) fn parse_quiz_due_or_lock_at(
    p: &Param,
    zone: &crate::routes::calendar::tz::CalTz,
    now: chrono::NaiveDateTime,
) -> Result<(Option<WideTime>, bool), Fallback> {
    match p {
        Param::Null => Ok((None, false)),
        _ => {
            let s = p.text().unwrap_or("").trim();
            if s.is_empty() {
                return Ok((None, false));
            }
            let parsed = crate::time_parse::zone_parse(zone, s, now)?;
            if !s.contains(':') {
                Ok((fancy_midnight_in(zone, parsed), parsed.is_some()))
            } else {
                Ok((parsed, false))
            }
        }
    }
}

/// Standard ActiveRecord datetime cast (`unlock_at`, `show_correct_answers_at`,
/// `hide_correct_answers_at`) in `zone`.
pub(super) fn parse_quiz_datetime_in(
    p: &Param,
    zone: &crate::routes::calendar::tz::CalTz,
    now: chrono::NaiveDateTime,
) -> Option<WideTime> {
    match p {
        Param::Null => None,
        _ => {
            let s = p.text().unwrap_or("").trim();
            if s.is_empty() {
                None
            } else {
                crate::time_parse::wide_ar_cast(zone, s, now)
            }
        }
    }
}

fn parse_hide_results_hash(h: &indexmap::IndexMap<String, Param>) -> Option<&'static str> {
    if h.get("last_attempt").and_then(Param::text) == Some("1") {
        Some("until_after_last_attempt")
    } else if h.get("never").and_then(Param::text) != Some("1") {
        Some("always")
    } else {
        None
    }
}

pub async fn index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve(app, req, move |call| {
        index_action(call, course_id, lang, jsonapi)
    })
    .await
}

pub async fn create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve_json(app, req, move |call| {
        create_action(call, course_id, lang, jsonapi)
    })
    .await
}

pub async fn show(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve(app, req, move |call| {
        show_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn update(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve_json(app, req, move |call| {
        update_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve_json(app, req, move |call| {
        destroy_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn reorder(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        reorder_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn validate_access_code(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        validate_access_code_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn ip_filters_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        ip_filters_action(call, course_id, quiz_id, lang)
    })
    .await
}

async fn index_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;

    if !cp.read {
        return Ok(unauthorized(&call));
    }
    if !quizzes_tab_enabled(&call, &mut perm, &course, me).await? {
        return Ok(call.error(ApiError::NotFound));
    }

    // `log_api_asset_access`: skips in-app (non-OAuth-token) requests and page > 1.
    let in_app = call
        .ctx
        .login
        .as_ref()
        .is_none_or(|l| !matches!(l.source, canvas_web_core::auth::Source::Token(_)));
    let page_num = call.params.get("page").and_then(|s| s.parse::<i64>().ok()).unwrap_or(1);
    if !in_app && page_num <= 1 {
        if let Some(uid) = me {
            let _ = qdb::log_asset_user_access(
                pool,
                uid,
                "Course",
                course.id,
                course.root_account_id,
                &format!("quizzes:course_{}", course.id),
                "quizzes",
                "other",
                Some("quizzes"),
                call.ctx.clock.now_naive(),
            )
            .await;
        }
    }
    let blueprint_course = qdb::course_has_master_course(pool, course.id).await?;

    let search = call.params.get("search_term").filter(|s| !s.is_empty());
    let quizzes =
        qdb::list_course_quizzes(pool, course.id, !cp.read_as_admin, search, None).await?;
    let qids: Vec<i64> = quizzes.iter().map(|q| q.id).collect();
    let aids: Vec<i64> = quizzes.iter().filter_map(|q| q.assignment_id).collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &qids, &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let ovs_by_quiz = group_overrides_by_quiz(&quizzes, &all_ovs);
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };

    let mut visible = Vec::new();
    for q in &quizzes {
        let q_ovs: Vec<&QuizOverrideRow> = ovs_by_quiz
            .get(&q.id)
            .map(|idxs| idxs.iter().map(|&i| &all_ovs[i]).collect())
            .unwrap_or_default();
        if quiz_visible_to_user(pool, q, &cp, me, &q_ovs, &ov_students, &student_secs).await? {
            visible.push((q, q_ovs));
        }
    }

    let Some(page) = Page::from_params(&call.params, visible.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };

    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let subs_quiz_ids = qdb::quiz_ids_with_student_submissions(pool, &qids).await?;
    let subs_asg_ids = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let ver_map = qdb::version_numbers_batch(pool, "Quizzes::Quiz", &qids).await?;
    let mod_quiz_ids = qdb::quiz_ids_in_modules(pool, course.id, &qids).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;

    let opts = QuizJsonOpts {
        jsonapi,
        ..QuizJsonOpts::default()
    };
    let mut out = Vec::new();
    for (q, q_ovs) in page.slice(&visible) {
        let am = q.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
        let rights = eval_quiz_rights(pool, &course, q, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
        let can_unpub = !subs_quiz_ids.contains(&q.id)
            && q.assignment_id.is_none_or(|aid| !subs_asg_ids.contains(&aid));
        let ver = ver_map.get(&q.id).copied().unwrap_or(0);
        let v = serialize_quiz_json(
            &call,
            pool,
            &course,
            q,
            am,
            &cp,
            &rights,
            q_ovs,
            &ov_students,
            &student_secs,
            active_sections_count,
            ver,
            can_unpub,
            mod_quiz_ids.contains(&q.id),
            in_paced,
            &opts,
        )
        .await?;
        // `quizzes_json`: `master_course_api_restriction_data` for managers
        let mut v = v;
        if blueprint_course && cp.manage_assignments_edit {
            if let (Some(Value::Object(mc)), Some(o)) = (
                super::common::quiz_master_course_data(pool, course.id, q, cp.read_as_admin).await?,
                v.as_object_mut(),
            ) {
                for (k, val) in mc {
                    if k != "default_restrictions" {
                        o.insert(k, val);
                    }
                }
            }
        }
        out.push(v);
    }

    let base_url = format!(
        "{}/api/v1/courses/{}/quizzes",
        call.origin,
        canvas_core::id::GlobalId(course.id).to_param()
    );
    let link = page.link_header(&base_url, &call.params);
    if jsonapi {
        // `jsonapi_quizzes_json`: `Api.jsonapi_meta` + `primaryCollection` + permissions
        let mut pag = serde_json::Map::new();
        pag.insert("per_page".into(), json!(page.per_page));
        let mut current_url = String::new();
        for (rel, url) in page.links(&base_url, &call.params) {
            if rel == "current" {
                current_url = url.clone();
            }
            pag.insert(rel.into(), json!(url));
        }
        pag.insert("page".into(), json!(page.current));
        let template = match current_url.find("page=") {
            Some(pos) => {
                let rest = &current_url[pos + 5..];
                let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
                format!("{}page={{page}}{}", &current_url[..pos], &rest[end..])
            }
            None => current_url,
        };
        pag.insert("template".into(), json!(template));
        pag.insert("count".into(), json!(page.total));
        pag.insert("page_count".into(), json!(page.last()));
        let body = json!({
            "quizzes": out,
            "meta": {
                "pagination": pag,
                "primaryCollection": "quizzes",
                "permissions": { "quizzes": { "create": cp.manage_assignments_add } },
            },
        });
        return Ok(api::with_link(call.json(body), &link));
    }
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `POST /api/v1/courses/{course_id}/quizzes` (`Quizzes::QuizzesApiController#create`)
async fn create_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;

    // `authorized_action(@context.quizzes.temp_record, @current_user, :create)`
    if !cp.manage_assignments_add {
        return Ok(unauthorized(&call));
    }

    let is_horizon = qdb::course_is_horizon(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;

    let empty_obj = indexmap::IndexMap::new();
    // `accepts_jsonapi? ? Array(params[:quizzes]).first : params[:quiz] || {}`
    let qparam = if jsonapi {
        match call.params.value("quizzes") {
            Some(Param::List(arr)) => arr.first(),
            other => other,
        }
    } else {
        call.params.value("quiz")
    };
    let obj = match qparam {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => &empty_obj,
        _ => {
            if has_gp && !cp.account_membership_allows {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into Integer".into(),
                ));
            }
            // `update_api_quiz` returns nil; `@quiz.new_record?` -> `render json: @quiz.errors, status: :bad_request`
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({})));
        }
    };

    let processed_description = match obj.get("description").and_then(Param::text) {
        Some(s) => Some(incoming_description(&call, course.id, s).await?),
        None => None,
    };

    // Parse due_at/lock_at/unlock_at/show_correct_answers_at/hide_correct_answers_at early
    // so SubmittablesGradingPeriodProtection runs BEFORE save (exact Rails order!).
    let (due_at, due_date_only) = match obj.get("due_at") {
        Some(p) => parse_quiz_due_or_lock_at(p, &zone, now)?,
        None => (None, false),
    };
    let (mut lock_at, _) = match obj.get("lock_at") {
        Some(p) => parse_quiz_due_or_lock_at(p, &zone, now)?,
        None => (None, false),
    };
    if due_date_only {
        lock_at = fancy_midnight_in(&zone, lock_at);
    }
    let unlock_at = obj
        .get("unlock_at")
        .and_then(|p| parse_quiz_datetime_in(p, &zone, now));

    // Determine quiz_type (blank/null -> "assignment")
    let raw_quiz_type_opt = obj.get("quiz_type").and_then(|p| match p {
        Param::Null => None,
        _ => p.text().filter(|s| !s.is_empty()),
    });
    let explicit_graded = matches!(raw_quiz_type_opt, Some("assignment" | "graded_survey"));
    let quiz_type = match raw_quiz_type_opt {
        None => "assignment".to_string(),
        Some(s) if matches!(s, "practice_quiz" | "assignment" | "graded_survey" | "survey") => {
            s.to_string()
        }
        Some(_) => {
            return Ok(render_quiz_errors(
                &call,
                StatusCode::BAD_REQUEST,
                &[("invalid_quiz_type", "invalid_quiz_type", "Quiz type is not valid")],
            ));
        }
    };
    let is_graded = matches!(quiz_type.as_str(), "assignment" | "graded_survey");
    let only_visible_to_overrides = obj
        .get("only_visible_to_overrides")
        .and_then(param_bool_opt)
        .unwrap_or(false);

    // Exact port of `SubmittablesGradingPeriodProtection#grading_periods_allow_submittable_create?`
    // Note: on a brand-new `Quizzes::Quiz`, `submittable.quiz_type` is assigned from params
    // (`submittable.quiz_type = submittable_params[:quiz_type]`), and `graded?` is true when
    // `quiz_type.blank? || %w[assignment graded_survey].include?(quiz_type)` (actually nil/blank
    // defaults to "assignment" via schema default `'assignment'`!).
    if has_gp && is_graded && !cp.account_membership_allows && !only_visible_to_overrides {
        let periods = qdb::course_grading_periods(pool, course.id).await?;
        if date_in_closed_grading_period(due_at, &periods, now) {
            return Ok(render_quiz_errors(
                &call,
                StatusCode::FORBIDDEN,
                &[(
                    "due_at",
                    "due_at",
                    "Cannot set the due date to a date within a closed grading period",
                )],
            ));
        }
    }

    // Validate title (max 255; blank -> "Unnamed Quiz")
    let title = if let Some(p) = obj.get("title") {
        match p {
            Param::Null => "Unnamed Quiz".to_string(),
            _ => {
                let t = p.text().unwrap_or("");
                if t.chars().count() > 255 {
                    return Ok(render_quiz_errors(
                        &call,
                        StatusCode::BAD_REQUEST,
                        &[("title", "title", "is too long (maximum is 255 characters)")],
                    ));
                }
                if t.trim().is_empty() {
                    "Unnamed Quiz".to_string()
                } else {
                    t.to_string()
                }
            }
        }
    } else {
        "Unnamed Quiz".to_string()
    };

    let description = obj.get("description").and_then(|p| match p {
        Param::Null => None,
        _ => processed_description.clone(),
    });
    let desc_assoc = description_associations(&call, &course, None, description.as_deref(), None).await?;

    // Verify assignment_group_id belongs to course
    let mut assignment_group_id = if let Some(p) = obj.get("assignment_group_id") {
        match p.text().and_then(|s| s.trim().parse::<i64>().ok()) {
            Some(ag_id) => qdb::find_course_assignment_group_id(pool, course.id, ag_id).await?,
            None => None,
        }
    } else {
        None
    };

    // allowed_attempts (default 1; nil -> -1; < -1 discarded)
    let mut allowed_attempts: i32 = 1;
    if let Some(p) = obj.get("allowed_attempts") {
        let aa = match p {
            Param::Null => Some(-1),
            _ => p.text().and_then(|s| s.trim().parse::<i32>().ok()),
        };
        if let Some(v) = aa {
            if v >= -1 {
                allowed_attempts = v;
            }
        }
    }

    // hide_results ("until_after_last_attempt" only if allowed_attempts > 1)
    let mut hide_results: Option<String> = None;
    if let Some(p) = obj.get("hide_results") {
        match p {
            Param::Null => hide_results = None,
            Param::Hash(h) => {
                hide_results = match parse_hide_results_hash(h) {
                    Some("until_after_last_attempt") if allowed_attempts > 1 => {
                        Some("until_after_last_attempt".to_string())
                    }
                    Some("always") => Some("always".to_string()),
                    _ => None,
                };
            }
            _ => {
                let s = p.text().unwrap_or("");
                if s.is_empty() {
                    hide_results = None;
                } else if s == "always" {
                    hide_results = Some("always".to_string());
                } else if s == "until_after_last_attempt" {
                    if allowed_attempts > 1 {
                        hide_results = Some("until_after_last_attempt".to_string());
                    }
                } else if matches!(s, "until_after_due_date" | "until_after_available_date") {
                    hide_results = Some(s.to_string());
                } else {
                    return Ok(render_quiz_errors(
                        &call,
                        StatusCode::BAD_REQUEST,
                        &[("invalid_hide_results", "invalid_hide_results", "Hide results is not valid")],
                    ));
                }
            }
        }
    }
    let hide_blank = hide_results.as_deref().is_none_or(|s| s.is_empty());

    // show_correct_answers (default true; only valid if hide_results is blank)
    let mut show_correct_answers = true;
    if let Some(p) = obj.get("show_correct_answers") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                show_correct_answers = b;
            }
        }
    }

    let show_correct_answers_at = if show_correct_answers {
        obj.get("show_correct_answers_at")
            .and_then(|p| parse_quiz_datetime_in(p, &zone, now))
    } else {
        None
    };
    let hide_correct_answers_at = if show_correct_answers {
        obj.get("hide_correct_answers_at")
            .and_then(|p| parse_quiz_datetime_in(p, &zone, now))
    } else {
        None
    };
    if let (Some(sa), Some(ha)) = (show_correct_answers_at, hide_correct_answers_at) {
        if ha <= sa {
            return Ok(render_quiz_errors(
                &call,
                StatusCode::BAD_REQUEST,
                &[("show_correct_answers", "show_correct_answers", "bad_range")],
            ));
        }
    }

    // show_correct_answers_last_attempt (default false; only if show_correct_answers && allowed_attempts > 1)
    let mut show_correct_answers_last_attempt = false;
    if let Some(p) = obj.get("show_correct_answers_last_attempt") {
        if show_correct_answers && allowed_attempts > 1 {
            if let Some(b) = param_bool_opt(p) {
                show_correct_answers_last_attempt = b;
            }
        }
    }

    // one_time_results (default false; only if hide_results is blank)
    let mut one_time_results = false;
    if let Some(p) = obj.get("one_time_results") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                one_time_results = b;
            }
        }
    }

    // scoring_policy (default "keep_highest"; only valid if allowed_attempts > 1)
    let mut scoring_policy = "keep_highest".to_string();
    if let Some(p) = obj.get("scoring_policy") {
        if allowed_attempts > 1 {
            if let Some(s) = p.text() {
                scoring_policy = s.to_string();
            }
        }
    }

    let one_question_at_a_time = obj
        .get("one_question_at_a_time")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let cant_go_back = if one_question_at_a_time {
        obj.get("cant_go_back")
            .and_then(param_bool_opt)
            .unwrap_or(false)
    } else {
        false
    };
    let shuffle_answers = obj
        .get("shuffle_answers")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let disable_timer_autosubmission = obj
        .get("disable_timer_autosubmission")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let anonymous_submissions = obj
        .get("anonymous_submissions")
        .and_then(param_bool_opt)
        .unwrap_or(false);

    let mut time_limit: Option<i32> = None;
    if let Some(p) = obj.get("time_limit") {
        match p {
            Param::Null => time_limit = None,
            _ => {
                let s = p.text().unwrap_or("").trim();
                if !s.is_empty() {
                    if let Ok(v) = s.parse::<i32>() {
                        if v > 0 {
                            time_limit = Some(v);
                        }
                    }
                }
            }
        }
    }

    let access_code = obj.get("access_code").and_then(|p| match p {
        Param::Null => None,
        _ => p.text().filter(|s| !s.is_empty()).map(str::to_string),
    });

    let ip_filter = obj.get("ip_filter").and_then(|p| match p {
        Param::Null => None,
        _ => p.text().filter(|s| !s.is_empty()).map(str::to_string),
    });
    if let Some(ref ipf) = ip_filter {
        if !valid_ip_filter(ipf) {
            return Ok(render_quiz_errors(
                &call,
                StatusCode::BAD_REQUEST,
                &[("invalid_ip_filter", "invalid_ip_filter", "IP filter is not valid")],
            ));
        }
    }

    let require_lockdown_browser = obj
        .get("require_lockdown_browser")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let require_lockdown_browser_for_results = obj
        .get("require_lockdown_browser_for_results")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let require_lockdown_browser_monitor = obj
        .get("require_lockdown_browser_monitor")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let lockdown_browser_monitor_data = obj.get("lockdown_browser_monitor_data").and_then(|p| match p {
        Param::Null => None,
        _ => p.text().map(str::to_string),
    });

    let publish_requested = obj.get("published").and_then(|p| match p {
        Param::Null => None,
        _ => {
            let empty = p.text().is_some_and(|s| s.trim().is_empty());
            if empty { None } else { param_bool_opt(p) }
        }
    });
    if is_horizon && publish_requested == Some(true) {
        return Ok(render_quiz_errors(
            &call,
            StatusCode::BAD_REQUEST,
            &[(
                "quiz_type",
                "quiz_type",
                "Published classic quizzes are not supported in Canvas Career courses.",
            )],
        ));
    }

    let points_possible = if quiz_type == "survey" || quiz_type == "graded_survey" {
        if let Some(p) = obj.get("points_possible") {
            match p {
                Param::Null => None,
                _ => {
                    let v = p.text().and_then(|s| s.trim().parse::<f64>().ok());
                    if v.is_some_and(|x| x > 2_000_000_000.0) {
                        return Ok(render_quiz_errors(
                            &call,
                            StatusCode::BAD_REQUEST,
                            &[("points_possible", "points_possible", "must be less than or equal to 2000000000")],
                        ));
                    }
                    v
                }
            }
        } else if quiz_type == "survey" {
            None
        } else {
            Some(0.0)
        }
    } else {
        Some(0.0)
    };

    // If explicitly graded (`assignment` or `graded_survey`), Rails `before_save :build_assignment`
    // creates a linked `Assignment` (using specified `assignment_group_id` or default group).
    // When `quiz_type` was NOT explicitly passed on create, Rails `build_assignment` runs before
    // `set_defaults` (when `quiz_type` is still nil), so NO assignment is created unless `published`
    // is also passed (which triggers a second save after `set_defaults`!).
    let should_build_assignment = is_graded && (explicit_graded || publish_requested.is_some());
    // `Quiz.new(quiz_params)`'s own group, before a built assignment fills it
    let param_assignment_group_id = assignment_group_id;
    // `set_defaults`: an explicitly graded quiz's assignment is built first, so
    // `current_points_possible` is that assignment's (nil) points
    let points_possible = if explicit_graded && quiz_type == "assignment" { None } else { points_possible };
    let asg_save = if should_build_assignment {
        Some(crate::routes::assignments::NewAssignmentSave::plan(&call, course.id, "quizzes#create test_mode sync SLM edge case").await?)
    } else {
        None
    };
    let local_due_at = if let Some(d) = due_at.filter(|_| should_build_assignment) {
        let tz = canvas_db::assignments_store::course_write_meta(pool, course.id).await?.time_zone;
        Some(d.with_clock(crate::time_parse::course_zone(pool, tz.as_deref(), course.root_account_id).await?.utc_to_local(d.representative)))
    } else {
        None
    };
    let created_asg_id = if should_build_assignment {
        let ag_id = match assignment_group_id {
            Some(id) => id,
            None => {
                let def = qdb::ensure_default_assignment_group_id(pool, course.id, course.root_account_id, call.ctx.clock.now_naive()).await?;
                assignment_group_id = Some(def);
                def
            }
        };
        let asg_ws = if !explicit_graded && publish_requested == Some(true) {
            "published"
        } else {
            "unpublished"
        };
        let aid = qdb::insert_quiz_linked_assignment_in_zone(
            pool,
            course.id,
            course.root_account_id,
            ag_id,
            &title,
            description.as_deref(),
            due_at,
            lock_at,
            unlock_at,
            points_possible,
            asg_ws,
            only_visible_to_overrides,
            // `build_assignment` and `update_assignment` never set it
            None,
            now,
            local_due_at,
        )
        .await?;
        Some(aid)
    } else {
        None
    };

    let mut quiz = qdb::insert_api_quiz(
        pool,
        course.id,
        course.root_account_id,
        &title,
        description.as_deref(),
        &quiz_type,
        assignment_group_id,
        time_limit,
        disable_timer_autosubmission,
        shuffle_answers,
        hide_results.as_deref(),
        show_correct_answers,
        show_correct_answers_last_attempt,
        show_correct_answers_at,
        hide_correct_answers_at,
        allowed_attempts,
        &scoring_policy,
        one_question_at_a_time,
        cant_go_back,
        access_code.as_deref(),
        ip_filter.as_deref(),
        due_at,
        lock_at,
        unlock_at,
        one_time_results,
        only_visible_to_overrides,
        anonymous_submissions,
        points_possible,
        now,
    )
    .await?;
    if let Some(plan) = &desc_assoc {
        plan.apply(&crate::user_content::Req::from(&call), quiz.id).await?;
    }
    // the first save: an explicitly graded quiz has its assignment already
    let mut first = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
    if explicit_graded {
        if let Some(aid) = created_asg_id {
            let local_aid = canvas_db::shards::relative_id_for_parent(pool, aid, quiz.id).await?;
            first.set("assignment_id", canvas_core::yaml::Value::Int(local_aid));
        }
    } else {
        let local_ag = match param_assignment_group_id {
            Some(gid) => Some(canvas_db::shards::relative_id_for_parent(pool, gid, quiz.id).await?),
            None => None,
        };
        first.set("assignment_group_id", local_ag.map_or(canvas_core::yaml::Value::Nil, canvas_core::yaml::Value::Int));
    }
    version_dates(&mut first, &zone, due_at, lock_at);
    canvas_db::quiz_versions::insert_first(pool, &first, now).await?;
    canvas_db::assignments_store::touch_course(pool, course.id, now).await?;

    if created_asg_id.is_some()
        || publish_requested == Some(true)
        || require_lockdown_browser
        || require_lockdown_browser_for_results
        || require_lockdown_browser_monitor
        || lockdown_browser_monitor_data.is_some()
    {
        quiz.assignment_id = created_asg_id;
        if publish_requested == Some(true) {
            quiz.workflow_state = "available".to_string();
            quiz.published_at = Some(now);
            if quiz_type == "assignment" {
                quiz.points_possible = Some(0.0);
            }
            quiz.quiz_data = Some("--- []\n".to_string());
        }
        quiz.require_lockdown_browser = require_lockdown_browser;
        quiz.require_lockdown_browser_for_results = require_lockdown_browser_for_results;
        quiz.require_lockdown_browser_monitor = require_lockdown_browser_monitor;
        quiz.lockdown_browser_monitor_data = lockdown_browser_monitor_data;
        qdb::update_quiz_full_fields(
            pool,
            quiz.id,
            quiz.title.as_deref(),
            quiz.description.as_deref(),
            quiz.quiz_type.as_deref(),
            quiz.assignment_group_id,
            quiz.assignment_id,
            &quiz.workflow_state,
            quiz.published_at,
            quiz.points_possible,
            quiz.due_at,
            quiz.lock_at,
            quiz.unlock_at,
            quiz.time_limit,
            quiz.disable_timer_autosubmission,
            quiz.shuffle_answers,
            quiz.hide_results.as_deref(),
            quiz.show_correct_answers,
            quiz.show_correct_answers_last_attempt,
            quiz.show_correct_answers_at,
            quiz.hide_correct_answers_at,
            quiz.allowed_attempts,
            quiz.scoring_policy.as_deref(),
            quiz.one_question_at_a_time,
            quiz.cant_go_back,
            quiz.access_code.as_deref(),
            quiz.ip_filter.as_deref(),
            quiz.one_time_results,
            quiz.only_visible_to_overrides,
            quiz.anonymous_submissions,
            quiz.require_lockdown_browser,
            quiz.require_lockdown_browser_for_results,
            quiz.require_lockdown_browser_monitor,
            quiz.lockdown_browser_monitor_data.as_deref(),
            quiz.quiz_data.as_deref(),
            now,
        )
        .await?;
    }

    if let (Some(save), Some(aid)) = (&asg_save, created_asg_id) {
        let publish = publish_requested == Some(true);
        if explicit_graded && publish {
            // Quiz#build_assignment saved a draft. Quiz#publish! syncs the
            // assignment a second time, after summing the question points.
            qdb::sync_quiz_linked_assignment(
                pool, aid, quiz.title.as_deref(), quiz.description.as_deref(), quiz.due_at,
                quiz.lock_at, quiz.unlock_at, quiz.points_possible, assignment_group_id,
                "published", quiz.only_visible_to_overrides, None, now,
            ).await?;
            crate::routes::assignments::refresh_participation_counts(pool, course.id, 1, now).await?;
        }
        save.after_create_with_state(
            &call.ctx.app, course.id, course.root_account_id, aid, me, "rust:quizzes/quizzes_api#create", now,
            !explicit_graded && publish,
        ).await?;
        // `Quiz#publish!` sets `points_possible` from `nil` to `0.0` on an
        // explicitly graded assignment, triggering `AbstractAssignment#update_submissions_later`.
        if explicit_graded && publish && points_possible.is_none() && quiz.points_possible.is_some() {
            if call.ctx.app.test_mode {
                let post_manually = canvas_db::assignments_store::assignment_post_manually(pool, course.id, aid).await?;
                let checkpoints = crate::routes::assignments::api_crud::course_feature_enabled(
                    &call, course.id, "discussion_checkpoints",
                )
                .await
                .map_err(Fallback::after_write)?;
                for sid in canvas_db::assignments_store::assignment_submission_ids(pool, aid).await? {
                    canvas_db::submissions_grading::resave_submission(
                        pool, sid, post_manually, checkpoints, "MISSING", now,
                    )
                    .await
                    .map_err(Fallback::after_write)?;
                }
            } else {
                crate::routes::assignments::api_crud::enqueue_update_submissions(pool, "Assignment", aid, now).await?;
            }
        }
    }
    // `update_api_quiz` saves again only for `published`
    if publish_requested.is_some() {
        canvas_db::quiz_versions::after_save(pool, Some(&first), quiz.id, now).await?;
    }
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let opts = QuizJsonOpts {
        include_question_types: true,
        jsonapi,
        ..QuizJsonOpts::default()
    };
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        am,
        &cp,
        &rights,
        &[],
        &HashMap::new(),
        &[],
        active_sections_count,
        ver.max(1),
        true,
        false,
        in_paced,
        &opts,
    )
    .await.map_err(Fallback::after_write)?;
    if jsonapi {
        return Ok(call.json(json!({ "quizzes": [serialized] })));
    }
    Ok(call.json(serialized))
}

async fn show_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };

    // `before_action :check_differentiated_assignments`
    let visible = quiz_visible_to_user(pool, &quiz, &cp, me, &q_ovs, &ov_students, &student_secs).await?;
    if me.is_some() && !visible {
        return Ok(unauthorized(&call));
    }

    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp, call.ctx.clock.now_naive()).await?;
    if !rights.read {
        return Ok(unauthorized(&call));
    }

    if let Some(uid) = me {
        let _ = qdb::log_asset_user_access(
            pool,
            uid,
            "Course",
            course.id,
            course.root_account_id,
            &format!("quizzes:quiz_{}", quiz.id),
            "quizzes",
            "quizzes",
            quiz.title.as_deref(),
            call.ctx.clock.now_naive(),
        )
        .await;
    }

    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
    let asg_subs = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpub = !has_subs && quiz.assignment_id.is_none_or(|aid| !asg_subs.contains(&aid));
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let mod_ids = qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;

    let opts = QuizJsonOpts {
        include_question_types: true,
        jsonapi,
        ..QuizJsonOpts::default()
    };
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        am,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        can_unpub,
        mod_ids.contains(&quiz.id),
        in_paced,
        &opts,
    )
    .await?;

    let body = if jsonapi {
        json!({ "quizzes": [serialized] })
    } else {
        serialized
    };
    Ok(call.json(body))
}

fn param_bool_opt(p: &Param) -> Option<bool> {
    match p {
        Param::Bool(b) => Some(*b),
        Param::Str(s) | Param::Num(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "t" | "yes" | "on" => Some(true),
            "false" | "0" | "f" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// `PUT /api/v1/courses/{course_id}/quizzes/{id}` (`Quizzes::QuizzesApiController#update`)
async fn update_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(mut quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }
    let orig_quiz = quiz.clone();

    let qparams = if jsonapi {
        match call.params.value("quizzes") {
            Some(Param::List(arr)) => arr.first(),
            other => other,
        }
    } else {
        call.params.value("quiz")
    };
    let empty_obj = indexmap::IndexMap::new();
    let obj = match qparams {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => &empty_obj,
        _ => {
            if quiz.is_graded() && has_gp && !cp.account_membership_allows {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into Integer".into(),
                ));
            }
            &empty_obj
        }
    };

    // Exact port of `SubmittablesGradingPeriodProtection#grading_periods_allow_submittable_update?`
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let old_due_at = quiz.due_at;
    let old_ov_only = quiz.only_visible_to_overrides;
    let (proposed_due_at, due_date_only) = match obj.get("due_at") {
        Some(p) => parse_quiz_due_or_lock_at(p, &zone, now)?,
        None => (old_due_at, false),
    };
    let proposed_lock_at = match obj.get("lock_at") {
        Some(p) => Some(parse_quiz_due_or_lock_at(p, &zone, now)?.0),
        None => None,
    };
    let proposed_ov_only = if let Some(p) = obj.get("only_visible_to_overrides") {
        param_bool_opt(p).unwrap_or(old_ov_only)
    } else {
        old_ov_only
    };
    let due_changed = old_due_at.map(|d| d.unix_seconds())
        != proposed_due_at.map(|d| d.unix_seconds());
    let ov_only_changed = old_ov_only != proposed_ov_only;
    if quiz.is_graded() && (due_changed || ov_only_changed) && has_gp && !cp.account_membership_allows
    {
        let periods = qdb::course_grading_periods(pool, course.id).await?;
        let old_in_closed = date_in_closed_grading_period(old_due_at, &periods, now);
        if old_in_closed && !old_ov_only {
            let (attr, msg) = if due_changed {
                ("due_at", "Cannot change the due date when due in a closed grading period")
            } else {
                (
                    "only_visible_to_overrides",
                    "Cannot set only visible to overrides when due in a closed grading period",
                )
            };
            return Ok(render_quiz_errors(&call, StatusCode::FORBIDDEN, &[(attr, attr, msg)]));
        }
        if !(proposed_ov_only && old_ov_only)
            && date_in_closed_grading_period(proposed_due_at, &periods, now)
        {
            return Ok(render_quiz_errors(
                &call,
                StatusCode::FORBIDDEN,
                &[(
                    "due_at",
                    "due_at",
                    "Cannot change the due date to a date within a closed grading period",
                )],
            ));
        }
    }

    let processed_description = match obj.get("description").and_then(Param::text) {
        Some(s) => Some(incoming_description(&call, course.id, s).await?),
        None => None,
    };

    let was_graded = quiz.is_graded();
    if let Some(p) = obj.get("quiz_type") {
        match p {
            Param::Null => {}
            _ => {
                let s = p.text().unwrap_or("");
                if !s.is_empty() {
                    if !matches!(s, "practice_quiz" | "assignment" | "graded_survey" | "survey") {
                        return Ok(render_quiz_errors(
                            &call,
                            StatusCode::BAD_REQUEST,
                            &[("invalid_quiz_type", "invalid_quiz_type", "Quiz type is not valid")],
                        ));
                    }
                    quiz.quiz_type = Some(s.to_string());
                }
            }
        }
    }

    if let Some(p) = obj.get("title") {
        match p {
            Param::Null => quiz.title = None,
            _ => {
                let t = p.text().unwrap_or("");
                if t.chars().count() > 255 {
                    return Ok(render_quiz_errors(
                        &call,
                        StatusCode::BAD_REQUEST,
                        &[("title", "title", "is too long (maximum is 255 characters)")],
                    ));
                }
                quiz.title = Some(t.to_string());
            }
        }
    }
    let old_description = quiz.description.clone();
    if let Some(p) = obj.get("description") {
        quiz.description = match p {
            Param::Null => None,
            _ => processed_description.clone(),
        };
    }
    let desc_assoc =
        description_associations(&call, &course, Some(quiz.id), quiz.description.as_deref(), old_description.as_deref()).await?;
    if obj.contains_key("due_at") {
        quiz.due_at = proposed_due_at;
    }
    if let Some(l) = proposed_lock_at {
        quiz.lock_at = l;
    }
    if due_date_only {
        // `Quiz#infer_times`
        quiz.lock_at = fancy_midnight_in(&zone, quiz.lock_at);
    }
    if let Some(p) = obj.get("unlock_at") {
        quiz.unlock_at = parse_quiz_datetime_in(p, &zone, now);
    }
    // `Quiz#locked=`
    if let Some(p) = obj.get("locked") {
        if param_bool_opt(p).unwrap_or(false) {
            quiz.lock_at = Some(now.into());
            if let Some(u) = quiz.unlock_at {
                quiz.unlock_at = Some(u.min(now.into()));
            }
        } else {
            quiz.unlock_at = Some(now.into());
        }
    }
    if let Some(p) = obj.get("assignment_group_id") {
        quiz.assignment_group_id = match p.text().and_then(|s| s.trim().parse::<i64>().ok()) {
            Some(ag_id) => qdb::find_course_assignment_group_id(pool, course.id, ag_id).await?,
            None => None,
        };
    }
    if let Some(p) = obj.get("points_possible") {
        match p {
            Param::Null => quiz.points_possible = None,
            _ => {
                let v = p.text().and_then(|s| s.trim().parse::<f64>().ok());
                if v.is_some_and(|x| x > 2_000_000_000.0) {
                    return Ok(render_quiz_errors(
                        &call,
                        StatusCode::BAD_REQUEST,
                        &[("points_possible", "points_possible", "must be less than or equal to 2000000000")],
                    ));
                }
                if v.is_some() {
                    quiz.points_possible = v;
                }
            }
        }
    }
    if let Some(p) = obj.get("allowed_attempts") {
        let aa = match p {
            Param::Null => Some(-1),
            _ => p.text().and_then(|s| s.trim().parse::<i32>().ok()),
        };
        if let Some(v) = aa {
            if v >= -1 {
                quiz.allowed_attempts = Some(v);
            }
        }
    }
    let eff_attempts = quiz.allowed_attempts.unwrap_or(1);
    if let Some(p) = obj.get("hide_results") {
        match p {
            Param::Null => quiz.hide_results = None,
            Param::Hash(h) => {
                quiz.hide_results = match parse_hide_results_hash(h) {
                    Some("until_after_last_attempt") if eff_attempts > 1 => {
                        Some("until_after_last_attempt".to_string())
                    }
                    Some("always") => Some("always".to_string()),
                    _ => None,
                };
            }
            _ => {
                let s = p.text().unwrap_or("");
                if s.is_empty() {
                    quiz.hide_results = None;
                } else if s == "always" {
                    quiz.hide_results = Some("always".to_string());
                } else if s == "until_after_last_attempt" {
                    if eff_attempts > 1 {
                        quiz.hide_results = Some("until_after_last_attempt".to_string());
                    }
                } else if matches!(s, "until_after_due_date" | "until_after_available_date") {
                    quiz.hide_results = Some(s.to_string());
                } else {
                    return Ok(render_quiz_errors(
                        &call,
                        StatusCode::BAD_REQUEST,
                        &[("invalid_hide_results", "invalid_hide_results", "Hide results is not valid")],
                    ));
                }
            }
        }
    }
    let hide_blank = quiz.hide_results.as_deref().is_none_or(|s| s.is_empty());
    if let Some(p) = obj.get("show_correct_answers") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                quiz.show_correct_answers = b;
            }
        }
    }
    if quiz.show_correct_answers {
        if let Some(p) = obj.get("show_correct_answers_at") {
            quiz.show_correct_answers_at = parse_quiz_datetime_in(p, &zone, now);
        }
        if let Some(p) = obj.get("hide_correct_answers_at") {
            quiz.hide_correct_answers_at = parse_quiz_datetime_in(p, &zone, now);
        }
    }
    if let (Some(sa), Some(ha)) = (quiz.show_correct_answers_at, quiz.hide_correct_answers_at) {
        if ha <= sa {
            return Ok(render_quiz_errors(
                &call,
                StatusCode::BAD_REQUEST,
                &[("show_correct_answers", "show_correct_answers", "bad_range")],
            ));
        }
    }
    if let Some(p) = obj.get("show_correct_answers_last_attempt") {
        if quiz.show_correct_answers && eff_attempts > 1 {
            if let Some(b) = param_bool_opt(p) {
                quiz.show_correct_answers_last_attempt = b;
            }
        }
    }
    if let Some(p) = obj.get("one_time_results") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                quiz.one_time_results = b;
            }
        }
    }
    if let Some(p) = obj.get("scoring_policy") {
        if eff_attempts > 1 {
            if let Some(s) = p.text() {
                quiz.scoring_policy = Some(s.to_string());
            }
        }
    }
    if let Some(p) = obj.get("one_question_at_a_time") {
        if let Some(b) = param_bool_opt(p) {
            quiz.one_question_at_a_time = b;
        }
    }
    if let Some(p) = obj.get("cant_go_back") {
        if quiz.one_question_at_a_time {
            if let Some(b) = param_bool_opt(p) {
                quiz.cant_go_back = b;
            }
        }
    }
    if let Some(p) = obj.get("shuffle_answers") {
        if let Some(b) = param_bool_opt(p) {
            quiz.shuffle_answers = b;
        }
    }
    if let Some(p) = obj.get("time_limit") {
        match p {
            Param::Null => quiz.time_limit = None,
            _ => {
                let s = p.text().unwrap_or("").trim();
                if s.is_empty() {
                    quiz.time_limit = None;
                } else if let Ok(v) = s.parse::<i32>() {
                    if v >= 0 {
                        quiz.time_limit = if v == 0 { None } else { Some(v) };
                    }
                }
            }
        }
    }
    if let Some(p) = obj.get("disable_timer_autosubmission") {
        if let Some(b) = param_bool_opt(p) {
            quiz.disable_timer_autosubmission = b;
        }
    }
    if let Some(p) = obj.get("access_code") {
        quiz.access_code = match p {
            Param::Null => None,
            _ => p.text().filter(|s| !s.is_empty()).map(str::to_string),
        };
    }
    if let Some(p) = obj.get("ip_filter") {
        let new_ipf = match p {
            Param::Null => None,
            _ => p.text().filter(|s| !s.is_empty()).map(str::to_string),
        };
        if let Some(ref ipf) = new_ipf {
            if !valid_ip_filter(ipf) {
                return Ok(render_quiz_errors(
                    &call,
                    StatusCode::BAD_REQUEST,
                    &[("invalid_ip_filter", "invalid_ip_filter", "IP filter is not valid")],
                ));
            }
        }
        quiz.ip_filter = new_ipf;
    }
    if let Some(p) = obj.get("only_visible_to_overrides") {
        if let Some(b) = param_bool_opt(p) {
            quiz.only_visible_to_overrides = b;
        }
    }
    if let Some(p) = obj.get("anonymous_submissions") {
        if let Some(b) = param_bool_opt(p) {
            quiz.anonymous_submissions = b;
        }
    }
    if let Some(p) = obj.get("require_lockdown_browser") {
        if let Some(b) = param_bool_opt(p) {
            quiz.require_lockdown_browser = b;
        }
    }
    if let Some(p) = obj.get("require_lockdown_browser_for_results") {
        if let Some(b) = param_bool_opt(p) {
            quiz.require_lockdown_browser_for_results = b;
        }
    }
    if let Some(p) = obj.get("require_lockdown_browser_monitor") {
        if let Some(b) = param_bool_opt(p) {
            quiz.require_lockdown_browser_monitor = b;
        }
    }
    if let Some(p) = obj.get("lockdown_browser_monitor_data") {
        quiz.lockdown_browser_monitor_data = match p {
            Param::Null => None,
            _ => p.text().map(str::to_string),
        };
    }

    // Handle `published` transitions
    let mut new_quiz_data: Option<String> = None;
    let mut published_question_count: Option<i32> = None;
    if let Some(p) = obj.get("published") {
        let non_blank = match p {
            Param::Null => false,
            Param::Bool(_) => true,
            _ => p.text().is_some_and(|s| !s.trim().is_empty()),
        };
        if non_blank {
            if let Some(want_pub) = param_bool_opt(p) {
                if want_pub && !quiz.is_published() {
                    let has_entries = qdb::count_active_quiz_questions(pool, quiz.id).await? > 0
                        || !qdb::list_quiz_groups(pool, quiz.id).await?.is_empty();
                    quiz.workflow_state = "available".to_string();
                    quiz.published_at = Some(now);
                    if qdb::course_is_horizon(pool, course.id).await? {
                        return Ok(render_quiz_errors(
                            &call,
                            StatusCode::BAD_REQUEST,
                            &[(
                                "quiz_type",
                                "quiz_type",
                                "Published classic quizzes are not supported in Canvas Career courses.",
                            )],
                        ));
                    }
                    if has_entries {
                        // `generate_quiz_data_on_publish`
                        let (qdata, pts, qcount) =
                            super::classic_writes::build_quiz_data_for_publish_in(pool, &quiz, now, &zone).await?;
                        if !quiz.is_survey() {
                            quiz.points_possible = pts;
                        }
                        new_quiz_data = Some(qdata);
                        published_question_count = Some(qcount);
                    } else {
                        // `generate_quiz_data`: no entries count 0 points
                        if !quiz.is_survey() {
                            quiz.points_possible = Some(0.0);
                        }
                        new_quiz_data = Some("--- []\n".to_string());
                    }
                    quiz.quiz_data = new_quiz_data.clone();
                } else if !want_pub && quiz.is_published() {
                    let aids_chk: Vec<i64> = quiz.assignment_id.into_iter().collect();
                    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
                    let asg_subs = qdb::assignment_ids_with_submissions(pool, &aids_chk).await?;
                    let can_unpub = !has_subs
                        && quiz.assignment_id.is_none_or(|aid| !asg_subs.contains(&aid));
                    if !can_unpub {
                        return Ok(render_quiz_errors(
                            &call,
                            StatusCode::BAD_REQUEST,
                            &[(
                                "published",
                                "workflow_state",
                                "Can't unpublish if there are student submissions",
                            )],
                        ));
                    }
                    quiz.workflow_state = "unpublished".to_string();
                }
            }
        }
    }

    // An invalid timestamp casts to NULL. ActiveRecord skips the UPDATE
    // when assigning the same value, preserving updated_at.
    let unchanged_unlock = obj.len() == 1 && obj.contains_key("unlock_at")
        && quiz.unlock_at == orig_quiz.unlock_at;
    if unchanged_unlock {
        // The after_save course touch still runs on a clean quiz.
        canvas_db::assignments_store::touch_course(pool, course.id, now).await?;
    } else if !obj.is_empty() {
        let mut mc_changed: Vec<&'static str> = Vec::new();
        if quiz.title != orig_quiz.title { mc_changed.push("title"); }
        if quiz.description != orig_quiz.description { mc_changed.push("description"); }
        if quiz.quiz_type != orig_quiz.quiz_type { mc_changed.push("quiz_type"); }
        if quiz.assignment_group_id != orig_quiz.assignment_group_id { mc_changed.push("assignment_group_id"); }
        if quiz.shuffle_answers != orig_quiz.shuffle_answers { mc_changed.push("shuffle_answers"); }
        if quiz.time_limit != orig_quiz.time_limit { mc_changed.push("time_limit"); }
        if quiz.disable_timer_autosubmission != orig_quiz.disable_timer_autosubmission { mc_changed.push("disable_timer_autosubmission"); }
        if quiz.anonymous_submissions != orig_quiz.anonymous_submissions { mc_changed.push("anonymous_submissions"); }
        if quiz.scoring_policy != orig_quiz.scoring_policy { mc_changed.push("scoring_policy"); }
        if quiz.allowed_attempts != orig_quiz.allowed_attempts { mc_changed.push("allowed_attempts"); }
        if quiz.hide_results != orig_quiz.hide_results { mc_changed.push("hide_results"); }
        if quiz.one_time_results != orig_quiz.one_time_results { mc_changed.push("one_time_results"); }
        if quiz.show_correct_answers != orig_quiz.show_correct_answers { mc_changed.push("show_correct_answers"); }
        if quiz.show_correct_answers_last_attempt != orig_quiz.show_correct_answers_last_attempt { mc_changed.push("show_correct_answers_last_attempt"); }
        if quiz.show_correct_answers_at != orig_quiz.show_correct_answers_at { mc_changed.push("show_correct_answers_at"); }
        if quiz.hide_correct_answers_at != orig_quiz.hide_correct_answers_at { mc_changed.push("hide_correct_answers_at"); }
        if quiz.one_question_at_a_time != orig_quiz.one_question_at_a_time { mc_changed.push("one_question_at_a_time"); }
        if quiz.cant_go_back != orig_quiz.cant_go_back { mc_changed.push("cant_go_back"); }
        if quiz.access_code != orig_quiz.access_code { mc_changed.push("access_code"); }
        if quiz.ip_filter != orig_quiz.ip_filter { mc_changed.push("ip_filter"); }
        if quiz.require_lockdown_browser != orig_quiz.require_lockdown_browser { mc_changed.push("require_lockdown_browser"); }
        if quiz.require_lockdown_browser_for_results != orig_quiz.require_lockdown_browser_for_results { mc_changed.push("require_lockdown_browser_for_results"); }
        if quiz.due_at != orig_quiz.due_at { mc_changed.push("due_at"); }
        if quiz.lock_at != orig_quiz.lock_at { mc_changed.push("lock_at"); }
        if quiz.unlock_at != orig_quiz.unlock_at { mc_changed.push("unlock_at"); }
        if quiz.points_possible != orig_quiz.points_possible { mc_changed.push("points_possible"); }
        if quiz.workflow_state != orig_quiz.workflow_state { mc_changed.push("workflow_state"); }
        if let Some(msg) = crate::master_courses::check_child_write_restrictions(
            pool,
            orig_quiz.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::Quiz,
            &mc_changed,
        )
        .await?
        {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                crate::master_courses::locked_error_reporter_json(&msg),
            ));
        }

        let before = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
        let graded = quiz.is_graded();
        let assignment_change = if was_graded != graded {
            super::common::AssignmentChange::prepare(&call, &course, &mut quiz, graded, now).await?
        } else {
            super::common::AssignmentChange::Unchanged
        };
        qdb::update_quiz_full_fields(
            pool,
            quiz.id,
            quiz.title.as_deref(),
            quiz.description.as_deref(),
            quiz.quiz_type.as_deref(),
            quiz.assignment_group_id,
            quiz.assignment_id,
            &quiz.workflow_state,
            quiz.published_at,
            quiz.points_possible,
            quiz.due_at,
            quiz.lock_at,
            quiz.unlock_at,
            quiz.time_limit,
            quiz.disable_timer_autosubmission,
            quiz.shuffle_answers,
            quiz.hide_results.as_deref(),
            quiz.show_correct_answers,
            quiz.show_correct_answers_last_attempt,
            quiz.show_correct_answers_at,
            quiz.hide_correct_answers_at,
            quiz.allowed_attempts,
            quiz.scoring_policy.as_deref(),
            quiz.one_question_at_a_time,
            quiz.cant_go_back,
            quiz.access_code.as_deref(),
            quiz.ip_filter.as_deref(),
            quiz.one_time_results,
            quiz.only_visible_to_overrides,
            quiz.anonymous_submissions,
            quiz.require_lockdown_browser,
            quiz.require_lockdown_browser_for_results,
            quiz.require_lockdown_browser_monitor,
            quiz.lockdown_browser_monitor_data.as_deref(),
            new_quiz_data.as_deref(),
            now,
        )
        .await?;
        if let Some(plan) = &desc_assoc {
            plan.apply(&crate::user_content::Req::from(&call), quiz.id).await?;
        }
        quiz.updated_at = now;
        if let Some(qcount) = published_question_count {
            qdb::update_quiz_counts_and_last_edited(pool, quiz.id, qcount, qcount, None, None).await?;
            quiz.question_count = Some(qcount);
            quiz.unpublished_question_count = Some(qcount);
        }
        let mut pending_recompute = false;
        if let Some(aid) = quiz.assignment_id {
            let asg_ws = if quiz.is_published() {
                "published"
            } else {
                "unpublished"
            };
            let prior_ws = canvas_db::checkpoint_writes::assignment_workflow_state(pool, aid).await?;
            let prior_points = qdb::assignment_points_possible(pool, aid).await?;
            qdb::sync_quiz_linked_assignment(
                pool,
                aid,
                quiz.title.as_deref(),
                quiz.description.as_deref(),
                quiz.due_at,
                quiz.lock_at,
                quiz.unlock_at,
                quiz.points_possible,
                quiz.assignment_group_id,
                asg_ws,
                quiz.only_visible_to_overrides,
                None,
                now,
            )
            .await?;
            let saved = LinkedAssignmentSave {
                points_changed: matches!(assignment_change, super::common::AssignmentChange::Unchanged)
                    && prior_points != quiz.points_possible,
                workflow_changed: prior_ws.as_deref() != Some(asg_ws),
                due_changed: quiz.due_at != orig_quiz.due_at
                    || quiz.only_visible_to_overrides != orig_quiz.only_visible_to_overrides,
                group_changed: quiz.assignment_group_id.is_some()
                    && quiz.assignment_group_id != orig_quiz.assignment_group_id,
            };
            pending_recompute = saved.after_save(&call, &course, aid, me, prior_points, now).await?;
            // `workflow_change_refresh_content_partication_counts`
            if saved.workflow_changed {
                crate::routes::assignments::refresh_participation_counts(pool, course.id, 1, now).await?;
            }
        }
        assignment_change.refresh_students(&call, &course, now).await.map_err(Fallback::after_write)?;
        let changed_title = (orig_quiz.title != quiz.title).then_some(quiz.title.as_deref()).flatten();
        assignment_change.update_assignment(&call, &course, quiz.id, changed_title, now).await.map_err(Fallback::after_write)?;
        // ActiveRecord materializes the assigned attributes first, then
        // the fields read by Quiz validations. SimplyVersioned preserves
        // that order, including which timestamp declares the zone anchor.
        let mut leading: Vec<&str> = assignment_change.version_order().to_vec();
        if leading.is_empty()
            && (quiz.assignment_id.is_some()
                || obj.contains_key("unlock_at")
                || obj.contains_key("show_correct_answers_at")
                || obj.contains_key("hide_correct_answers_at"))
        {
            leading.push("context_id");
            if quiz.assignment_id.is_some() {
                leading.extend(["only_visible_to_overrides", "due_at"]);
            }
            let mut assigned: Vec<_> = obj.keys().map(String::as_str).collect();
            assigned.sort_unstable();
            // `update_api_quiz` deletes `published` before `quiz.attributes =`:
            // a publish alone assigns nothing, and `publish` sets only the state
            let publish_only = assigned == ["published"];
            leading.extend(assigned);
            if publish_only {
                leading.push("workflow_state");
            } else {
                leading.extend([
                    "workflow_state", "points_possible", "quiz_type", "ip_filter", "time_limit",
                    "hide_results", "show_correct_answers_at", "hide_correct_answers_at", "context_type",
                    "title", "description", "cant_go_back", "show_correct_answers_last_attempt",
                    "assignment_id",
                ]);
                if quiz.assignment_id.is_some() {
                    leading.push("last_assignment_id");
                }
                leading.extend([
                    "require_lockdown_browser_for_results", "question_count",
                    "due_at", "lock_at", "unlock_at",
                ]);
            }
        }
        if published_question_count.is_none() && call.ctx.app.test_mode {
            let (_, _, ucount) =
                super::classic_writes::build_quiz_data_for_publish_in(pool, &quiz, now, &zone).await?;
            if Some(ucount) != quiz.unpublished_question_count {
                qdb::set_unpublished_question_count(pool, quiz.id, ucount).await?;
                quiz.unpublished_question_count = Some(ucount);
            }
        }
        canvas_db::quiz_versions::after_save_in_zone(
            pool, Some(&before), quiz.id, now, &leading,
            |attrs| version_dates(attrs, &zone, quiz.due_at, quiz.lock_at),
        ).await?;
        // `update_grades_if_details_changed`: after the save commits
        if pending_recompute {
            crate::routes::assignments::recompute_student_scores(
                call.ctx.app.test_mode, pool, course.id, crate::routes::assignments::RecomputeFrom::Controller, now,
            ).await.map_err(Fallback::after_write)?;
        }
        canvas_db::assignments_store::touch_course(pool, course.id, now).await?;
        if new_quiz_data.is_some() {
            super::common::review_after_publish(pool, course.id, quiz.id, now)
                .await.map_err(Fallback::after_write)?;
        }
        crate::master_courses::mark_downstream_if_child(
            pool,
            "Quizzes::Quiz",
            quiz.id,
            orig_quiz.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::Quiz,
            &mc_changed,
            false,
            now,
        )
        .await?;

        assignment_change.finish(&call, &course, quiz.id, now).await.map_err(Fallback::after_write)?;
    }

    if jsonapi {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
    let asg_subs = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpub = !has_subs && quiz.assignment_id.is_none_or(|aid| !asg_subs.contains(&aid));
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let mod_ids = qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;

    let opts = QuizJsonOpts {
        include_question_types: true,
        jsonapi: false,
        ..QuizJsonOpts::default()
    };
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        am,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        can_unpub,
        mod_ids.contains(&quiz.id),
        in_paced,
        &opts,
    )
    .await?;
    Ok(call.json(serialized))
}

async fn destroy_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(mut quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.delete {
        return Ok(unauthorized(&call));
    }
    if crate::master_courses::is_editing_restricted(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::Quiz,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
    let assignment = super::common::plan_assignment_destroy(&call, course.id, quiz.id, quiz.assignment_id).await?;
    let tags = super::common::QuizTagsDestroy::plan(&call, course.id, quiz.id).await?;

    let now = call.ctx.clock.now_naive();
    tags.run(&call, now).await?;
    qdb::soft_delete_quiz(pool, quiz.id, now, &["context_id", "id", "workflow_state", "deleted_at"]).await.map_err(Fallback::after_write)?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "Quizzes::Quiz",
        quiz.id,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::Quiz,
        &["workflow_state"],
        true,
        now,
    )
    .await?;
    if let Some(plan) = assignment {
        // `Quizzes::Quiz#destroy` -> `assignment.destroy`
        super::common::destroy_quiz_assignment(&call, &course, plan, now).await?;
    }
    quiz.workflow_state = "deleted".into();
    quiz.deleted_at = Some(now);
    quiz.updated_at = now;

    if jsonapi {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    // destroying the quiz and its assignment leaves their overrides active
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = match me {
        Some(uid) => qdb::user_student_section_ids(pool, course.id, uid).await?,
        None => Vec::new(),
    };
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        am,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        !has_subs,
        false,
        in_paced,
        &QuizJsonOpts::default(),
    )
    .await.map_err(Fallback::after_write)?;
    Ok(call.json(serialized))
}

/// `POST /api/v1/courses/{course_id}/quizzes/{id}/reorder` (`Quizzes::QuizSortables#reorder!`)
async fn reorder_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let order_items = parse_reorder_items(&call)?;
    let existing_qs = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    let existing_gs = qdb::list_quiz_groups(pool, quiz.id).await?;

    let mut q_updates: Vec<(i64, i32)> = Vec::new();
    let mut g_updates: Vec<(i64, i32)> = Vec::new();
    let mut pos: i32 = 0;

    for (kind, id) in order_items {
        match kind.as_str() {
            "question" => {
                if existing_qs.iter().any(|q| q.id == id) {
                    pos += 1;
                    q_updates.push((id, pos));
                }
            }
            "group" => {
                if existing_gs.iter().any(|g| g.id == id) {
                    pos += 1;
                    g_updates.push((id, pos));
                }
            }
            _ => {}
        }
    }

    qdb::update_quiz_question_positions(pool, &q_updates, None).await?;
    qdb::update_quiz_group_positions(pool, &g_updates).await?;
    qdb::mark_quiz_edited(pool, quiz.id, call.ctx.clock.now_naive()).await?;

    Ok(StatusCode::NO_CONTENT.into_response())
}

pub fn parse_reorder_items(call: &Call) -> Result<Vec<(String, i64)>, Fallback> {
    let items = match call.params.value("order") {
        Some(Param::List(items)) => items,
        None | Some(Param::Null) => return Err(Fallback::nil_method("filter_map")),
        Some(Param::Hash(h)) => {
            if h.is_empty() {
                return Ok(Vec::new());
            }
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of String into Integer".into(),
            ));
        }
        Some(other) => {
            return Err(Fallback::no_method_on("filter_map", other));
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let obj = match item {
            Param::Hash(obj) => obj,
            Param::Null => return Err(Fallback::nil_method("[]")),
            Param::Str(_) => continue,
            Param::List(_) => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of String into Integer".into(),
                ));
            }
            Param::Num(n) if !n.contains(['.', 'e', 'E']) => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of String into Integer".into(),
                ));
            }
            other => return Err(Fallback::no_method_on("[]", other)),
        };
        let kind = obj
            .get("type")
            .and_then(Param::text)
            .unwrap_or("")
            .to_string();
        let id = obj
            .get("id")
            .and_then(Param::text)
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        out.push((kind, id));
    }
    Ok(out)
}

/// `POST /api/v1/courses/{course_id}/quizzes/{id}/validate_access_code`
async fn validate_access_code_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let visible = quiz_visible_to_user(pool, &quiz, &cp, me, &q_ovs, &ov_students, &student_secs).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.read {
        return Ok(unauthorized(&call));
    }

    let correct = match quiz.access_code.as_deref() {
        Some(code) if !code.trim().is_empty() => call.params.get("access_code") == Some(code),
        _ => false,
    };
    Ok(call.json(Value::Bool(correct)))
}

/// `GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/ip_filters`
async fn ip_filters_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let mut filters: Vec<Value> = Vec::new();
    if let Some(ipf) = quiz.ip_filter.as_deref().filter(|s| !s.trim().is_empty()) {
        filters.push(json!({
            "name": "Current Filter",
            "account": quiz.title,
            "filter": ipf,
        }));
    }

    let chain = qdb::account_chain_for_ip_filters(pool, course.account_id).await?;
    for acct in chain {
        let Some(raw_settings) = acct.settings.as_deref().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let y = crate::api::raised::yaml(raw_settings)?;
        let Some(ip_map) = y.get("ip_filters").and_then(YamlValue::as_hash) else {
            continue;
        };
        let mut pairs: Vec<(String, Value)> = Vec::new();
        for (k, v) in ip_map {
            let key = match k {
                YamlValue::Str(s) | YamlValue::Symbol(s) => s.clone(),
                _ => continue,
            };
            pairs.push((key, super::common::yaml_to_json(v)));
        }
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        for (k, v) in pairs {
            filters.push(json!({
                "name": k,
                "account": acct.name,
                "filter": v,
            }));
        }
    }

    let Some(page) = Page::from_params(&call.params, filters.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&filters).to_vec();
    let base_url = format!(
        "{}/api/v1/courses/{}/quizzes/{}/ip_filters",
        call.origin, crate::shard::to_param(course.id), crate::shard::to_param(quiz.id)
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(
        call.json(json!({ "quiz_ip_filters": slice })),
        &link,
    ))
}

/// `Quizzes::Quiz`'s `LinkedAttachmentHandler` (`html_fields: description`),
/// planned before the save: `None` for a description the save doesn't change.
async fn description_associations(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz_id: Option<i64>,
    new: Option<&str>,
    old: Option<&str>,
) -> Result<Option<crate::user_content::Associations>, Fallback> {
    if quiz_id.is_some() && new == old {
        return Ok(None);
    }
    let owner = crate::user_content::Owner {
        class: "Quizzes::Quiz",
        id: quiz_id,
        context: Some(("Course", course.id)),
        root_account_id: Some(course.root_account_id),
        concern: None,
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let plan = crate::user_content::plan_associations(&crate::user_content::Req::from(call), new, &owner, me).await?;
    Ok((!plan.is_empty()).then_some(plan))
}

/// `update_api_quiz`'s `process_incoming_html_content(description)`, then the
/// model's `sanitize_field :description`.
async fn incoming_description(call: &Call, course_id: i64, raw: &str) -> Result<String, Fallback> {
    let processed = crate::user_content::process_incoming(&crate::user_content::Req::from(call), raw).await?;
    let clean = crate::user_content::sanitize(&processed)?;
    // the response renders it with `api_user_content`; a case that can't be
    // rendered must go to Rails before anything is written
    let c = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: None,
        location: None,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        is_public: false,
    };
    crate::user_content::rewrite(call, &clean, &c).await?;
    Ok(clean)
}

/// What the quiz's `update_assignment` save changed on its linked assignment.
struct LinkedAssignmentSave {
    points_changed: bool,
    workflow_changed: bool,
    due_changed: bool,
    group_changed: bool,
}

impl LinkedAssignmentSave {
    /// The assignment's after_save callbacks, in Rails' order:
    /// `update_submissions_and_grades_if_details_changed`,
    /// `update_submissions_later` and `update_cached_due_dates`. Returns
    /// whether `update_grades_if_details_changed` left a recompute for after
    /// the commit.
    async fn after_save(
        &self, call: &Call, course: &canvas_db::serializer_rows::Course, aid: i64, me: Option<i64>, prior_points: Option<f64>,
        now: chrono::NaiveDateTime,
    ) -> Result<bool, Fallback> {
        use crate::routes::assignments::api_crud;
        let pool = call.ctx.app.db.default_pool();
        let graded = if self.points_changed {
            canvas_db::assignments_store::assignment_graded_submission_ids(pool, aid).await?
        } else {
            Vec::new()
        };
        let mut pending_recompute = false;
        if !graded.is_empty() {
            api_crud::update_student_submissions(call, course.id, aid, me, prior_points, &graded, true, now).await?;
        } else {
            pending_recompute = self.points_changed || self.workflow_changed || self.due_changed || self.group_changed;
        }
        if self.points_changed {
            // `update_submissions_later`: every submission saved again
            if call.ctx.app.test_mode {
                let post_manually = canvas_db::assignments_store::assignment_post_manually(pool, course.id, aid).await?;
                let checkpoints = api_crud::course_feature_enabled(call, course.id, "discussion_checkpoints")
                    .await
                    .map_err(Fallback::after_write)?;
                for sid in canvas_db::assignments_store::assignment_submission_ids(pool, aid).await? {
                    canvas_db::submissions_grading::resave_submission(pool, sid, post_manually, checkpoints, "MISSING", now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
            } else {
                api_crud::enqueue_update_submissions(pool, "Assignment", aid, now).await?;
            }
        }
        if self.workflow_changed || self.due_changed {
            // `update_cached_due_dates`
            let save = crate::routes::assignments::NewAssignmentSave::plan(call, course.id, "quiz update_assignment").await?;
            save.refresh_students_for(&call.ctx.app, course.id, course.root_account_id, aid, me, "quiz update_assignment", now, false)
                .await?;
            canvas_db::assignments_store::mark_course_progressions_outdated(pool, course.id).await?;
        }
        Ok(pending_recompute)
    }
}
