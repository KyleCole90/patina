//! Signed DocViewer redirects and submission annotation sessions.

use crate::routes::{
    speedgrader::common,
    submissions::{SubPerm, canvadoc_links},
};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::media_services_rows as db;
use canvas_db::{canvadoc_rows as docs, speedgrader_rows as sg};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;
use serde_json::{Map, Value};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub(super) async fn show(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, show_action).await
}

fn plain(status: StatusCode, body: &'static str) -> Response {
    use axum::response::IntoResponse;
    let mut res = (status, body).into_response();
    res.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    res
}

async fn show_action(call: Call) -> Result<Response, Fallback> {
    // `params[:hmac] && params[:blob]`
    let unauthorized = || Ok(plain(StatusCode::UNAUTHORIZED, "unauthorized"));
    let to_opt_str = |p: Option<&Param>| -> Option<Result<String, ()>> {
        match p {
            None | Some(Param::Null) => None,
            Some(Param::Str(s)) => Some(Ok(s.clone())),
            Some(Param::Num(n)) => Some(Ok(n.clone())),
            Some(Param::Bool(b)) => Some(Ok(if *b { "true" } else { "false" }.into())),
            Some(_) => Some(Err(())),
        }
    };
    let (Some(hmac_r), Some(blob_r)) = (
        to_opt_str(call.params.value("hmac")),
        to_opt_str(call.params.value("blob")),
    ) else {
        return Ok(plain(StatusCode::BAD_REQUEST, "Missing HMAC and blob"));
    };
    let (Ok(hmac), Ok(blob)) = (hmac_r, blob_r) else {
        return unauthorized();
    };
    // `extract_blob`: a `HmacHelper::Error` is captured at :info (no
    // ErrorReport) and answers 401
    let keys = &call.ctx.app.encryption_keys;
    if !keys
        .iter()
        .any(|k| crate::routes::lti::crypto::hmac_sha1_hex(&blob, k) == hmac)
    {
        return unauthorized();
    }
    let parsed = match serde_json::from_str::<serde_json::Value>(&blob) {
        Ok(serde_json::Value::Object(map)) => map,
        Ok(Value::String(_)) => return unauthorized(),
        Ok(Value::Array(_) | Value::Number(_)) => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of String into Integer".into(),
            ));
        }
        Ok(v) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!(
                    "undefined method '[]' for {}",
                    if v.is_null() {
                        "nil".into()
                    } else {
                        v.to_string()
                    }
                ),
            ));
        }
        Err(_) => return unauthorized(),
    };
    let pool = call.ctx.app.db.default_pool();
    let me = match &call.ctx.login {
        Some(l) => Some(crate::routes::speedgrader::common::global_id(pool, l.user.id).await?),
        None => None,
    };
    // `blob["user_id"] != @current_user.try(:global_id)`, `blob["type"] != "canvadoc"`
    let user_ok = match (parsed.get("user_id"), me) {
        (None | Some(serde_json::Value::Null), None) => true,
        (Some(serde_json::Value::Number(n)), Some(me)) => {
            n.as_i64() == Some(me) || n.as_f64() == Some(me as f64)
        }
        _ => false,
    };
    if !user_ok || parsed.get("type") != Some(&json!("canvadoc")) {
        return unauthorized();
    }
    // `Attachment.find(blob["attachment_id"])`
    let id = match parsed.get("attachment_id") {
        Some(serde_json::Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(serde_json::Value::String(s)) => ruby_to_i(s)
            .map(i64::from)
            .filter(|&v| v > 0 || s.trim_start().starts_with('0')),
        _ => None,
    };
    let Some(id) = id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(att) = canvas_db::files_store::attachment_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(config) = enabled(&call, id).await? else {
        return Ok(plain(StatusCode::NOT_FOUND, "Not found"));
    };
    viewer(&call, &att, &parsed, config).await
}

pub(super) async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, action).await
}

fn param(call: &Call, name: &str) -> Option<String> {
    match call.params.value(name) {
        Some(Param::Str(s)) if !s.is_empty() => Some(s.clone()),
        Some(Param::Num(n)) if !n.is_empty() => Some(n.clone()),
        Some(Param::Bool(b)) => Some(if *b { "true" } else { "false" }.into()),
        _ => None,
    }
}

