//! Plagiarism report & resubmit routes inherited from `SubmissionsBaseController`:
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/originality_report/{asset_string}`
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/turnitin/{asset_string}`
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/vericite/{asset_string}`
//! - `POST /courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/vericite/resubmit`
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/originality_report/{asset_string}`
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/turnitin/{asset_string}`
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/vericite/{asset_string}`
//! - `POST /courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/turnitin/resubmit`
//! - `POST /courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/vericite/resubmit`

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue as R};
use canvas_db::submissions_rows as sdb;
use canvas_db::turnitin_rows as tdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

use super::super::courses::{Outcome, accept_language, english, english_context, unauthorized};
use super::super::grading_content::serve_web;
use super::{SubPerm, resolve_course_or_section};
use crate::AppState;
use crate::api::{ApiError, Call};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReportType {
    OriginalityReport,
    Turnitin,
    VeriCite,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResubmitType {
    Turnitin,
    VeriCite,
}

#[derive(Clone)]
enum SubLookup {
    UserId(String),
    AnonymousId(String),
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    crate::routes::modules::wants_json(
        crate::api::format::negotiated_accept(req.headers()),
    )
}

fn with_flash(call: &Call, headers: &HeaderMap, mut res: Response, key_name: &str, msg: &str) -> Response {
    {
        let key = &call.ctx.app.cookie_key;
        let now = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers(key, headers, now);
        sess.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                (
                    "flashes",
                    marshal_hash(vec![(
                        key_name,
                        SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8),
                    )]),
                ),
            ]),
        );
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    }
    res
}

fn empty_status(status: StatusCode) -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = status;
    res
}

// ---------------------------------------------------------------------------
// Entry points: submissions
// ---------------------------------------------------------------------------

