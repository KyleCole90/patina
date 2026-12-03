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
use crate::api::{ApiError, Call, Fallback};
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
        req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()),
    )
}

fn with_flash(call: &Call, headers: &HeaderMap, mut res: Response, key_name: &str, msg: &str) -> Response {
    if let Some(key) = call.ctx.app.cookie_key.as_ref() {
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
                } else {
                    // Legacy Turnitin signed MD5 URL (requires decrypted turnitin_crypted_secret -> Rails)
                    return Err(Fallback("submissions#turnitin_report legacy signed url"));
                }
            } else {
                None
            }
        }
    };

    if let Some(target_url) = url {
        if !target_url.starts_with('/') {
            // External redirect logs via `Lti::LogService`
            return Err(Fallback("plagiarism_report external Lti::LogService"));
        }
        return Ok(crate::redirect::found(&target_url));
    }

    let loc = default_redirect_url(&call.origin, ctx.course.id, asg.id, &lookup, sub.user_id);
    let res = crate::redirect::found(&loc);
    Ok(with_flash(&call, &headers, res, "error", "Couldn't find a report for that submission item"))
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
