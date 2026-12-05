//! Wave 16 route-coverage ports for `courses`:
//! - `POST /api/v1/courses/:id/dismiss_migration_limitation_message`
//! - `GET /courses/:course_id/self_enrollment/:self_enrollment`
//! - `POST /courses/:course_id/self_unenrollment/:self_unenrollment`
//! - `POST /courses/:course_id/re_send_invitations`

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::courses_rows as cdb;
use canvas_db::enrollments_store as estore;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use super::{Outcome, Perm, accept_language, english, find_course_full, require_user};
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

fn empty_json_response(status: StatusCode, xhr: bool) -> Response {
    let mut res = (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        )],
        "",
    )
        .into_response();
    if xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    } else {
        apply_cache_buster(&mut res, false);
    }
    res
}

/// `POST /api/v1/courses/:id/dismiss_migration_limitation_message` (`courses#dismiss_migration_limitation_msg`).
pub async fn dismiss_migration_limitation_msg(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        dismiss_migration_limitation_msg_action(call, id, lang)
    })
    .await
}

async fn dismiss_migration_limitation_msg_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_id, true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    if cdb::delete_quiz_migration_alert(pool, course.id, me).await? {
        Ok(call.json(json!({ "success": true })))
    } else {
        Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "message": "Quiz migration alert not found" }),
        ))
    }
}

/// `GET /courses/:course_id/self_enrollment/:self_enrollment` (`courses#self_enrollment`).
pub async fn self_enrollment(
    State(app): State<AppState>,
    Path((course_id, code)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve(app, req, move |call| {
        self_enrollment_action(call, course_id, code, xhr)
    })
    .await
}

async fn self_enrollment_action(
    call: Call,
    raw_course: String,
    code: String,
    xhr: bool,
) -> Outcome {
    // get_context's `api_find`; a missing course is the 404 page, which stays in Rails
    let Some(cid) = crate::api::find::course_id(&call, &raw_course).await? else {
        return Err(Fallback("courses#self_enrollment course not found HTML"));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some((short_code, long_code)) = cdb::course_self_enrollment_codes(pool, cid).await? else {
        return Err(Fallback("courses#self_enrollment course not found HTML"));
    };
    let loc = match short_code {
        Some(sc) if !sc.is_empty() && (code == sc || code == long_code) => {
            format!("{}/enroll/{sc}", call.origin)
        }
        _ => format!("{}/courses/{cid}", call.origin),
    };
    let mut res = crate::redirect::found(&loc);
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `POST /courses/:course_id/self_unenrollment/:self_unenrollment` (`courses#self_unenrollment`).
pub async fn self_unenrollment(
    State(app): State<AppState>,
    Path((course_id, uuid)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| {
        self_unenrollment_action(call, course_id, uuid, xhr)
    })
    .await
}

async fn self_unenrollment_action(
    call: Call,
    raw_course: String,
    uuid: String,
    xhr: bool,
) -> Outcome {
    let Some(login) = &call.ctx.login else {
        return Err(Fallback("courses#self_unenrollment unauthenticated"));
    };
    if !matches!(login.source, crate::Source::Session) {
        return Err(Fallback("courses#self_unenrollment non-session"));
    }
    let me = login.user.id;
    let Some(cid) = crate::api::find::course_id(&call, &raw_course).await? else {
        return Err(Fallback("courses#self_unenrollment course not found HTML"));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(_) = cdb::course_self_enrollment_codes(pool, cid).await? else {
        return Err(Fallback("courses#self_unenrollment course not found HTML"));
    };
    let enr = cdb::context_enrollment_for_user(pool, cid, me).await?;
    let matched = enr.filter(|e| {
        !uuid.is_empty()
            && e.uuid.as_deref() == Some(uuid.as_str())
            && e.self_enrolled == Some(true)
    });
    let Some(e_row) = matched else {
        return Ok(empty_json_response(StatusCode::BAD_REQUEST, xhr));
    };
    if e_row.workflow_state == "completed" {
        // Already concluded: Rails `conclude` is a no-op transition or raises? Let Rails handle non-active.
        return Err(Fallback("courses#self_unenrollment already concluded"));
    }
    if e_row.workflow_state != "active"
        || e_row.temporary_enrollment_source_user_id.is_some()
        || estore::has_enrollment_write_side_effects(pool, cid, me).await?
    {
        return Err(Fallback("courses#self_unenrollment callbacks"));
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    estore::update_enrollment_workflow_state(&mut *tx, e_row.id, "completed", Some(Some(now)), now).await?;
    estore::upsert_enrollment_state(
        &mut *tx,
        e_row.id,
        e_row.root_account_id,
        "completed",
        None,
        None,
        false,
        now,
    )
    .await?;
    estore::delete_student_allocation_rules(&mut *tx, me, cid).await?;
    estore::touch_user(&mut *tx, me, now).await?;
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;

    Ok(empty_json_response(StatusCode::OK, xhr))
}

/// `POST /courses/:course_id/re_send_invitations` (`courses#re_send_invitations`).
pub async fn re_send_invitations(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        re_send_invitations_action(call, course_id, wants_json, xhr, lang)
    })
    .await
}

async fn re_send_invitations_action(
    call: Call,
    raw_course: String,
    wants_json: bool,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let Some(login) = &call.ctx.login else {
        return crate::routes::files::web_refuse(&call, wants_json, "courses#re_send_invitations unauthenticated");
    };
    if !matches!(login.source, crate::Source::Session) {
        return Err(Fallback("courses#re_send_invitations non-session"));
    }
    let me = login.user.id;
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback("courses#re_send_invitations course not found")),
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
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, Some(UserId(me)), "manage_students")
                || p.grants(c, Some(UserId(me)), "allow_course_admin_actions")
        })
        .await?;
    if !allowed {
        return crate::routes::files::web_refuse(&call, wants_json, "courses#re_send_invitations unauthorized HTML");
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let course_gid = default_shard * 10_000_000_000_000 + course.id;

    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("Course", course.id, "re_send_invitations!")
            .arg(canvas_jobs::ruby::RubyValue::ActiveRecord {
                class: "User".into(),
                id: me,
            }),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        singleton: Some(format!("course:re_send_invitations!:{course_gid}")),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(Fallback::after_write)?;

    let mut res = if wants_json {
        call.json(json!({ "re_sent": true }))
    } else {
        crate::redirect::found(&format!("{}/courses/{}/settings", call.origin, course.id))
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}
