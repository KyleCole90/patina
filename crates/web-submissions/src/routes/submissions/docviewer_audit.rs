//! `DocviewerAuditEventsController#create` (`app/controllers/docviewer_audit_events_controller.rb`):
//! - `POST /submissions/:submission_id/docviewer_audit_events` (and `.json`)

use axum::extract::{Path, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, PRAGMA};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::PgPool;
use canvas_db::submissions_rows::{self as sdb, DocviewerSubRow};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{SubPerm, parse_local_id};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};
use crate::page::error_pages::ErrorAt;
use crate::page::services_jwt::{decode_jwt, ruby_base64_decode};
use crate::routes::speedgrader::common::{course_account_membership_allows, generate_anonymous_id};

type Outcome = Result<Response, Fallback>;

const DOCVIEWER_EVENT_TYPES: &[&str] = &[
    "docviewer_area_created",
    "docviewer_area_deleted",
    "docviewer_area_updated",
    "docviewer_comment_created",
    "docviewer_comment_deleted",
    "docviewer_comment_updated",
    "docviewer_free_draw_created",
    "docviewer_free_draw_deleted",
    "docviewer_free_draw_updated",
    "docviewer_free_text_created",
    "docviewer_free_text_deleted",
    "docviewer_free_text_updated",
    "docviewer_highlight_created",
    "docviewer_highlight_deleted",
    "docviewer_highlight_updated",
    "docviewer_point_created",
    "docviewer_point_deleted",
    "docviewer_point_updated",
    "docviewer_strikeout_created",
    "docviewer_strikeout_deleted",
    "docviewer_strikeout_updated",
];

const ANNOTATION_BODY_KEYS: &[&str] = &[
    "color",
    "content",
    "created_at",
    "modified_at",
    "page",
    "type",
];

pub async fn create(
    State(app): State<AppState>,
    Path(raw_sub_id): Path<String>,
    req: Request,
) -> Response {
    let json_ext = req.uri().path().ends_with(".json");
    let wants_json = json_ext
        || crate::api::format::negotiated_accept(req.headers()).is_some_and(|a| {
            let l = a.to_ascii_lowercase();
            l.contains("application/json") || l.contains("*/*")
        });
    api::serve_json_no_csrf(app, req, move |call| create_action(call, raw_sub_id, wants_json)).await
}

fn err_no_ctx() -> ErrorAt {
    ErrorAt {
        no_context: true,
        js_env_from_view: true,
        ..ErrorAt::default()
    }
}