/// Ruby `String#to_i`: optional leading sign + decimal digits, else 0.
fn ruby_to_i(s: &str) -> Option<i32> {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let end = rest.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        return Some(0);
    }
    let abs = rest[..end].parse::<i64>().ok()?;
    let val = if neg { -abs } else { abs };
    i32::try_from(val).ok()
}

fn missing_param(call: &Call, name: &str) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({ "errors": [{ "message": format!("{name} is missing") }] }),
    ))
}

async fn action(call: Call) -> Result<Response, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let me = login.user.id;
    // `params.require([:submission_attempt, :submission_id])`
    let Some(attempt) = param(&call, "submission_attempt") else {
        return Ok(missing_param(&call, "submission_attempt"));
    };
    let Some(raw_id) = param(&call, "submission_id") else {
        return Ok(missing_param(&call, "submission_id"));
    };
    let Ok(id) = raw_id.parse::<i64>() else {
        return Ok(super::unauthorized(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(sub) = db::annotation_submission(pool, id).await? else {
        return Ok(super::unauthorized(&call));
    };
    let rights = access(&call, &sub, me).await?;
    let Some(attachment_id) = sub.annotatable_attachment_id.filter(|_| rights.read) else {
        return Ok(super::unauthorized(&call));
    };
    let configured = enabled(&call, attachment_id).await?.is_some();
    let usage = configured && metrics(&call, me).await?;
    let anonymous = docs::anonymous_instructor_annotations(pool, sub.assignment_id).await?;
    let gid = common::global_id(pool, me).await?;
    let draft = attempt == "draft";
    if draft {
        // `attempts_left == 0`
        if let Some(allowed) = sub.allowed_attempts.filter(|a| *a >= 0) {
            let left =
                (allowed + sub.extra_attempts.unwrap_or(0) - sub.attempt.unwrap_or(0)).max(0);
            if left == 0 {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "There are no more attempts available for this submission" }),
                )));
            }
        }
    }
    let launch_id = if draft {
        match db::annotation_context_launch_id(pool, sub.id, Some(attachment_id), None).await? {
            Some(l) => Some(l),
            None => {
                let root = sub
                    .root_account_id
                    .unwrap_or(call.ctx.domain_root_account.id);
                let mut b = [0u8; 20];
                getrandom::fill(&mut b).expect("OS randomness");
                let launch: String = b.iter().map(|x| format!("{x:02x}")).collect();
                db::insert_draft_annotation_context(
                    pool,
                    sub.id,
                    attachment_id,
                    root,
                    &launch,
                    call.ctx.clock.now_naive(),
                )
                .await
                .map_err(Fallback::after_write)?;
                Some(launch)
            }
        }
    } else {
        // `submission_attempt.to_i`
        match ruby_to_i(&attempt) {
            Some(n) => db::annotation_context_launch_id(pool, sub.id, None, Some(n)).await?,
            None => None,
        }
    };
    let Some(launch_id) = launch_id else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "No annotations associated with that submission_attempt" }),
        )));
    };
    let annotate =
        sub.user_id == me || (!draft && (rights.peer || rights.observer || rights.grader));
    if !annotate && !rights.observer {
        return Ok(super::unauthorized(&call));
    }
    let url = configured.then(|| {
        let options = json!({
            "annotation_context": launch_id,
            "anonymous_instructor_annotations": anonymous,
            "enable_annotations": annotate,
            "enrollment_type": rights.role,
            "submission_id": sub.id,
            "disable_annotation_notifications": true,
            "send_usage_metrics": usage,
        });
        canvas_serializers::attachment::canvadoc_session_url(
            options.as_object().unwrap().clone(),
            Some(gid),
            attachment_id,
            call.ctx.app.encryption_keys.current(),
            None,
        )
    });
    Ok(call.json(json!({
        "annotation_context_launch_id": launch_id,
        "canvadocs_session_url": url,
    })))
}

struct Access {
    read: bool,
    observer: bool,
    peer: bool,
    grader: bool,
    read_grade: bool,
    role: Option<String>,
}