pub(super) async fn sub_originality_report(
    State(app): State<AppState>,
    Path((course_id, asg_id, sub_id, asset)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    serve_web(app, req, false, move |call| {
        plagiarism_report_action(
            call,
            course_id,
            asg_id,
            SubLookup::UserId(sub_id),
            asset,
            ReportType::OriginalityReport,
            lang,
            headers,
        )
    })
    .await
}

pub(super) async fn sub_turnitin_report(
    State(app): State<AppState>,
    Path((course_id, asg_id, sub_id, asset)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    serve_web(app, req, false, move |call| {
        plagiarism_report_action(
            call,
            course_id,
            asg_id,
            SubLookup::UserId(sub_id),
            asset,
            ReportType::Turnitin,
            lang,
            headers,
        )
    })
    .await
}

pub(super) async fn sub_vericite_report(
    State(app): State<AppState>,
    Path((course_id, asg_id, sub_id, asset)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    serve_web(app, req, false, move |call| {
        plagiarism_report_action(
            call,
            course_id,
            asg_id,
            SubLookup::UserId(sub_id),
            asset,
            ReportType::VeriCite,
            lang,
            headers,
        )
    })
    .await
}

pub(super) async fn sub_resubmit_vericite(
    State(app): State<AppState>,
    Path((course_id, asg_id, sub_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let headers = req.headers().clone();
    serve_web(app, req, true, move |call| {
        resubmit_action(
            call,
            course_id,
            asg_id,
            SubLookup::UserId(sub_id),
            ResubmitType::VeriCite,
            json,
            lang,
            headers,
        )
    })
    .await
}

// ---------------------------------------------------------------------------
// Entry points: anonymous_submissions
// ---------------------------------------------------------------------------

pub(super) async fn anon_originality_report(
    State(app): State<AppState>,
    Path((course_id, asg_id, anon_id, asset)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    serve_web(app, req, false, move |call| {
        plagiarism_report_action(
            call,
            course_id,
            asg_id,
            SubLookup::AnonymousId(anon_id),
            asset,
            ReportType::OriginalityReport,
            lang,
            headers,
        )
    })
    .await
}

pub(super) async fn anon_turnitin_report(
    State(app): State<AppState>,
    Path((course_id, asg_id, anon_id, asset)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    serve_web(app, req, false, move |call| {
        plagiarism_report_action(
            call,
            course_id,
            asg_id,
            SubLookup::AnonymousId(anon_id),
            asset,
            ReportType::Turnitin,
            lang,
            headers,
        )
    })
    .await
}

pub(super) async fn anon_vericite_report(
    State(app): State<AppState>,
    Path((course_id, asg_id, anon_id, asset)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    serve_web(app, req, false, move |call| {
        plagiarism_report_action(
            call,
            course_id,
            asg_id,
            SubLookup::AnonymousId(anon_id),
            asset,
            ReportType::VeriCite,
            lang,
            headers,
        )
    })
    .await
}

pub(super) async fn anon_resubmit_turnitin(
    State(app): State<AppState>,
    Path((course_id, asg_id, anon_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let headers = req.headers().clone();
    serve_web(app, req, true, move |call| {
        resubmit_action(
            call,
            course_id,
            asg_id,
            SubLookup::AnonymousId(anon_id),
            ResubmitType::Turnitin,
            json,
            lang,
            headers,
        )
    })
    .await
}

pub(super) async fn anon_resubmit_vericite(
    State(app): State<AppState>,
    Path((course_id, asg_id, anon_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let headers = req.headers().clone();
    serve_web(app, req, true, move |call| {
        resubmit_action(
            call,
            course_id,
            asg_id,
            SubLookup::AnonymousId(anon_id),
            ResubmitType::VeriCite,
            json,
            lang,
            headers,
        )
    })
    .await
}

// ---------------------------------------------------------------------------
// Core logic: plagiarism_report
// ---------------------------------------------------------------------------

fn hash_get<'a>(h: &'a [(R, R)], key: &R) -> Option<&'a R> {
    h.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn hash_str<'a>(h: &'a [(R, R)], key: &str) -> Option<&'a str> {
    hash_get(h, &R::Symbol(key.to_string()))
        .or_else(|| hash_get(h, &R::Str(key.to_string())))
        .and_then(|v| match v {
            R::Str(s) => Some(s.as_str()),
            _ => None,
        })
}

fn default_redirect_url(origin: &str, course_id: i64, asg_id: i64, lookup: &SubLookup, user_id: i64) -> String {
    match lookup {
        SubLookup::UserId(_) => {
            format!("{origin}/courses/{course_id}/assignments/{asg_id}/submissions/{user_id}")
        }
        SubLookup::AnonymousId(anon) => {
            format!("{origin}/courses/{course_id}/gradebook/speed_grader?anonymous_id={anon}&assignment_id={asg_id}")
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn plagiarism_report_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lookup: SubLookup,
    asset_string: String,
    rtype: ReportType,
    lang: Option<String>,
    headers: HeaderMap,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    english_context(&call, &ctx.course).await?;

    if !is_digits(&raw_asg) {
        return Ok(empty_status(StatusCode::BAD_REQUEST));
    }
    if let SubLookup::UserId(ref uid) = lookup {
        if !is_digits(uid) {
            return Ok(empty_status(StatusCode::BAD_REQUEST));
        }
    }
    let asg_id: i64 = raw_asg.parse().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let Some(asg) = sdb::find_assignment_action_meta(pool, ctx.course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let sub_opt = match &lookup {
        SubLookup::UserId(uid) => {
            let uid: i64 = uid.parse().unwrap();
            sdb::find_submission_basic(pool, asg.id, uid).await?
        }
        SubLookup::AnonymousId(anon) => {
            sdb::find_submission_by_anonymous_id(pool, asg.id, anon).await?
        }
    };
    let Some(sub) = sub_opt else {
        return Ok(empty_status(StatusCode::BAD_REQUEST));
    };

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let gscope = GroupScope {
        users: vec![UserId(viewer), UserId(sub.user_id)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw_scope = CourseworkScope {
        assignments: vec![asg.id],
        submissions: vec![sub.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw_scope, None).await?;
    let (can_read, can_grade, can_view_report) = perm
        .ask(|p| {
            let s = p.facts.coursework.submissions.get(&sub.id);
            let me = Some(UserId(viewer));
            let r = s.is_some_and(|s| p.grants(s, me, "read"));
            let g = s.is_some_and(|s| p.grants(s, me, "grade"));
            let v = s.is_some_and(|s| p.grants(s, me, "view_turnitin_report"));
            (r, g, v)
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let url: Option<String> = match rtype {
        ReportType::OriginalityReport => {
            if !can_view_report {
                None
            } else {
                let is_att = asset_string != format!("submission_{}", sub.id);
                let att_id = if is_att {
                    asset_string
                        .strip_prefix("attachment_")
                        .and_then(|s| s.parse::<i64>().ok())
                } else {
                    None
                };
                if is_att && att_id.is_none() {
                    None
                } else {
                    let reports = sdb::originality_reports_with_lti_link(pool, sub.id).await?;
                    let matching: Vec<_> = reports
                        .into_iter()
                        .filter(|r| r.attachment_id == att_id)
                        .collect();
                    let best = matching.into_iter().max_by(|a, b| {
                        let rank = |s: &str| match s {
                            "scored" => 3,
                            "error" => 2,
                            "pending" => 1,
                            _ => 0,
                        };
                        rank(&a.workflow_state)
                            .cmp(&rank(&b.workflow_state))
                            .then_with(|| a.updated_at.cmp(&b.updated_at))
                    });
                    match best {
                        Some(rep) => {
                            if let Some(rlid) = rep.lti_link_resource_link_id {
                                Some(format!(
                                    "/courses/{}/assignments/{}/resource_link_id/{rlid}?display=borderless",
                                    ctx.course.id, asg.id
                                ))
                            } else {
                                rep.originality_report_url
                            }
                        }
                        None => None,
                    }
                }
            }
        }
        ReportType::Turnitin | ReportType::VeriCite => {
            let tsub = tdb::submission(pool, sub.id).await?;
            let raw_yaml = tsub.as_ref().and_then(|s| s.turnitin_data.as_deref());
            let parsed_hash: Vec<(R, R)> = match raw_yaml.filter(|d| !d.trim().is_empty()) {
                Some(raw) => match yaml::decode(raw).map(R::from) {
                    Ok(R::Hash(h)) => h,
                    _ => vec![],
                },
                None => vec![],
            };
            let asset_entry = hash_get(&parsed_hash, &R::Str(asset_string.clone()))
                .and_then(|v| match v {
                    R::Hash(h) => Some(h),
                    _ => None,
                });
            if let Some(report_url) = asset_entry.and_then(|h| hash_str(h, "report_url")).filter(|u| !u.is_empty()) {
                let enc: String = form_urlencoded::byte_serialize(report_url.as_bytes()).collect();
                let prefer = if rtype == ReportType::Turnitin { "true" } else { "false" };
                Some(format!(
                    "{}/courses/{}/external_tools/retrieve?display=borderless&prefer_1_1={prefer}&url={enc}",
                    call.origin, ctx.course.id
                ))
            } else if let Some(h) = asset_entry {
                let has_score = hash_get(h, &R::Symbol("similarity_score".into()))
                    .or_else(|| hash_get(h, &R::Str("similarity_score".into())))
                    .is_some_and(|v| !matches!(v, R::Nil));
                if !has_score {
                    None
                } else if rtype == ReportType::VeriCite {
                    // Outbound VeriCite API call per Wave 16 Rule 6 (no test_mode branches)
                    if !can_grade && !can_view_report {
                        None
                    } else if let Some(oid) = hash_str(h, "object_id") {
                        fetch_vericite_report_url(
                            pool,
                            ctx.course.id,
                            asg.id,
                            sub.user_id,
                            viewer,
                            can_grade,
                            oid,
                        )
                        .await
                    } else {
                        None
                    }
                } else if let Some(oid) = hash_str(h, "object_id").filter(|s| !s.is_empty()) {
                    build_legacy_turnitin_url(
                        &call,
                        pool,
                        ctx.course.id,
                        ctx.course.account_id,
                        asg.id,
                        sub.user_id,
                        viewer,
                        can_grade,
                        oid,
                        call.ctx.clock.now_naive(),
                    )
                    .await
                } else {
                    None
                }
            } else {
                None
            }
        }
    };

    if let Some(target_url) = url {
        return Ok(crate::redirect::found(&target_url));
    }

    let loc = default_redirect_url(&call.origin, ctx.course.id, asg.id, &lookup, sub.user_id);
    let res = crate::redirect::found(&loc);
    Ok(with_flash(&call, &headers, res, "error", "Couldn't find a report for that submission item"))
}

pub(super) fn cgi_escape_tii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn build_legacy_turnitin_url(
    call: &Call,
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_account_id: i64,
    asg_id: i64,
    sub_user_id: i64,
    viewer_id: i64,
    is_instructor: bool,
    oid: &str,
    now: chrono::NaiveDateTime,
) -> Option<String> {
    let (aid, crypted, salt, settings) =
        sdb::turnitin_account_creds(pool, course_account_id).await.ok()??;
    let secret = canvas_core::security::decrypt_password(
        &crypted,
        &salt,
        "instructure_turnitin_secret_shared",
        &call.ctx.app.encryption_keys,
    )?;
    let host = settings
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|v| match R::from(v) {
            R::Hash(h) => hash_str(&h, "turnitin_host").map(str::to_string),
            _ => None,
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "api.turnitin.com".to_string());
    let course_email = format!("course_{course_id}@null.instructure.example.com");
    let course_name = sdb::course_name(pool, course_id)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "Course".to_string());
    let asg_title = canvas_db::speedgrader_rows::assignment_by_id(pool, asg_id)
        .await
        .ok()
        .flatten()
        .and_then(|a| a.title)
        .unwrap_or_else(|| "Assignment".to_string());
    let gmtime = {
        let s = now.format("%Y%m%d%H%M").to_string();
        s[..s.len().saturating_sub(1)].to_string()
    };
    let mut params: Vec<(&str, String)> = vec![("oid", oid.to_string())];
    if is_instructor {
        params.push(("utp", "2".into()));
    } else {
        params.push(("utp", "1".into()));
        params.push(("tem", course_email.clone()));
    }
    params.push(("gmtime", gmtime));
    params.push(("fid", "6".into()));
    params.push(("fcmd", "1".into()));
    params.push(("encrypt", "0".into()));
    params.push(("aid", aid));
    params.push(("src", "15".into()));
    params.push(("dis", "1".into()));
    if is_instructor {
        params.push(("uid", format!("course_{course_id}")));
        params.push(("uem", course_email));
        params.push(("ufn", course_name.to_string()));
        params.push(("uln", "Course".into()));
    } else {
        let _ = viewer_id;
        let u_name = canvas_db::submissions_rows::find_preview_users_by_ids(pool, &[sub_user_id])
            .await
            .ok()
            .and_then(|v| v.into_iter().next())
            .and_then(|u| u.name)
            .unwrap_or_default();
        let email = canvas_db::courses_rows::user_primary_email(pool, sub_user_id)
            .await
            .ok()
            .flatten()
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| format!("user_{sub_user_id}@null.instructure.example.com"));
        let mut parts = u_name.trim().splitn(2, char::is_whitespace);
        let ufn = parts.next().unwrap_or("").trim().to_string();
        let uln_raw = parts.next().unwrap_or("").trim();
        let uln = if uln_raw.is_empty() {
            "Student".to_string()
        } else {
            uln_raw.to_string()
        };
        params.push(("uid", format!("user_{sub_user_id}")));
        params.push(("uem", email));
        params.push(("ufn", ufn));
        params.push(("uln", uln));
    }
    params.push(("cid", format!("course_{course_id}")));
    params.push(("ctl", course_name.to_string()));
    params.push(("assign", format!("{asg_title} - {asg_id}")));
    params.push(("assignid", format!("assignment_{asg_id}")));

    let md5 = request_md5(&params, &secret);
    let mut q = String::new();
    for (k, v) in &params {
        q.push('&');
        q.push_str(k);
        q.push('=');
        q.push_str(&cgi_escape_tii(v));
    }
    q.push_str("&md5=");
    q.push_str(&md5);
    Some(format!("https://{host}/api.asp?{q}"))
}

pub(super) fn request_md5(params: &[(&str, String)], secret: &str) -> String {
    const MD5_KEYS: &[&str] = &[
        "aid", "assign", "assignid", "cid", "cpw", "ctl", "diagnostic", "dis", "dtdue", "dtstart",
        "dtpost", "encrypt", "fcmd", "fid", "gmtime", "newassign", "newupw", "oid", "pfn", "pln",
        "ptl", "ptype", "said", "tem", "uem", "ufn", "uid", "uln", "upw", "utp",
    ];
    let mut raw = String::new();
    for &k in MD5_KEYS {
        if let Some((_, v)) = params.iter().find(|(pk, _)| *pk == k) {
            raw.push_str(v);
        }
    }
    raw.push_str(secret);
    crate::file_store::md5_hex(raw.as_bytes())
}

/// Real outbound VeriCite API call (`GET https://{host}/lms/v1/reports/urls/{contextID}`),
/// matching `VeriCite::Client#sendRequest(:generate_report, ...)`.
async fn fetch_vericite_report_url(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg_id: i64,
    sub_user_id: i64,
    viewer_id: i64,
    is_instructor: bool,
    oid: &str,
) -> Option<String> {
    let (raw_settings, disabled) = canvas_db::settings::plugin_setting(pool, "vericite")
        .await
        .ok()
        .flatten()?;
    if disabled.unwrap_or(false) {
        return None;
    }
    let settings = canvas_policy::facts::Settings::parse(raw_settings.as_deref());
    let host = settings.get("host").and_then(|v| v.as_str()).filter(|s| !s.is_empty())?;
    let consumer = settings.get("account_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())?;
    let secret = settings.get("shared_secret").and_then(|v| v.as_str()).filter(|s| !s.is_empty())?;
    let role = if is_instructor { "Instructor" } else { "Learner" };
    let enc_oid: String = form_urlencoded::byte_serialize(oid.as_bytes()).collect();
    let url = format!(
        "https://{host}/lms/v1/reports/urls/{course_id}?assignmentIDFilter={asg_id}&tokenUser={viewer_id}&tokenUserRole={role}&userIDFilter={sub_user_id}&externalContentIDFilter={enc_oid}"
    );
    let resp = crate::canvas_http::get_with_headers(
        &url,
        &[
            ("consumer", consumer),
            ("consumerSecret", secret),
            ("Accept", "application/json"),
        ],
    )
    .await
    .ok()?;
    if !(200..300).contains(&resp.status) {
        return None;
    }
    let items: serde_json::Value = serde_json::from_slice(&resp.body).ok()?;
    for item in items.as_array()? {
        if item.get("externalContentID").and_then(|v| v.as_str()) == Some(oid) {
            if let Some(u) = item.get("url").and_then(|v| v.as_str()) {
                return Some(u.to_string());
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Core logic: resubmit_to_plagiarism
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn resubmit_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lookup: SubLookup,
    rtype: ResubmitType,
    wants_json: bool,
    lang: Option<String>,
    headers: HeaderMap,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    english_context(&call, &ctx.course).await?;

    if !is_digits(&raw_asg) {
        return Ok(empty_status(StatusCode::BAD_REQUEST));
    }
    let asg_id: i64 = raw_asg.parse().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let Some(asg) = sdb::find_assignment_action_meta(pool, ctx.course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let sub_opt = match &lookup {
        SubLookup::UserId(uid) => {
            if !is_digits(uid) {
                None
            } else {
                let uid: i64 = uid.parse().unwrap();
                sdb::find_submission_basic(pool, asg.id, uid).await?
            }
        }
        SubLookup::AnonymousId(anon) => {
            sdb::find_submission_by_anonymous_id(pool, asg.id, anon).await?
        }
    };
    let Some(sub) = sub_opt else {
        return Ok(empty_status(StatusCode::BAD_REQUEST));
    };

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    match rtype {
        ResubmitType::Turnitin => {
            super::turnitin_resubmit::resubmit(
                &call,
                ctx.course.id,
                ctx.course.account_id,
                asg.id,
                asg.turnitin_enabled.unwrap_or(false),
                sub.id,
            )
            .await?;
        }
        // write-safety-reset: the Turnitin arm's writes are its own
        ResubmitType::VeriCite => {
            super::turnitin_resubmit::resubmit_vericite(
                &call,
                ctx.course.id,
                asg.id,
                sub.id,
            )
            .await?;
        }
    }

    if wants_json {
        return Ok(empty_status(StatusCode::NO_CONTENT));
    }
    let msg = match rtype {
        ResubmitType::VeriCite => "Successfully resubmitted to VeriCite.",
        ResubmitType::Turnitin => "Successfully resubmitted to turnitin.",
    };
    let loc = default_redirect_url(&call.origin, ctx.course.id, asg.id, &lookup, sub.user_id);
    Ok(with_flash(&call, &headers, crate::redirect::found(&loc), "notice", msg))
}
