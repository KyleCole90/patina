//! Additional Batch 2 courses handlers (`unconclude`, `observer_pairing_codes_csv`,
//! `link_enrollment`, `move_enrollment`, `start_youtube_migration_scan`,
//! `update_youtube_migration_scan`).

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::courses_rows as cdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use super::{Outcome, Perm, accept_language, english, find_course_full};
use crate::AppState;
use crate::api::{self, Call, Fallback};

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

/// `RecordNotFound` after `get_context` found the course.
fn course_nf(course_id: i64) -> Fallback {
    Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None))
}

fn fix_pg_timestamps(v: &mut serde_json::Value) {
    if let Some(obj) = v.as_object_mut() {
        for k in ["uuid", "computed_final_score", "computed_current_score"] {
            obj.shift_remove(k);
        }
        for val in obj.values_mut() {
            if let serde_json::Value::String(s) = val {
                let b = s.as_bytes();
                if b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' {
                    *s = format!("{}Z", &s[..19]);
                }
            }
        }
    }
}

fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// `GET /courses/:course_id/observer_pairing_codes.csv` (`courses#observer_pairing_codes_csv`).
pub async fn observer_pairing_codes_csv(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        observer_pairing_codes_csv_action(call, course_id, xhr, lang)
    })
    .await
}

async fn observer_pairing_codes_csv_action(
    call: Call,
    raw_course: String,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let me = call.ctx.user_id();
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let pool = call.ctx.app.db.default_pool();
    // `render_unauthorized_action` for a csv request: `format.all`
    // logged out it says "Unauthenticated", cached as `no-cache`
    let plain_unauthorized = || {
        let body = if me.is_some() { "Unauthorized" } else { "Unauthenticated" };
        let mut res = (
            axum::http::StatusCode::UNAUTHORIZED,
            [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            body,
        )
            .into_response();
        let h = res.headers_mut();
        if me.is_some() {
            h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        } else {
            h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
        }
        res
    };
    if !cdb::account_has_self_registration(pool, course.root_account_id).await? {
        return Ok(plain_unauthorized());
    }
    let Some(me) = me else {
        return Ok(plain_unauthorized());
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                Some(UserId(me)),
                "generate_observer_pairing_code",
            )
        })
        .await?;
    if !allowed {
        return Ok(plain_unauthorized());
    }
    let students = cdb::course_active_students_for_pairing(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();
    let expires_at = now + chrono::Duration::days(7);
    let expires_str = expires_at.format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let mut out = String::from("Last Name,First Name,SIS ID,Pairing Code,Expires At\n");
    for stu in students {
        let code: String = super::settings::random_uuid()
            .chars()
            .filter(|c| *c != '-')
            .take(6)
            .collect();
        cdb::insert_observer_pairing_code(pool, stu.user_id, &code, expires_at, now).await?;
        let (last_name, first_name) = match stu.sortable_name.as_deref() {
            Some(sn) if sn.contains(',') => {
                let mut parts = sn.splitn(2, ',');
                (parts.next().unwrap_or("").trim(), parts.next().unwrap_or("").trim())
            }
            Some(sn) => (sn.trim(), ""),
            None => ("", ""),
        };
        let sis = stu.sis_user_id.as_deref().unwrap_or("");
        let code_cell = format!("=\"{code}\"");
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            csv_field(last_name),
            csv_field(first_name),
            csv_field(sis),
            csv_field(&code_cell),
            csv_field(&expires_str),
        ));
    }
    let fname = format!("{}_Pairing_Codes.csv", course.course_code.as_deref().unwrap_or(""));
    let mut res = (StatusCode::OK, out).into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{fname}\"; filename*=UTF-8''{fname}")) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `POST /courses/:course_id/unconclude` (`courses#unconclude`).
pub async fn unconclude(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    let headers = req.headers().clone();
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        unconclude_action(call, course_id, headers, xhr, lang, wants_json)
    })
    .await
}

