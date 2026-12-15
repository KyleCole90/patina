//! Lti::SubmissionsApiController and Lti::SubscriptionsApiController.
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::id::{GlobalId, IDS_PER_SHARD};
use canvas_db::{files_store as files, lti_rows as db};
use serde_json::{Value, json};

use super::super::{Outcome, crypto, data_services, ims_services as ims, originality_reports};
use super::param;
use crate::AppState;
use crate::api::{self, ApiError, Fallback, raised};
use crate::file_store::{LocalStore, send_local_file};
use ims::ServiceCall;

type Params = Vec<(String, String)>;

pub async fn lti2_service(State(app): State<AppState>, Path(p): Path<Params>, req: Request) -> Response {
    let start_key = req.headers().get("StartKey").and_then(|v| v.to_str().ok()).map(str::to_string);
    ims::serve_lti_service(app, req, move |call| async move {
        let mut res = if let Some(id) = param(&p, "submission_id") {
            submission(&call, &id, None, param(&p, "action").is_some()).await?
        } else {
            let auth = match ims::validate_lti2_bearer(&call, &["vnd.Canvas.webhooksSubscription"]).await? {
                Ok(auth) => auth,
                Err(res) => return Ok(ims::with_no_store(res)),
            };
            let id = param(&p, "id");
            data_services::lti2(&call, auth.tool_proxy.as_ref(), id.as_deref(), start_key.as_deref()).await?
        };
        // Only authentication failures run the cache buster. Errors from
        // the action itself keep Rack's default no-cache.
        if res.status().is_success() {
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("max-age=0, private, must-revalidate"));
        } else if !res.headers().contains_key(header::CACHE_CONTROL) {
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        Ok(res)
    }).await
}

fn unauthorized(call: &ServiceCall) -> Response {
    call.json(StatusCode::UNAUTHORIZED, json!({"error": "unauthorized"}))
}

