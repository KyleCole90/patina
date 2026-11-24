//! `GradebookHistoryApiController`:
//! - `GET /api/v1/courses/{course_id}/gradebook_history/days`
//! - `GET /api/v1/courses/{course_id}/gradebook_history/{date}`
//! - `GET /api/v1/courses/{course_id}/gradebook_history/{date}/graders/{grader_id}/assignments/{assignment_id}/submissions`
//! - `GET /api/v1/courses/{course_id}/gradebook_history/feed`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::gradebook_rows as db;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::Value;

use super::{
    Outcome, Perms, load_course, not_found, parse_id, str_to_bool, strip_json_ext, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

pub async fn days(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_days(call, course_id)).await
}

pub async fn day_details(
    State(app): State<AppState>,
    Path((course_id, date)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        handle_day_details(call, course_id, date)
    })
    .await
}

pub async fn submissions(
    State(app): State<AppState>,
    Path((course_id, date, grader_id, assignment_id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        handle_submissions(call, course_id, date, grader_id, assignment_id)
    })
    .await
}

pub async fn feed(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_feed(call, course_id)).await
}

fn parse_day_bounds(raw_date: &str) -> Result<(NaiveDateTime, NaiveDateTime), Fallback> {
    let clean = strip_json_ext(raw_date);
    let d = NaiveDate::parse_from_str(clean, "%Y-%m-%d")
        .map_err(|_| Fallback("invalid gradebook_history date"))?;
    let start = d.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
    let end = d.and_time(NaiveTime::from_hms_nano_opt(23, 59, 59, 999_999_999).unwrap());
    Ok((start, end))
}

async fn handle_days(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course(course.id, Some(login.user.id), "manage_grades")
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let all_subs = db::history_submissions(pool, course.id, None, None, None).await?;
    if all_subs.is_empty() {
        let Some(page) = Page::from_params(&call.params, 0) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let base = format!(
            "{}/api/v1/courses/{}/gradebook_history/days",
            call.origin, course.id
        );
        return Ok(api::with_link(
            call.json(Value::Array(vec![])),
            &page.link_header(&base, &call.params),
        ));
    }

    Err(Fallback("gradebook_history_api#days non-empty assignment_json"))
}

async fn handle_day_details(call: Call, raw_course_id: String, raw_date: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course(course.id, Some(login.user.id), "manage_grades")
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let bounds = parse_day_bounds(&raw_date)?;
    let pool = call.ctx.app.db.default_pool();
    let all_subs = db::history_submissions(pool, course.id, Some(bounds), None, None).await?;
    if all_subs.is_empty() {
        let Some(page) = Page::from_params(&call.params, 0) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let clean_date = strip_json_ext(&raw_date);
        let base = format!(
            "{}/api/v1/courses/{}/gradebook_history/{clean_date}",
            call.origin, course.id
        );
        return Ok(api::with_link(
            call.json(Value::Array(vec![])),
            &page.link_header(&base, &call.params),
        ));
    }

    Err(Fallback("gradebook_history_api#day_details non-empty assignment_json"))
}

async fn handle_submissions(
    call: Call,
    raw_course_id: String,
    raw_date: String,
    raw_grader_id: String,
    raw_assignment_id: String,
) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course(course.id, Some(login.user.id), "manage_grades")
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let _bounds = parse_day_bounds(&raw_date)?;
    let _grader_id = strip_json_ext(&raw_grader_id)
        .parse::<i64>()
        .map_err(|_| Fallback("invalid grader_id"))?;
    let Some(aid) = parse_id(&raw_assignment_id) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    if !db::assignment_exists(pool, aid).await? {
        return Ok(not_found(&call));
    }
    Err(Fallback("gradebook_history_api#submissions versioned submission_attempt_json"))
}

async fn handle_feed(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course(course.id, Some(login.user.id), "manage_grades")
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let user_filter = match call.params.get("user_id") {
        Some(raw) => {
            let Some(uid) = parse_id(raw) else {
                return Ok(not_found(&call));
            };
            if !db::user_exists(pool, uid).await? {
                return Ok(not_found(&call));
            }
            Some(uid)
        }
        None => None,
    };
    let assignment_filter = match call.params.get("assignment_id") {
        Some(raw) => {
            let Some(aid) = parse_id(raw) else {
                return Ok(not_found(&call));
            };
            if !db::assignment_exists(pool, aid).await? {
                return Ok(not_found(&call));
            }
            Some(aid)
        }
        None => None,
    };
    let ascending = str_to_bool(call.params.get("ascending"));
    let version_ids =
        db::feed_version_ids(pool, course.id, assignment_filter, user_filter, ascending).await?;
    if version_ids.is_empty() {
        let Some(page) = Page::from_params(&call.params, 0) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let base = format!(
            "{}/api/v1/courses/{}/gradebook_history/feed",
            call.origin, course.id
        );
        return Ok(api::with_link(
            call.json(Value::Array(vec![])),
            &page.link_header(&base, &call.params),
        ));
    }

    Err(Fallback("gradebook_history_api#feed non-empty versioned submission_attempt_json"))
}