async fn unconclude_action(
    call: Call,
    raw_course: String,
    headers: HeaderMap,
    xhr: bool,
    lang: Option<String>,
    wants_json: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let Some(me) = call.ctx.user_id() else {
        return crate::routes::courses::web_require_user(&call, wants_json);
    };
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                Some(UserId(me)),
                "manage_courses_conclude",
            )
        })
        .await?;
    if !allowed {
        return crate::routes::courses::web_refuse_at(&call, wants_json, crate::page::error_pages::ErrorAt::new("Course", course.id, None));
    }
    let pool = call.ctx.app.db.default_pool();
    let is_completed = course.workflow_state == "completed";
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    if is_completed {
        cdb::unconclude_course_in_tx(&mut tx, course.id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let audit_uuid = super::settings::random_uuid();
    let req_id = super::settings::random_uuid();
    let _ = cdb::insert_course_audit_record(
        &mut tx,
        &cdb::CourseAuditRecord {
            uuid: &audit_uuid,
            account_id: course.account_id,
            course_id: course.id,
            data_json: "{}",
            event_source: "manual",
            event_type: "unconcluded",
            request_id: &req_id,
            user_id: Some(me),
            created_at: now,
        },
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    if is_completed {
        // `update_enrolled_users` + `recalculate_course_enrollment_states`
        super::writes::recalculate_course_enrollment_states(pool, course.id, now)
            .await
            .map_err(Fallback::after_write)?;
        cdb::touch_course_enrollments_and_users(pool, course.id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let target = format!("{}/courses/{}", call.origin, course.id);
    let mut res = crate::redirect::found(&target);
    crate::routes::accounts::reports_misc::add_flash_cookie(
        &call,
        &headers,
        &mut res,
        "notice",
        "Course un-concluded",
    );
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `POST /courses/:course_id/link_enrollment` (`courses#link_enrollment`).
pub async fn link_enrollment(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| {
        link_enrollment_action(call, course_id, xhr, wants_json)
    })
    .await
}

async fn link_enrollment_action(call: Call, raw_course: String, xhr: bool, wants_json: bool) -> Outcome {
    let Some(me) = call.ctx.user_id() else {
        return crate::routes::courses::web_require_user(&call, wants_json);
    };
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "allow_course_admin_actions"))
        .await?;
    if !allowed {
        return crate::routes::courses::web_refuse_at(&call, wants_json, crate::page::error_pages::ErrorAt::new("Course", course.id, None));
    }
    // `@context.observer_enrollments.find(params[:enrollment_id])`: no param is `find(nil)`
    let Some(eid) = call.params.get("enrollment_id").map(crate::api::find::find_id).transpose()?.flatten() else {
        return Err(course_nf(course.id));
    };
    let pool = call.ctx.app.db.default_pool();
    if !cdb::course_has_observer_enrollment(pool, course.id, eid).await? {
        return Err(course_nf(course.id));
    }
    let student_id: Option<i64> = match call.params.get("student_id") {
        Some("none") => None,
        // `@context.students.find(params[:student_id])`, `find(nil)` without one
        raw => {
            let sid = raw.map(crate::api::find::find_id).transpose()?.flatten();
            let Some(sid) = sid else {
                return Err(course_nf(course.id));
            };
            if !cdb::course_has_student(pool, course.id, sid).await? {
                return Err(course_nf(course.id));
            }
            Some(sid)
        }
    };
    let now = call.ctx.clock.now_naive();
    cdb::set_enrollment_associated_user(pool, eid, student_id, now).await?;
    let raw = cdb::enrollment_row_json(pool, eid)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut val: serde_json::Value = serde_json::from_str(&raw).map_err(crate::api::Fallback::after_write)?;
    fix_pg_timestamps(&mut val);
    let assoc_name = match student_id {
        Some(sid) => canvas_db::users_rows::find_user(pool, sid).await?.and_then(|u| u.name),
        None => None,
    };
    if let Some(obj) = val.as_object_mut() {
        obj.shift_remove("type");
        if obj.get("stuck_sis_fields").is_none_or(serde_json::Value::is_null) {
            obj.insert("stuck_sis_fields".into(), json!([]));
        }
        if obj.get("total_activity_time").is_none_or(serde_json::Value::is_null) {
            obj.insert("total_activity_time".into(), json!(0));
        }
        obj.insert("associated_user_name".into(), json!(assoc_name));
    }
    let mut res = call.json(json!({ "enrollment": val }));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `POST /courses/:course_id/move_enrollment/:id` (`courses#move_enrollment`).
pub async fn move_enrollment(
    State(app): State<AppState>,
    Path((course_id, enrollment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| {
        move_enrollment_action(call, course_id, enrollment_id, xhr, wants_json)
    })
    .await
}

async fn move_enrollment_action(
    call: Call,
    raw_course: String,
    raw_eid: String,
    xhr: bool,
    wants_json: bool,
) -> Outcome {
    let Some(me) = call.ctx.user_id() else {
        return crate::routes::courses::web_require_user(&call, wants_json);
    };
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    // `@context.enrollments.find(params[:id])`
    let Some(eid) = crate::api::find::find_id(&raw_eid)? else {
        return Err(course_nf(course.id));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(enr) = cdb::find_course_enrollment_basic(pool, course.id, eid).await? else {
        return Err(course_nf(course.id));
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_move = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let u = Some(UserId(me));
            let mut ok = matches!(enr.r#type.as_str(), "StudentEnrollment" | "ObserverEnrollment")
                && p.grants(c, u, "manage_students");
            ok = ok || p.grants(c, u, "allow_course_admin_actions");
            if enr.sis_batch_id.is_some() {
                ok = ok
                    && (p.grants(c, u, "manage_account_settings")
                        || p.grants(c, u, "manage_sis"));
            }
            ok
        })
        .await?;
    if !can_move {
        return crate::routes::courses::web_refuse_at(&call, wants_json, crate::page::error_pages::ErrorAt::new("Course", course.id, None));
    }
    // no param: the dup check's `course_section_id=NULL` matches nothing, then
    // `@context.course_sections.find(nil)` raises `RecordNotFound`; a string
    // Postgres can't cast is a `StatementInvalid` 500
    let sec_id = match call.params.get("course_section_id") {
        None => return Err(course_nf(course.id)),
        Some(s) => s.parse::<i64>().map_err(|_| {
            Fallback::raised(
                "ActiveRecord::StatementInvalid",
                format!("PG::InvalidTextRepresentation: ERROR:  invalid input syntax for type bigint: \"{s}\""),
            )
        })?,
    };
    if cdb::has_duplicate_section_enrollment(pool, course.id, eid, enr.user_id, sec_id, &enr.r#type, enr.associated_user_id).await? {
        let raw = cdb::enrollment_row_json(pool, eid)
            .await?
            .ok_or(Fallback("move_enrollment dup row"))?;
        let mut val: serde_json::Value = serde_json::from_str(&raw).expect("row_to_json is JSON");
        fix_pg_timestamps(&mut val);
        if let Some(obj) = val.as_object_mut() {
            obj.shift_remove("type");
            if obj.get("stuck_sis_fields").is_none_or(serde_json::Value::is_null) {
                obj.insert("stuck_sis_fields".into(), json!([]));
            }
            if obj.get("total_activity_time").is_none_or(serde_json::Value::is_null) {
                obj.insert("total_activity_time".into(), json!(0));
            }
        }
        let mut res = call.enc.render(StatusCode::FORBIDDEN, json!({ "enrollment": val }));
        apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }
    if !cdb::course_has_section(pool, course.id, sec_id).await? {
        return Err(course_nf(course.id));
    }
    let now = call.ctx.clock.now_naive();
    cdb::update_enrollment_section(pool, eid, sec_id, now).await?;
    let raw = cdb::enrollment_row_json(pool, eid)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut val: serde_json::Value = serde_json::from_str(&raw).map_err(crate::api::Fallback::after_write)?;
    fix_pg_timestamps(&mut val);
    if let Some(obj) = val.as_object_mut() {
        obj.shift_remove("type");
        if obj.get("stuck_sis_fields").is_none_or(serde_json::Value::is_null) {
            obj.insert("stuck_sis_fields".into(), json!([]));
        }
        if obj.get("total_activity_time").is_none_or(serde_json::Value::is_null) {
            obj.insert("total_activity_time".into(), json!(0));
        }
    }
    let mut res = call.json(json!({ "enrollment": val }));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}