fn json_status(status: StatusCode, body: Value, no_store: bool) -> Response {
    let bytes = serde_json::to_string(&body).unwrap_or_else(|_| "{}".into());
    let mut res = (status, bytes).into_response();
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    if no_store {
        h.insert(PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    } else {
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}

fn parse_attachment_ids(csv: Option<&str>, single: Option<i64>) -> Vec<i64> {
    let mut ids: Vec<i64> = csv
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    if let Some(a) = single
        && !ids.contains(&a)
    {
        ids.push(a);
    }
    ids
}

fn yaml_str(doc: &Yaml, key: &str) -> Option<String> {
    match doc.get(key)? {
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.clone()),
        Yaml::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

fn yaml_i64(doc: &Yaml, key: &str) -> Option<i64> {
    match doc.get(key)? {
        Yaml::Int(n) => Some(*n),
        Yaml::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `DocviewerAuditEventsController#canvadoc_from_submission`.
async fn canvadoc_from_submission(
    pool: &PgPool,
    sub: &DocviewerSubRow,
    document_id: &str,
) -> Result<Option<i64>, canvas_db::Error> {
    if sub
        .submission_types
        .as_deref()
        .is_some_and(|st| st.contains("student_annotation"))
        && let Some(att_id) = sub.annotatable_attachment_id
    {
        if let Some(cd_id) = sdb::docviewer_find_canvadoc_by_att_and_doc(pool, &[att_id], document_id).await? {
            return Ok(Some(cd_id));
        }
    }

    // `submission.submission_history.reverse_each`: latest version first.
    let versions = sdb::docviewer_submission_version_yamls(pool, sub.id).await?;

    if versions.is_empty() {
        if sub.submission_type.as_deref() == Some("student_annotation") {
            return Ok(sdb::docviewer_find_annotation_ctx_canvadoc(pool, sub.id, sub.attempt, document_id).await?);
        }
        let att_ids = parse_attachment_ids(sub.attachment_ids.as_deref(), sub.attachment_id);
        return Ok(sdb::docviewer_find_canvadoc_by_att_and_doc(pool, &att_ids, document_id).await?);
    }

    for raw in versions.into_iter().flatten() {
        let Ok(doc) = yaml::decode(&raw) else {
            continue;
        };
        let stype = yaml_str(&doc, "submission_type");
        let attempt = yaml_i64(&doc, "attempt").map(|n| n as i32);
        if stype.as_deref() == Some("student_annotation") {
            if let Some(cd_id) = sdb::docviewer_find_annotation_ctx_canvadoc(pool, sub.id, attempt, document_id).await? {
                return Ok(Some(cd_id));
            }
        } else {
            let att_ids = parse_attachment_ids(
                yaml_str(&doc, "attachment_ids").as_deref(),
                yaml_i64(&doc, "attachment_id"),
            );
            if let Some(cd_id) = sdb::docviewer_find_canvadoc_by_att_and_doc(pool, &att_ids, document_id).await? {
                return Ok(Some(cd_id));
            }
        }
    }

    Ok(None)
}

/// `DocviewerAuditEventsController#admin_or_student`:
/// `course.account_membership_allows(user)` OR `user.enrollments.find_by!(course:).student_or_fake_student?`.
/// Returns `Ok(None)` when `find_by!` would raise `ActiveRecord::RecordNotFound`.
async fn admin_or_student(
    call: &Call,
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<bool>, Fallback> {
    let gscope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(call, &gscope, &CourseworkScope::default(), None).await?;
    let is_admin = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course_id))
                .is_some_and(|c| course_account_membership_allows(p, c, UserId(user_id), None))
        })
        .await?;
    if is_admin {
        return Ok(Some(true));
    }

    let enroll_type = sdb::docviewer_user_course_enrollment_type(pool, user_id, course_id)
        .await
        .map_err(canvas_db::Error::from)?;

    let Some(etype) = enroll_type else {
        return Ok(None);
    };
    Ok(Some(matches!(
        etype.as_str(),
        "StudentEnrollment" | "StudentViewEnrollment"
    )))
}

fn param_scalar_json(p: &Param) -> Value {
    match p {
        Param::Null => Value::Null,
        Param::Str(s) => Value::String(s.clone()),
        Param::Bool(b) => Value::Bool(*b),
        Param::Num(s) => serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.clone())),
        Param::List(_) | Param::Hash(_) => Value::Null,
    }
}

fn json_is_blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::String(s) => s.chars().all(char::is_whitespace),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        Value::Number(_) => false,
    }
}