pub async fn lti2_attachment(
    State(app): State<AppState>,
    Path((_, sub, file)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    ims::serve_lti_service(app, req, move |call| async move {
        // activate_tool_shard wraps the usual service checks.
        if call.bearer_token().and_then(|raw| crypto::validate_lti2_access_token(raw, &call.host, call.now()).ok()).is_none() {
            return Ok(unauthorized(&call));
        }
        submission(&call, &sub, Some(&file), false).await
    }).await
}

pub(in crate::routes::lti) async fn stored_file(call: &ServiceCall, att: &files::AttachmentRow) -> Outcome {
    if let Some(uuid) = &att.instfs_uuid {
        let ttl = crate::file_store::url_ttl(&call.pool, att).await?;
        let url = crate::routes::files::instfs_url(
            call.app.test_mode, att, uuid, crate::routes::files::InstFsRequest::File { download: true },
            call.now_naive().and_utc().timestamp(), ttl, &call.origin, Some(&call.host_with_port),
            Some(&call.full_url), None, None,
        )?;
        return Ok(crate::redirect::found(&url));
    }
    let store = LocalStore::from_env(call.app.test_mode)?;
    send_local_file(&call.pool, &store, att, false, call.now_naive()).await
}

fn local_id(raw: &str, shard: i64) -> Option<i64> {
    let gid = GlobalId(api::find::where_id(raw)?);
    Some(if gid.shard() == shard { gid.local() } else { gid.0 })
}

async fn submission(call: &ServiceCall, raw: &str, file: Option<&str>, history: bool) -> Outcome {
    let auth = match ims::validate_lti2_bearer(call, &["vnd.Canvas.submission"]).await? {
        Ok(auth) => auth,
        Err(res) => return Ok(if file.is_some() { res } else { ims::with_no_store(res) }),
    };
    let shard = call.default_shard().await?;
    let pool = &call.pool;
    let Some(id) = local_id(raw, shard) else { return Ok(call.error(ApiError::NotFound)) };
    let Some(sub) = db::find_active_submission(pool, id).await? else { return Ok(call.error(ApiError::NotFound)) };
    let Some(proxy) = auth.tool_proxy else { return Err(Fallback::nil_method("active_in_context?")) };
    // PermissionChecker uses the submission's assignment, even if the path names another assignment.
    let Some(assignment) = db::find_assignment_by_id(pool, sub.assignment_id).await? else {
        return Ok(unauthorized(call));
    };
    if !originality_reports::tool_proxy_associated_with_assignment(pool, &proxy, &assignment).await?
        || !ims::parse_raw_data(&proxy.raw_data)?["enabled_capability"].as_array().is_some_and(|caps|
            caps.iter().any(|c| c == "Canvas.placements.similarityDetection")) {
        return Ok(unauthorized(call));
    }

    let current = attempt(&sub)?;
    let mut versions = if history || file.is_some() { submission_history(call, id).await? } else { vec![] };
    if let Some(raw_file) = file {
        let Some(fid) = local_id(raw_file, shard) else { return Ok(call.error(ApiError::NotFound)) };
        let Some(att) = files::attachment_by_id(pool, fid).await? else { return Ok(call.error(ApiError::NotFound)) };
        versions.push(current);
        if !versions.iter().any(|v| attachment_ids(v, shard).contains(&fid)) {
            return Ok(unauthorized(call));
        }
        return stored_file(call, &att).await;
    }
    if versions.is_empty() { versions.push(current); }
    let Some(course) = db::find_course(pool, assignment.context_id).await? else {
        return Err(Fallback::nil_method("global_id"));
    };
    let Some(user) = canvas_db::lti_ags::nrps_users(pool, &[sub.user_id]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    let existing = db::find_past_lti_id(pool, user.id, "Course", course.id).await?.or(user.lti_context_id);
    let global = |id| shard * IDS_PER_SHARD + id;
    let opaque = |kind: &str, id| crypto::hmac_sha1_hex(&format!("{kind}_{}", global(id)), call.app.encryption_keys.current());
    let uid = existing.clone().unwrap_or_else(|| opaque("user", user.id));
    let cid = course.lti_context_id.clone().unwrap_or_else(|| opaque("course", course.id));
    let mut records = Vec::new();
    for v in versions {
        let ids = attachment_ids(&v, shard);
        let attachments = files::attachments_by_ids(pool, &ids).await?;
        let failed = files::failed_upload_attachment_ids(pool, &ids).await?;
        let mut record = json!({
            "id": sub.id, "body": v["body"], "url": v["url"], "submitted_at": v["submitted_at"],
            "assignment_id": sub.assignment_id, "user_id": uid, "submission_type": v["submission_type"],
            "workflow_state": v["workflow_state"], "attempt": v["attempt"]
        });
        let ts = &v["turnitin_data"]["eula_agreement_timestamp"];
        if !matches!(ts, Value::Null | Value::Bool(false)) && !ts.as_str().is_some_and(|s| s.trim().is_empty()) {
            record["eula_agreement_timestamp"] = ts.clone();
        }
        record["attachments"] = Value::Array(attachments.into_iter().map(|a| {
            let url = format!("{}://{}/api/lti/assignments/{}/submissions/{}/attachment/{}",
                call.scheme, crate::routes::files::default_canvas_host(), global(sub.assignment_id), global(id), global(a.id));
            json!({"id": a.id, "display_name": a.display_name, "filename": a.filename, "size": a.size,
                "created_at": a.created_at.map(|t| api::json::time(t.and_utc())),
                "updated_at": a.updated_at.map(|t| api::json::time(t.and_utc())),
                "upload_status": if failed.contains(&a.id) { "failed" } else { "success" }, "url": url})
        }).collect());
        record["course_id"] = json!(global(course.id));
        record["lti_course_id"] = json!(cid);
        records.push(record);
    }
    if existing.is_none() {
        db::set_user_lti_context_id(pool, user.id, &uid, call.now_naive()).await.map_err(Fallback::after_write)?;
    }
    if course.lti_context_id.is_none() {
        db::set_course_lti_context_id(pool, course.id, &cid, call.now_naive()).await.map_err(Fallback::after_write)?;
    }
    Ok(call.json(StatusCode::OK, if history { Value::Array(records) } else { records.remove(0) }))
}

fn attempt(sub: &db::SubmissionLookupRow) -> Result<Value, Fallback> {
    let turnitin = sub.turnitin_data.as_deref().map(raised::yaml).transpose()?;
    Ok(json!({"body": sub.body, "url": sub.url, "submission_type": sub.submission_type,
        "submitted_at": sub.submitted_at.map(|t| api::json::time(t.and_utc())), "workflow_state": sub.workflow_state,
        "attempt": sub.attempt, "attachment_ids": sub.attachment_ids, "attachment_id": sub.attachment_id,
        "turnitin_data": turnitin.as_ref().map(raised::yaml_json_utc).transpose()?}))
}

pub(in crate::routes::lti) fn attachment_ids(v: &Value, shard: i64) -> Vec<i64> {
    let mut ids: Vec<_> = v["attachment_ids"].as_str().unwrap_or_default().split(',')
        .filter_map(|s| local_id(s, shard)).collect();
    if let Some(id) = v["attachment_id"].as_i64() {
        if let Some(local) = local_id(&id.to_string(), shard) { ids.push(local); }
    }
    ids
}

/// Submission#submission_history keeps the newest version in each submitted second.
async fn submission_history(call: &ServiceCall, id: i64) -> Result<Vec<Value>, Fallback> {
    let mut seen = std::collections::BTreeMap::new();
    let mut last = None;
    for yaml in db::submission_versions_yaml(&call.pool, id).await? {
        use canvas_core::yaml::Value as Y;
        let source = raised::yaml(&yaml)?;
        let mut v = raised::yaml_json_utc(&source)?;
        if let Y::Hash(fields) | Y::HashWithIndifferentAccess(fields) = &source {
            v["submitted_at"] = json!(originality_reports::version_submitted_at(fields).map(|t| api::json::time(t.and_utc())));
        }
        if let Some(ts) = v["submitted_at"].as_str() {
            seen.insert(ts.to_owned(), v);
        } else {
            last = Some(v);
        }
    }
    Ok(if seen.is_empty() { last.into_iter().collect() } else { seen.into_values().collect() })
}