async fn access(call: &Call, sub: &db::AnnotationSubmission, me: i64) -> Result<Access, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(me), UserId(sub.user_id)],
        courses: vec![CourseId(sub.course_id)],
        ..Default::default()
    };
    let cw = CourseworkScope {
        assignments: vec![sub.assignment_id],
        submissions: vec![sub.id],
        ..Default::default()
    };
    let mut perm = SubPerm::load(call, &scope, &cw, None).await?;
    let assignment = sg::assignment_by_id(pool, sub.assignment_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let graders = if assignment.moderated_grading {
        sg::moderation_graders_for_assignment(pool, assignment.id).await?
    } else {
        Vec::new()
    };
    let enrollment = docs::first_enrollment_type(pool, sub.course_id, me).await?;
    let user = Some(UserId(me));
    perm.ask(|p| {
        let s = p.facts.coursework.submissions.get(&sub.id)?;
        let grader = p.grants(s, user, "grade")
            || (assignment.moderated_grading
                && common::can_be_moderated_grader(p, &assignment, me, &graders));
        let role = enrollment
            .as_deref()
            .map(|name| match name {
                "StudentViewEnrollment" | "ObserverEnrollment" => "student".into(),
                _ => name.trim_end_matches("Enrollment").to_ascii_lowercase(),
            })
            .or_else(|| grader.then(|| "admin".into()));
        Some(Access {
            read: p.grants(s, user, "read"),
            observer: p.submission_active_observer(s, user),
            peer: p.submission_peer_reviewer(s, user),
            grader,
            role,
            read_grade: p.submission_user_can_read_grade(s, user, false),
        })
    })
    .await?
    .ok_or(Fallback::NOT_FOUND)
}

async fn enabled(call: &Call, id: i64) -> Result<Option<canvas_core::yaml::Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(settings) = docs::canvadocs_settings(pool).await? else {
        return Ok(None);
    };
    let Some(att) = docs::canvadoc_attachments(pool, &[id]).await?.pop() else {
        return Ok(None);
    };
    let mut perm = super::FilePerm::load(call, Default::default()).await?;
    let root = AccountId(call.ctx.domain_root_account.id);
    let iwork = perm
        .ask(|p| p.feature_enabled(root, "docviewer_enable_iwork_files"))
        .await?;
    if !canvadoc_links::canvadocable(&att, iwork) {
        return Ok(None);
    }
    Ok(Some(api::raised::yaml(
        settings.as_deref().unwrap_or("{}"),
    )?))
}

async fn metrics(call: &Call, me: i64) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let account = canvas_db::users::first_login_account(pool, me)
        .await?
        .unwrap_or(call.ctx.domain_root_account.id);
    let mut perm = super::FilePerm::load(call, Default::default()).await?;
    perm.ask(|p| p.feature_enabled(AccountId(account), "send_usage_metrics"))
        .await
}

struct Client {
    url: String,
    authorization: String,
}

impl Client {
    async fn post(&self, call: &Call, endpoint: &str, data: Value) -> Result<Value, Response> {
        let url = format!("{}/{endpoint}", self.url);
        let headers = [
            ("Authorization", self.authorization.as_str()),
            ("Content-Type", "application/json"),
        ];
        let body = data.to_string();
        let result = crate::canvas_http::timeout_protection(
            call.ctx.app.db.default_pool(),
            "canvadocs",
            call.ctx.app.test_mode,
            call.ctx.clock.clone(),
            crate::canvas_http::post_with_headers(&url, &headers, body.as_bytes()),
        )
        .await;
        let unavailable = || {
            plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "Service is currently unavailable. Try again later.",
            )
        };
        let Ok(Some(Ok(response))) = result else {
            return Err(unavailable());
        };
        match response.status {
            200..=209 => serde_json::from_slice(&response.body).map_err(|_| unavailable()),
            400 => Err(plain(StatusCode::BAD_REQUEST, "Canvadocs Bad Request")),
            500 | 502..=504 => Err(unavailable()),
            _ => Err(plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "Unknown Canvadocs Error",
            )),
        }
    }
}