async fn create_action(call: Call, raw_sub_id: String, wants_json: bool) -> Outcome {
    let raw_sub_id = api::format::segment(&raw_sub_id)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    // `before_action :check_jwt_token`
    let token = call.params.get("token").unwrap_or("");
    let canvadoc_secret = crate::dynamic_settings::find(None)
        .service("canvadoc")
        .get_failsafe(Some(pool), call.ctx.app.test_mode, "secret")
        .await
        .map(|s| ruby_base64_decode(&s));
    let jwt_keys = crate::security_yml::jwt_encryption_keys()?;
    let mut keys: Vec<Option<&[u8]>> = Vec::with_capacity(1 + jwt_keys.len());
    keys.push(canvadoc_secret.as_deref());
    for k in jwt_keys {
        keys.push(Some(k.as_bytes()));
    }
    if token.is_empty() || decode_jwt(token.as_bytes(), &keys, call.ctx.clock.now().timestamp()).is_err() {
        return Ok(json_status(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "JWT signature invalid" }),
            false,
        ));
    }

    let sub_id = parse_local_id(raw_sub_id)?;
    let sub = sdb::docviewer_load_submission(pool, sub_id)
        .await
        .map_err(canvas_db::Error::from)?;

    let Some(sub) = sub else {
        return Err(Fallback::not_found_at(err_no_ctx()));
    };

    let document_id = call.params.get("document_id").unwrap_or("");
    let Some(canvadoc_id) = canvadoc_from_submission(pool, &sub, document_id).await? else {
        return Err(Fallback::not_found_at(err_no_ctx()));
    };

    let Some(raw_user_id) = call.params.get("canvas_user_id") else {
        return Err(Fallback::not_found_at(err_no_ctx()));
    };
    let user_id = parse_local_id(raw_user_id)?;
    let user_exists = sdb::docviewer_user_exists(pool, user_id)
        .await
        .map_err(canvas_db::Error::from)?;
    if !user_exists {
        return Err(Fallback::not_found_at(err_no_ctx()));
    }

    let moderated = sub.moderated_grading.unwrap_or(false);
    let anonymous = sub.anonymous_grading.unwrap_or(false);
    if !moderated && !anonymous {
        return Ok(json_status(
            StatusCode::NOT_ACCEPTABLE,
            json!({ "message": "Assignment is neither anonymous nor moderated" }),
            true,
        ));
    }

    // Check `docviewer_audit_event` param presence BEFORE writing moderation_grader?
    // No: Rails runs `ensure_grader_can_adjudicate` BEFORE `docviewer_audit_event_params`.
    // We still validate `admin_or_student` first (no writes yet).
    let mut need_adjudicate = false;
    if moderated && sub.grades_published_at.is_none() {
        let Some(is_admin_or_student) = admin_or_student(&call, pool, sub.course_id, user_id).await? else {
            return Err(Fallback::not_found_at(err_no_ctx()));
        };
        need_adjudicate = !is_admin_or_student;
    }

    if need_adjudicate {
        // write-safety: moderation_grader slot creation is idempotent on (assignment_id, user_id)
        let ok = sdb::docviewer_ensure_grader_can_adjudicate(
            pool,
            sub.assignment_id,
            sub.grader_count.unwrap_or(0),
            sub.final_grader_id,
            user_id,
            now,
            generate_anonymous_id,
        )
        .await
        .map_err(canvas_db::Error::from)?;
        if !ok {
            return Ok(json_status(
                StatusCode::FORBIDDEN,
                json!({ "message": "Reached maximum number of graders for assignment" }),
                true,
            ));
        }
    }

    // `params.require(:docviewer_audit_event).permit(...)`
    let ev_param = match call.params.value("docviewer_audit_event") {
        Some(p) if !p.blank() => p,
        _ => {
            // write-safety: `PARAMETER_MISSING` is intercepted locally by `error_pages::rescued` (never proxies)
            return Err(Fallback::parameter_missing_at(err_no_ctx()));
        }
    };
    let Param::Hash(ev_map) = ev_param else {
        // write-safety: `no_method_on` with no context is intercepted locally by `error_pages::rescued` (never proxies)
        return Err(Fallback::no_method_on("permit", ev_param));
    };

    let raw_event_type = ev_map.get("event_type").and_then(Param::text).unwrap_or("");
    let event_type = format!("docviewer_{raw_event_type}");

    let annotation_body = match ev_map.get("annotation_body") {
        Some(Param::Hash(ab)) => {
            let mut m = Map::new();
            for &k in ANNOTATION_BODY_KEYS {
                if let Some(v) = ab.get(k) {
                    if !matches!(v, Param::List(_) | Param::Hash(_)) {
                        m.insert(k.into(), param_scalar_json(v));
                    }
                }
            }
            Value::Object(m)
        }
        _ => Value::Null,
    };
    let annotation_id = ev_map
        .get("annotation_id")
        .filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)))
        .map(param_scalar_json)
        .unwrap_or(Value::Null);
    let context = ev_map
        .get("context")
        .filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)))
        .map(param_scalar_json)
        .unwrap_or(Value::Null);
    let related_annotation_id = ev_map
        .get("related_annotation_id")
        .filter(|v| !matches!(v, Param::List(_) | Param::Hash(_)))
        .map(param_scalar_json)
        .unwrap_or(Value::Null);

    // `AnonymousOrModerationEvent` validations:
    // 1. `submission_id` absence unless `SUBMISSION_ID_REQUIRED_EVENT_TYPES.include?(event_type)`
    // 2. `event_type` inclusion in `EVENT_TYPES`
    // 3. `payload_annotation_body_present` (since `event_type` always starts with `"docviewer_"`)
    let mut errors = Map::new();
    let valid_type = DOCVIEWER_EVENT_TYPES.contains(&event_type.as_str());
    if !valid_type {
        errors.insert(
            "submission_id".into(),
            json!([{ "attribute": "submission_id", "message": "must be blank", "type": "present" }]),
        );
        errors.insert(
            "event_type".into(),
            json!([{ "attribute": "event_type", "message": "is not included in the list", "type": "inclusion" }]),
        );
    }
    if json_is_blank(&annotation_body) {
        errors.insert(
            "payload".into(),
            json!([{
                "attribute": "payload",
                "message": "annotation_body can't be blank",
                "type": "annotation_body can't be blank"
            }]),
        );
    }

    if !errors.is_empty() {
        if !wants_json {
            // write-safety: `UNKNOWN_FORMAT` is intercepted locally by `error_pages::rescued` (never proxies)
            return Err(Fallback::unknown_format_at(err_no_ctx()));
        }
        return Ok(json_status(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": Value::Object(errors) }),
            true,
        ));
    }

    let mut payload = Map::new();
    payload.insert("annotation_body".into(), annotation_body);
    payload.insert("annotation_id".into(), annotation_id);
    payload.insert("context".into(), context);
    payload.insert("related_annotation_id".into(), related_annotation_id);
    let payload_val = Value::Object(payload);

    let payload_str = serde_json::to_string(&payload_val).unwrap_or_else(|_| "{}".into());
    let event_id = sdb::docviewer_insert_audit_event(
        pool,
        sub.assignment_id,
        user_id,
        sub.id,
        canvadoc_id,
        &event_type,
        &payload_str,
        now,
    )
    .await
    .map_err(canvas_db::Error::from)
    .map_err(Fallback::after_write)?;

    if !wants_json {
        // write-safety: `UNKNOWN_FORMAT` is intercepted locally by `error_pages::rescued` (never proxies)
        return Err(Fallback::unknown_format_at(err_no_ctx()));
    }

    let ts = api::json::time(now.and_utc());
    let mut ev = Map::new();
    ev.insert("id".into(), json!(event_id));
    ev.insert("assignment_id".into(), json!(sub.assignment_id));
    ev.insert("user_id".into(), json!(user_id));
    ev.insert("submission_id".into(), json!(sub.id));
    ev.insert("canvadoc_id".into(), json!(canvadoc_id));
    ev.insert("event_type".into(), json!(event_type));
    ev.insert("payload".into(), payload_val);
    ev.insert("created_at".into(), json!(ts));
    ev.insert("updated_at".into(), json!(ts));
    ev.insert("context_external_tool_id".into(), Value::Null);
    ev.insert("quiz_id".into(), Value::Null);

    Ok(json_status(
        StatusCode::OK,
        json!({ "anonymous_or_moderation_event": Value::Object(ev) }),
        true,
    ))
}