async fn viewer(
    call: &Call,
    att: &canvas_db::files_store::AttachmentRow,
    blob: &Map<String, Value>,
    config: canvas_core::yaml::Value,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let client = client_for(&config);
    let mut perm = super::FilePerm::load(call, Default::default()).await?;
    let site = AccountId(crate::site_admin::id(&call.ctx).await?);
    let launch = perm
        .ask(|p| p.feature_enabled(site, "enhanced_docviewer_url_security"))
        .await?;
    let root = AccountId(call.ctx.domain_root_account.id);
    let office = perm
        .facts
        .accounts
        .get(&root)
        .is_some_and(|a| a.settings.truthy("canvadocs_prefer_office_online"));
    let plugins = if office {
        json!(["office_365", "pdfjs", "box_view"])
    } else {
        json!(["pdfjs", "box_view"])
    };
    let url = super::public_download_url(call, &mut perm, att, None).await?;
    let locale = api::locale::settled_locale(call, None)
        .await?
        .unwrap_or_else(|| "en".into());
    let mut opts = json!({"preferred_plugins":plugins,"use_cloudfront":true,"url":url,"locale":locale,"is_launch_token":launch});
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if let Some(uid) = me {
        opts["send_usage_metrics"] = json!(metrics(call, uid).await?);
    }
    let sub_id = blob.get("submission_id").and_then(Value::as_i64);
    if let Some(id) = sub_id {
        let Some(sub) = db::annotation_submission(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let Some(uid) = me else {
            return Ok(plain(StatusCode::UNAUTHORIZED, "unauthorized"));
        };
        let rights = access(call, &sub, uid).await?;
        let a = sg::assignment_by_id(pool, sub.assignment_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let gid = common::global_id(pool, uid).await?.to_string();
        let user = canvas_db::users::profile(pool, uid)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        opts["user_id"] = json!(gid);
        opts["user_name"] = json!(user.short_name().replace(',', ""));
        opts["user_role"] = json!(rights.role);
        if uid == sub.user_id && sub.anonymous_id.is_some() {
            opts["user_anonymous_id"] = json!(sub.anonymous_id);
        }
        if !rights.read_grade || a.moderated_grading || a.anonymous_grading {
            opts["restrict_annotations_to_user_filter"] = json!(true);
            opts["user_filter"] = json!([{"id":gid,"role":rights.role}]);
        } else if sub.submission_type.as_deref() == Some("student_annotation") {
            opts["restrict_annotations_to_user_filter"] = json!(false);
            opts["user_filter"] = json!([]);
        }
        if blob.get("enable_annotations") == Some(&json!(true)) {
            let role = blob
                .get("enrollment_type")
                .and_then(Value::as_str)
                .or(rights.role.as_deref());
            if role.is_none_or(str::is_empty) {
                return Ok(plain(StatusCode::UNAUTHORIZED, "unauthorized"));
            }
            let draft = db::annotation_context_launch_id(pool, id, Some(att.id), None).await?;
            let is_draft = draft.is_some()
                && draft.as_deref() == blob.get("annotation_context").and_then(Value::as_str);
            opts["permissions"] = json!(if is_draft && sub.user_id == uid {
                "readwrite"
            } else if !is_draft && rights.grader {
                "readwritemanage"
            } else {
                "read"
            });
            opts["disable_annotation_notifications"] =
                json!(blob.get("disable_annotation_notifications") == Some(&json!(true)));
            opts["enrollment_type"] = json!(role);
            opts["canvas_base_url"] = json!(super::default_canvas_host());
            opts["submission_user_ids"] = json!([sub.user_id.to_string()]);
            opts["course_id"] = json!(sub.course_id.to_string());
            opts["assignment_id"] = json!(sub.assignment_id.to_string());
            opts["submission_id"] = json!(id.to_string());
            opts["post_manually"] =
                json!(sg::assignment_post_manually(pool, sub.course_id, sub.assignment_id).await?);
            opts["posted_at"] = json!(
                sub.posted_at
                    .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
            );
            opts["assignment_name"] = json!(a.title);
            if blob.get("anonymous_instructor_annotations") == Some(&json!(true)) {
                opts["anonymous_instructor_annotations"] = json!(true);
            }
            opts["annotation_context"] = json!("default");
        }
    }
    if let Some(context) = blob.get("annotation_context").filter(|v| !v.is_null()) {
        opts["annotation_context"] = context.clone();
    }
    let mut doc = match docs::document(pool, att.id).await? {
        Some(doc) => doc,
        None => docs::create_document(pool, att.id, now)
            .await
            .map_err(Fallback::after_write)?,
    };
    if doc.document_id.is_none() {
        let mut upload = json!({"url":url,"preferred_plugins":plugins});
        if config
            .get("annotations_supported")
            .is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"))
        {
            upload["annotatable"] = Value::Null;
        }
        let response = match client.post(call, "documents", upload).await {
            Ok(response) => response,
            Err(res) => return Ok(res),
        };
        let Some(id) = response["id"].as_str() else {
            return Ok(plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "Unknown Canvadocs Error",
            ));
        };
        docs::save_document(pool, doc.id, id, response["status"].as_str(), now)
            .await
            .map_err(Fallback::after_write)?;
        docs::processing(pool, att.id, now)
            .await
            .map_err(Fallback::after_write)?;
        if let (Some(kind), Some(id)) = (att.context_type.as_deref(), att.context_id) {
            canvas_db::files_store::touch_context(pool, kind, id, now)
                .await.map_err(Fallback::after_write)?;
        }
        doc.document_id = Some(id.into());
    }
    if let Some(sub) = sub_id {
        docs::link_submission(pool, doc.id, sub)
            .await
            .map_err(Fallback::after_write)?;
    }
    opts["document_id"] = json!(doc.document_id);
    let session = match client.post(call, "sessions", opts).await {
        Ok(data) => data,
        Err(res) => return Ok(res),
    };
    if me == att.user_id || att.context_type.as_deref() == Some("User") && att.context_id == me {
        docs::viewed(pool, att.id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let id = session["id"].as_str().unwrap_or_default();
    Ok(crate::redirect::found(&format!(
        "{}/sessions/{id}/view?theme=dark",
        client.url
    )))
}


fn client_for(config: &canvas_core::yaml::Value) -> Client {
    Client {
        url: config
            .get("base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("https://view-api.box.com/1")
            .into(),
        authorization: format!(
            "Token {}",
            config
                .get("api_key")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
        ),
    }
}

/// AbstractAssignment#start_canvadocs_render runs after saving a changed
/// annotatable_attachment_id. Failed conversions are retried by Attachment.
pub(crate) async fn render_annotation(call: &Call, id: i64) -> Result<(), Fallback> {
    use canvas_jobs::{queue, ruby::{self, PerformableMethod, RubyJob, RubyValue, Sender}};
    let pool = call.ctx.app.db.default_pool();
    let Some(config) = enabled(call, id).await? else { return Ok(()) };
    let now = call.ctx.clock.now_naive();
    let doc = match docs::document(pool, id).await? {
        Some(d) if d.document_id.is_some() && d.process_state.as_deref() != Some("error") => return Ok(()),
        Some(d) => d,
        None => docs::create_document(pool, id, now).await?,
    };
    let att = canvas_db::files_store::attachment_by_id(pool, id).await?.ok_or(Fallback::AFTER_WRITE)?;
    if doc.document_id.is_none() {
        let mut perm = super::FilePerm::load(call, Default::default()).await?;
        let url = super::public_download_url(call, &mut perm, &att, None).await?;
        let annotations = config.get("annotations_supported").is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"));
        let mut data = json!({"url":url, "preferred_plugins":["pdfjs"]});
        if annotations {
            data["annotatable"] = json!(true);
        }
        let response = client_for(&config).post(call, "documents", data).await.unwrap_or(Value::Null);
        let Some(remote) = response["id"].as_str() else {
            docs::upload_failed(pool, id, now).await?;
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Attachment", id, "submit_to_canvadocs")
                    .sender(Sender::SelfObject)
                    .arg(RubyValue::Int(2))
                    .kwarg("preferred_plugins", RubyValue::Array(vec![RubyValue::Str("pdfjs".into())]))
                    .kwarg("wants_annotation", RubyValue::Bool(true)),
            );
            let opts = ruby::RubyOptions {
                priority: queue::priority::LOW,
                strand: queue::Strand::N("canvadocs_retries".into(), None),
                shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
                run_at: Some(now + chrono::Duration::minutes(5)),
                ..Default::default()
            };
            let mut conn = pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
            return Ok(());
        };
        docs::annotation_upload(pool, doc.id, remote, response["status"].as_str(), annotations, now).await?;
    }
    docs::processing(pool, id, now).await?;
    if let (Some(kind), Some(cid)) = (att.context_type.as_deref(), att.context_id) {
        canvas_db::files_store::touch_context(pool, kind, cid, now).await?;
    }
    Ok(())
}
