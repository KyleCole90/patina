//! `LtiApiController#grade_passback` (LTI 1.1 Outcomes, POX XML) and
//! `#legacy_grade_passback` (BLTI 0.0.4, form params):
//! `POST /api/lti/v1/tools/{tool_id}/grade_passback` and `/ext_grade_passback`.
//!
//! `verify_oauth`, then `BasicLTI::BasicOutcomes.process_request` /
//! `process_legacy_request`: decode the sourcedid, check the course, then
//! read, replace or delete the student's result. A failure or an
//! unsupported request writes the `Canvas::Errors.capture` report
//! (`check_outcome`) and names its id in the description.

mod pox;

use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::Value as Y;
use canvas_db::lti_grade_passback as lgp;
use canvas_db::lti_rows as db;
use canvas_db::submissions_grading as sg;

use super::Outcome;
use super::ims_services::{ServiceCall, serve_lti_service};
use super::lti_api::{lti_unauthorized, verify_tool_oauth};
use crate::AppState;
use crate::api::{ApiError, Fallback};
use crate::request_context::RequestContext;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Pox,
    Legacy,
}

pub async fn grade_passback(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let info = copy_parts(&parts);
    serve_lti_service(app, Request::from_parts(parts, body), move |call| action(call, info, tool_id, Kind::Pox)).await
}

pub async fn legacy_grade_passback(State(app): State<AppState>, Path(tool_id): Path<String>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let info = copy_parts(&parts);
    serve_lti_service(app, Request::from_parts(parts, body), move |call| action(call, info, tool_id, Kind::Legacy)).await
}

/// What the error report reads off the request.
fn copy_parts(p: &Parts) -> Parts {
    let mut r = axum::http::Request::new(());
    *r.method_mut() = p.method.clone();
    *r.uri_mut() = p.uri.clone();
    *r.version_mut() = p.version;
    *r.headers_mut() = p.headers.clone();
    if let Some(ci) = p.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>() {
        r.extensions_mut().insert(*ci);
    }
    if let Some(rc) = p.extensions.get::<RequestContext>() {
        r.extensions_mut().insert(rc.clone());
    }
    r.into_parts().0
}

/// `BasicLTI::BasicOutcomes::LtiResponse`'s state.
struct LtiResponse {
    code_major: &'static str,
    description: Option<String>,
    body: Option<String>,
    error_code: Option<&'static str>,
}

impl LtiResponse {
    fn report_failure(&mut self, code: &'static str, description: &str) {
        self.code_major = "failure";
        self.description = Some(description.to_string());
        self.error_code = Some(code);
    }

    fn failure(&self) -> bool {
        self.code_major == "failure"
    }
}

/// The decoded sourcedid's rows.
struct Found {
    asg: lgp::Assignment,
    user: i64,
    course_id: i64,
    root_account_id: i64,
}

/// What the request asks: the POX document's fields or the legacy params.
struct Asked<'a> {
    kind: Kind,
    pox: Option<pox::Pox<'a>>,
    sourcedid: Option<String>,
    operation_ref: Option<String>,
    message_ref: Option<String>,
}

impl Asked<'_> {
    fn css(&self, sel: &str) -> Option<String> {
        self.pox.as_ref().and_then(|p| p.content(&format!("imsx_POXBody > replaceResultRequest > {sel}")))
    }
}

async fn action(call: ServiceCall, parts: Parts, raw_tool_id: String, kind: Kind) -> Outcome {
    // `request.media_type`; the params parsers run before the action,
    // on `verify_oauth`'s first `params` read
    let ct = call.content_type.as_deref().unwrap_or("");
    let media = ct.split([';', ',']).next().unwrap_or("").trim().to_ascii_lowercase();
    if media.contains("multipart") {
        return Err(Fallback("grade_passback multipart body"));
    }
    if media.contains("json") && !call.raw_body.is_empty() && serde_json::from_slice::<serde_json::Value>(&call.raw_body).is_err() {
        return Err(Fallback("grade_passback malformed JSON params"));
    }

    // `verify_oauth`: `Lti::ToolFinder.find(params[:tool_id])`, any state
    let shard = call.default_shard().await?;
    let tid = call.local_id(&raw_tool_id, shard)?;
    let Some(tool) = db::find_external_tool(&call.pool, tid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Err(res) = verify_tool_oauth(&call, &tool, true)? {
        return Ok(res);
    }
    let rc = parts.extensions.get::<RequestContext>().cloned();
    if let Some(rc) = &rc {
        // `o=`/`n=` come before the action's own meta headers
        rc.store_request_meta(parts.method.as_str(), parts.uri.path());
    }

    let req = match kind {
        Kind::Pox => {
            if media != "application/xml" {
                return Ok(lti_error(&call, StatusCode::UNSUPPORTED_MEDIA_TYPE, "Content-Type must be 'application/xml'"));
            }
            let pox = pox::parse(&call.raw_body)?;
            let operation_ref = pox.first_body_child_name().map(|n| n.strip_suffix("Request").map(str::to_string).unwrap_or(n));
            Asked {
                kind,
                sourcedid: pox.content("imsx_POXBody sourcedGUID > sourcedId"),
                message_ref: pox.content("imsx_POXHeader imsx_messageIdentifier"),
                operation_ref,
                pox: Some(pox),
            }
        }
        Kind::Legacy => {
            let text = |k: &str| match call.params.value(k) {
                None | Some(crate::api::params::Param::Null) => Ok(None),
                Some(crate::api::params::Param::Str(s)) => Ok(Some(s.clone())),
                Some(_) => Err(Fallback("legacy_grade_passback non-string param")),
            };
            let operation_ref = match text("lti_message_type")?.map(|t| t.to_lowercase()).as_deref() {
                Some("basic-lis-updateresult") => Some("replaceResult".to_string()),
                Some("basic-lis-readresult") => Some("readResult".to_string()),
                Some("basic-lis-deleteresult") => Some("deleteResult".to_string()),
                _ => None,
            };
            Asked { kind, pox: None, sourcedid: text("sourcedid")?, message_ref: None, operation_ref }
        }
    };
    if tool.tool_id.as_deref() == Some("Quizzes 2") {
        return Err(Fallback("grade_passback Quizzes 2 tool (QuizzesNextLtiResponse)"));
    }

    let mut res = LtiResponse { code_major: "success", description: None, body: None, error_code: None };
    let mut graded: Option<Found> = None;
    let mut submission_after = false;
    let handled = handle_request(&call, &tool, &req, &mut res, &mut graded, &mut submission_after).await?;
    if !handled {
        res.code_major = "unsupported";
        res.description = Some(match kind {
            Kind::Pox => "Request could not be handled. ¯\\_(ツ)_/¯",
            Kind::Legacy => "Legacy request could not be handled. ¯\\_(ツ)_/¯",
        }.to_string());
    }

    // `check_outcome`
    let failed = matches!(res.code_major, "unsupported" | "failure");
    if failed {
        let mut xml = None;
        let mut xml_err = None;
        if let Some(p) = &req.pox {
            match p.to_s().map_err(|f| if submission_after { Fallback::after_write(f) } else { f })? {
                Ok(s) => xml = Some(s),
                Err(e) => xml_err = Some(e),
            }
        }
        // `error_info[:extra][:description]` keeps the original description
        // before `\nInvalid XML: ...` is appended to `outcome.description`.
        let id = capture(&call, &parts, &req, &res, xml, rc.as_ref())
            .await
            .map_err(|f| if submission_after { Fallback::after_write(f) } else { f })?;
        let mut d = res.description.take().unwrap_or_default();
        if let Some(e) = xml_err {
            d.push_str(&format!("\nInvalid XML: {e}"));
        }
        res.description = Some(format!("{d}\n[EID_{id}]"));
    }

    // `grade_passback` alone: `log_asset_access` after a successful
    // replaceResult, then the si/sa meta headers
    let pox_kind = matches!(kind, Kind::Pox);
    if pox_kind && req.operation_ref.as_deref() == Some("replaceResult") && res.code_major == "success"
        && let Some(Found { asg, user, course_id, root_account_id }) = &graded
    {
        canvas_db::calendar_web_rows::log_asset_access_participate(
            &call.pool,
            *user,
            "Course",
            *course_id,
            *root_account_id,
            &format!("assignment_{}", asg.id),
            "assignments",
            &asg.assignment_group_id.map(|g| format!("assignment_group_{g}")).unwrap_or_default(),
            None,
            asg.title.as_deref(),
            call.now_naive(),
        )
        .await
        .map_err(|e| Fallback::after_write(Fallback::from(e)))?;
    }

    if let Some(rc) = rc.as_ref().filter(|_| pox_kind) {
        rc.add_meta("si", req.sourcedid.as_deref().unwrap_or(""));
        if req.operation_ref.as_deref() == Some("replaceResult") {
            rc.add_meta("sa", req.css("submissionDetails > submittedAt").unwrap_or_default());
        }
    }

    let (status, body) = match kind {
        Kind::Pox => (
            if failed { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK },
            pox::envelope(&pox::Envelope {
                code_major: res.code_major,
                description: res.description.as_deref(),
                message_ref: req.message_ref.as_deref(),
                operation_ref: req.operation_ref.as_deref(),
                body: res.body.as_deref(),
                error_code: res.error_code,
            }),
        ),
        Kind::Legacy => {
            // `submission_score` of the submission a read or replace kept
            let score = match (&graded, req.operation_ref.as_deref()) {
                (Some(Found { asg, user, .. }), Some("readResult" | "replaceResult")) if res.code_major == "success" => {
                    submission_score(&call, asg, *user).await.map_err(|f| if submission_after { Fallback::after_write(f) } else { f })?
                }
                _ => None,
            };
            let mut cm = res.code_major.to_string();
            cm[..1].make_ascii_uppercase();
            let sourcedid = req.sourcedid.clone().unwrap_or_default();
            (StatusCode::OK, pox::legacy(&cm, score.as_deref().map(|s| (sourcedid.as_str(), s))))
        }
    };
    let mut r = (status, body).into_response();
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/xml; charset=utf-8"));
    Ok(r)
}

fn lti_error(call: &ServiceCall, status: StatusCode, msg: &str) -> Response {
    let mut r = lti_unauthorized(call, msg);
    *r.status_mut() = status;
    r
}

/// `Sourcedid::SOURCE_ID_REGEX` (`^…$` per line, so one line only):
/// tool, course, assignment, user and the signature.
fn legacy_parts(s: &str) -> Option<[&str; 5]> {
    let parts: Vec<&str> = s.split('-').collect();
    let [t, c, a, u, sig] = parts.as_slice() else { return None };
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    let word = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    (digits(t) && digits(c) && digits(a) && digits(u) && word(sig)).then_some([t, c, a, u, sig])
}

/// `Base64.decode64` (lenient: skips other characters, stops at `=`).
fn decode64(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let b = s.as_bytes();
    let (mut i, mut out) = (0, Vec::new());
    let mut quad;
    'outer: loop {
        quad = [None::<u8>; 4];
        for k in 0..4 {
            while i < b.len() {
                if k >= 2 && b[i] == b'=' {
                    break 'outer;
                }
                if let Some(v) = val(b[i]) {
                    quad[k] = Some(v);
                    i += 1;
                    break;
                }
                i += 1;
            }
            if quad[k].is_none() {
                break 'outer;
            }
        }
        let [a, b_, c, d] = quad.map(|q| q.unwrap_or(0));
        out.extend([(a << 2) | (b_ >> 4), (b_ << 4) | (c >> 2), (c << 6) | d]);
    }
    if let [Some(a), Some(b_), c, _] = quad {
        out.push((a << 2) | (b_ >> 4));
        if let Some(c) = c {
            out.push((b_ << 4) | (c >> 2));
        }
    }
    out
}

/// `Errors::InvalidSourceId`'s code and message.
type Invalid = (&'static str, &'static str);

/// `BasicOutcomes.decode_source_id`: the assignment and user, from a
/// legacy (HMAC-signed) sourcedid. An encrypted JWT one falls back.
async fn decode_source_id(call: &ServiceCall, tool: &db::ExternalToolRow, raw: Option<&str>) -> Result<Result<(i64, lgp::Assignment, i64), Invalid>, Fallback> {
    const SOURCEDID: Invalid = ("sourcedid_invalid", "Invalid sourcedid");
    let raw = raw.unwrap_or("");
    if raw.trim().is_empty() {
        return Ok(Err(SOURCEDID));
    }
    let Some([t, c, a, u, sig]) = legacy_parts(raw) else {
        if raw.contains('\n') {
            return Err(Fallback("grade_passback multi-line sourcedid"));
        }
        // `token_from_sourcedid!`: `JSON::JWT.decode` raises InvalidFormat
        // unless the decoded bytes have 3 or 5 segments
        let dots = decode64(raw).iter().filter(|b| **b == b'.').count();
        if dots == 2 || dots == 4 {
            return Err(Fallback("grade_passback encrypted JWT sourcedid"));
        }
        return Ok(Err(SOURCEDID));
    };
    let parse = |s: &str| s.parse::<i64>().map_err(|_| Fallback("grade_passback out-of-range sourcedid id"));
    let (t, c, a, u) = (parse(t)?, parse(c)?, parse(a)?, parse(u)?);
    // `load_from_legacy_sourcedid!`
    let Some(sid_tool) = db::find_external_tool(&call.pool, t).await? else {
        return Ok(Err(("tool_invalid", "Tool is invalid")));
    };
    let payload = format!("{t}-{c}-{a}-{u}");
    if !call.app.encryption_keys.iter().any(|k| super::crypto::hmac_sha1_hex(&payload, k) == sig) {
        return Ok(Err(("signature_invalid", "Invalid signature")));
    }
    // `load!` and `validate!`
    let found = canvas_db::lti13_sourcedid::load(&call.pool, c, a, u).await?;
    if !found.course {
        return Ok(Err(("course_invalid", "Course is invalid")));
    }
    if !found.student {
        return Ok(Err(("user_not_in_course", "User is no longer in course")));
    }
    let Some(asg) = lgp::active_assignment(&call.pool, c, a).await? else {
        return Ok(Err(("assignment_invalid", "Assignment is invalid")));
    };
    let tag_url = canvas_db::lti_ags::assignment_tool_tag_url(&call.pool, a).await?;
    let matches = |url: &str| super::settings::tool_matches_url(&sid_tool, url, false) || super::settings::tool_matches_domain(&sid_tool, url);
    match tag_url {
        Some(Some(url)) if matches(&url) && sid_tool.workflow_state != "deleted" => {}
        Some(None) => return Err(Fallback("grade_passback tool tag without a url")),
        _ => return Ok(Err(("assignment_tool_mismatch", "Assignment is no longer associated with this tool"))),
    }
    // `decode_source_id`: the path's tool
    if sid_tool.id != tool.id {
        return Ok(Err(("tool_invalid", "Tool is invalid")));
    }
    Ok(Ok((c, asg, u)))
}

/// ActiveSupport `String#underscore` for an element name.
fn underscore(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase() || prev.is_ascii_digit() || (prev.is_ascii_uppercase() && next_lower) {
                out.push('_');
            }
        }
        out.push(if c == '-' { '_' } else { c.to_ascii_lowercase() });
    }
    out
}

/// `LtiResponse#handle_request`; `false` is "unsupported".
async fn handle_request(
    call: &ServiceCall,
    tool: &db::ExternalToolRow,
    req: &Asked<'_>,
    res: &mut LtiResponse,
    graded: &mut Option<Found>,
    wrote: &mut bool,
) -> Result<bool, Fallback> {
    let Some(op_ref) = req.operation_ref.as_deref() else { return Ok(false) };
    let (course_id, asg, user) = match decode_source_id(call, tool, req.sourcedid.as_deref()).await? {
        Ok(found) => found,
        Err((code, msg)) => {
            res.report_failure(code, msg);
            res.body = Some(format!("<{op_ref}Response/>"));
            return Ok(true);
        }
    };
    let op = underscore(op_ref);
    if !matches!(op.as_str(), "replace_result" | "delete_result" | "read_result") {
        if op == "request" || op.starts_with("legacy") {
            return Err(Fallback("grade_passback operation naming another method"));
        }
        return Ok(false);
    }
    if op != "read_result" && !grade_passback_allowed(call, course_id, user).await? {
        res.report_failure("course_not_available", "Course not available for student");
        res.body = Some(format!("<{op_ref}Response/>"));
        return Ok(true);
    }
    let root = db::find_course(&call.pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?.root_account_id;
    match op.as_str() {
        "read_result" => {
            let score = submission_score(call, &asg, user).await?;
            res.body = Some(pox::read_result_body(score.as_deref()));
        }
        "delete_result" => {
            let opts = grade_opts(call, root, tool, &asg, None, None, None, None).await?;
            with_actions(call, root, sg::grade_student(&call.pool, asg.id, user, &opts.0.with(&opts.1), call.now_naive())).await?.map_err(grade_err)?;
            *wrote = true;
            res.body = Some("<deleteResultResponse/>".into());
        }
        // write-safety-reset: another arm; no write above reaches it
        _ => replace_result(call, tool, req, res, root, &asg, user, wrote).await?,
    }
    *graded = Some(Found { asg, user, course_id, root_account_id: root });
    Ok(true)
}

/// `Lti::GradePassbackEligibility#grade_passback_allowed?`
async fn grade_passback_allowed(call: &ServiceCall, course_id: i64, user: i64) -> Result<bool, Fallback> {
    if super::ags_line_items::concluded_any(call, course_id).await?.is_none() {
        return Ok(true);
    }
    super::ags_scores::passback_enrollment(call, course_id, user).await
}

/// `submission_score` for `submission_for_student(user)`: the graded
/// score as a fraction of points possible, `Float#to_s`.
async fn submission_score(call: &ServiceCall, asg: &lgp::Assignment, user: i64) -> Result<Option<String>, Fallback> {
    let Some(s) = lgp::submission(&call.pool, asg.id, user, true).await? else { return Ok(None) };
    let graded = s.excused == Some(true) || (s.score.is_some() && s.workflow_state == "graded");
    if !graded {
        return Ok(None);
    }
    let score = s.score.unwrap_or(0.0);
    let pct = match asg.points_possible {
        Some(pp) if pp > 0.0 => canvas_db::grade_calculator::ruby_round(score / pp * 100.0, 2),
        _ => score,
    };
    Ok(Some(crate::throttle::ruby_float(pct / 100.0)))
}

/// `Kernel#Float(string)`: `Ok(None)` where Ruby raises.
fn ruby_float_parse(s: &str) -> Result<Option<f64>, Fallback> {
    let t = s.trim_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let b = t.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let int = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    i += int;
    let mut frac = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        frac = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        i += frac;
    }
    let mut ok = int + frac > 0;
    if ok && matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let exp = b[j.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
        j += exp;
        ok = exp > 0;
        i = j;
    }
    if ok && i == b.len() {
        return Ok(t.parse::<f64>().ok());
    }
    if t.bytes().all(|c| c.is_ascii_digit() || b"+-.eE_xX \t\n\r".contains(&c)) {
        return Err(Fallback("grade_passback Float() edge case"));
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
async fn replace_result(
    call: &ServiceCall,
    tool: &db::ExternalToolRow,
    req: &Asked<'_>,
    res: &mut LtiResponse,
    root: i64,
    asg: &lgp::Assignment,
    user: i64,
    wrote: &mut bool,
) -> Result<(), Fallback> {
    let (text_value, score_value) = match req.kind {
        Kind::Pox => (req.css("resultRecord > result > resultScore > textString"), req.css("resultRecord > result > resultTotalScore > textString")),
        Kind::Legacy => (
            match call.params.value("result_resultscore_textstring") {
                None | Some(crate::api::params::Param::Null) => None,
                Some(crate::api::params::Param::Str(s)) => Some(s.clone()),
                Some(_) => return Err(Fallback("legacy_grade_passback non-string score")),
            },
            None,
        ),
    };
    let new_score = match &text_value {
        Some(t) => ruby_float_parse(t)?,
        None => None,
    };
    if let (Some(t), None) = (&text_value, new_score) {
        res.report_failure("no_parseable_result_score", &format!("Unable to parse resultScore: {t}"));
    }
    let raw_score = match &score_value {
        Some(t) => ruby_float_parse(t)?,
        None => None,
    };
    if let (Some(t), None) = (&score_value, raw_score)
        && !res.failure()
    {
        res.report_failure("no_parseable_result_total_score", &format!("Unable to parse resultTotalScore: {t}"));
    }
    if new_score.is_some_and(|f| !f.is_finite()) || raw_score.is_some_and(|f| !f.is_finite()) {
        return Err(Fallback("grade_passback infinite score"));
    }
    let existing = lgp::submission(&call.pool, asg.id, user, false).await?;
    let data = |k: &str| req.css(&format!("resultRecord > result > resultData > {k}"));
    let (text, url, launch_url) = (data("text"), data("url"), data("ltiLaunchUrl"));
    let mut submission_type: Option<&str> = None;
    let (mut body, mut sub_url) = (None, None);
    if let Some(t) = &text {
        body = Some(t.clone());
        submission_type = Some("online_text_entry");
    } else if let Some(u) = &url {
        sub_url = Some(u.clone());
        submission_type = Some("online_url");
    } else if data("downloadUrl").is_some() && data("documentName").is_some() {
        return Err(Fallback("grade_passback downloadUrl attachment"));
    } else if let Some(l) = &launch_url {
        sub_url = Some(l.clone());
        submission_type = Some("basic_lti_launch");
    } else if existing.as_ref().is_none_or(|s| s.submission_type.as_deref().is_none_or(|t| t.trim().is_empty())) {
        submission_type = Some("external_tool");
    }
    // the legacy params have no resultData
    let (url, launch_url) = if text.is_some() { (None, None) } else if url.is_some() { (url, None) } else { (None, launch_url) };

    let prioritize = req.css("submissionDetails > prioritizeNonToolGrade").is_some();
    let pass_fail = asg.grading_type.as_deref() == Some("pass_fail");
    let mut grade: Option<String> = None;
    // `ensure_score_update_possible`
    if !(existing.as_ref().is_some_and(|s| s.grader_id.is_some_and(|g| g > 0)) && prioritize) {
        if pass_fail && (raw_score.is_some() || new_score.is_some()) {
            grade = Some(if raw_score.or(new_score).unwrap_or(0.0) > 0.0 { "pass" } else { "fail" }.into());
        } else if let Some(raw) = raw_score {
            if matches!(asg.grading_type.as_deref(), Some("letter_grade" | "gpa_scale")) {
                return Err(Fallback("grade_passback Float grade on a grading scheme"));
            }
            grade = Some(crate::throttle::ruby_float(raw));
        } else if let Some(n) = new_score {
            if (0.0..=1.0).contains(&n) {
                let pct = n * 100.0;
                let shown = if pct == pct.trunc() && pct.abs() < 1e15 { format!("{}", pct as i64) } else { crate::throttle::ruby_float(pct) };
                grade = Some(format!("{shown}%"));
            } else {
                res.report_failure("bad_score", "Score is not between 0 and 1");
            }
        } else if !res.failure() && text.is_none() && url.is_none() && launch_url.is_none() {
            res.report_failure("no_score", "No score given");
        }
    }

    let xml_submitted_at = req.css("submissionDetails > submittedAt");
    let present = xml_submitted_at.as_deref().filter(|s| !s.trim().is_empty());
    let now = call.now_naive();
    let submitted_at = match present {
        Some(s) => {
            let zone = super::ags_line_items::service_zone(call, root).await?;
            crate::time_parse::zone_parse(&zone, s, now).map_err(|_| Fallback("grade_passback submittedAt ArgumentError"))?
        }
        None => None,
    };
    if present.is_some() && submitted_at.is_none() {
        res.report_failure("timestamp_not_parseable", "Invalid timestamp - timestamp not parseable");
    } else if submitted_at.is_some_and(|t| t > now + chrono::Duration::minutes(1)) {
        res.report_failure("timestamp_in_future", "Invalid timestamp - timestamp in future");
    }
    let submitted_at = submitted_at.unwrap_or(now);

    if !res.failure() && !pass_fail && asg.points_possible.is_none() {
        // `Submission.create!` unless one exists, then a comment saying so
        let Some(sub) = &existing else {
            return Err(Fallback("grade_passback no points possible without a submission"));
        };
        let facts = lgp::no_points_comment(&call.pool, asg.id, sub.id).await?.ok_or(Fallback::NOT_FOUND)?;
        if facts.notifies {
            return Err(Fallback("grade_passback no points comment notification"));
        }
        if facts.auditable {
            return Err(Fallback("grade_passback no points comment audit event"));
        }
        let comment = format!(
            "An external tool attempted to grade this assignment as {}, but was unable\nto because the assignment has no points possible.",
            grade.as_deref().unwrap_or("")
        );
        lgp::insert_no_points_comment(&call.pool, sub.id, &facts, &comment, now).await?;
        *wrote = true;
        no_points_comment_side_effects(call, sub.id, user, &facts, now).await.map_err(Fallback::after_write)?;
        res.report_failure("no_points_possible", "Assignment has no points possible.");
        res.body = Some("<replaceResultResponse/>".into());
        return Ok(());
    }
    if !res.failure() {
        // `create_homework_submission` (`Submission` runs `sanitize_field :body, CanvasSanitize::SANITIZE`)
        let body = match body {
            Some(b) => Some(crate::user_content::sanitize(&b)?),
            None => None,
        };
        // every read the grade needs, before the first write
        let grading = match &grade {
            Some(g) => Some(grade_opts(call, root, tool, asg, Some(g), submission_type, sub_url.as_deref(), body.as_deref()).await?),
            None => None,
        };
        let mut kept = false;
        if let Some(st) = submission_type {
            sg::submit_homework_precheck(&call.pool, asg.id, user, now).await.map_err(grade_err)?;
            let ek = call.app.encryption_keys.current().clone();
            let request_id = call.request_id.clone().unwrap_or_else(|| "MISSING".into());
            let checkpoints = checkpoints_enabled(call, root).await?;
            let opts = sg::SubmitHomeworkOpts {
                submission_type: Some(st),
                body: body.as_deref(),
                url: sub_url.as_deref(),
                attachment_ids: None,
                media_comment_id: None,
                media_comment_type: None,
                submitted_at: Some(submitted_at),
                comment: None,
                group_comment: false,
                eula_agreement_timestamp: None,
                resource_link_lookup_uuid: None,
                annotatable_attachment_id: None,
                effective_due_date: existing.as_ref().and_then(|s| s.cached_due_date),
                post_manually: asg.post_manually.unwrap_or(false),
                discussion_checkpoints_enabled: checkpoints,
                encryption_key: &ek,
                request_id: &request_id,
            };
            with_actions(call, root, sg::submit_homework(&call.pool, asg.id, user, &opts, now)).await?.map_err(grade_err)?;
            *wrote = true;
            kept = true;
        }
        if let Some(opts) = &grading {
            let done = with_actions(call, root, sg::grade_student(&call.pool, asg.id, user, &opts.0.with(&opts.1), now)).await;
            let ids = match done {
                Ok(Ok(ids)) => ids,
                Ok(Err(e)) => return Err(if *wrote { Fallback::after_write(grade_err(e)) } else { grade_err(e) }),
                Err(f) => return Err(if *wrote { Fallback::after_write(f) } else { f }),
            };
            *wrote = true;
            kept = !ids.is_empty();
        }
        if !kept {
            res.report_failure("no_submission_created", "This outcome request failed to create a new homework submission.");
        }
    }
    res.body = Some("<replaceResultResponse/>".into());
    Ok(())
}

fn grade_err(e: sg::GradeError) -> Fallback {
    match e {
        sg::GradeError::Fallback(why) => Fallback(why),
        sg::GradeError::Db(e) => Fallback::from(e),
        _ => Fallback("grade_passback Assignment::GradeError (500)"),
    }
}

async fn checkpoints_enabled(call: &ServiceCall, root: i64) -> Result<bool, Fallback> {
    let flags = canvas_flags::Env {
        pool: &call.pool,
        registry: &call.app.flags,
        site_admin_id: Some(crate::site_admin::account_at(&call.app, call.now_naive()).await?.id),
        domain_root_account_id: call.domain_root_account_id.or(Some(root)),
        local: call.app.test_mode,
    };
    let account = canvas_flags::Target::account(&flags, root).await?;
    Ok(flags.feature_enabled(&account, "discussion_checkpoints").await?)
}

/// The owned parts of `grade_student`'s options.
struct GradeOwned {
    request_id: String,
}

struct GradeBase<'a> {
    grader_id: i64,
    grade: Option<&'a str>,
    submission_type: Option<&'a str>,
    url: Option<&'a str>,
    body: Option<&'a str>,
    post_manually: bool,
    checkpoints: bool,
}

impl<'a> GradeBase<'a> {
    fn with<'b>(&'b self, o: &'b GradeOwned) -> sg::GradeStudentOpts<'b> {
        sg::GradeStudentOpts {
            grader_id: self.grader_id,
            grade: self.grade,
            score: None,
            excuse: None,
            prefer_points_over_scheme: false,
            sub_assignment_tag: None,
            submission_type: self.submission_type,
            url: self.url,
            body: self.body,
            post_manually: self.post_manually,
            discussion_checkpoints_enabled: self.checkpoints,
            grader_is_account_admin: false,
            request_id: &o.request_id,
        }
    }
}

/// `grade_student(user, submission_hash)` with `grader_id: -tool.id`.
#[allow(clippy::too_many_arguments)]
async fn grade_opts<'a>(
    call: &ServiceCall,
    root: i64,
    tool: &db::ExternalToolRow,
    asg: &lgp::Assignment,
    grade: Option<&'a str>,
    submission_type: Option<&'a str>,
    url: Option<&'a str>,
    body: Option<&'a str>,
) -> Result<(GradeBase<'a>, GradeOwned), Fallback> {
    Ok((
        GradeBase {
            grader_id: -tool.id,
            grade,
            submission_type,
            url,
            body,
            post_manually: asg.post_manually.unwrap_or(false),
            checkpoints: checkpoints_enabled(call, root).await?,
        },
        GradeOwned { request_id: call.request_id.clone().unwrap_or_else(|| "MISSING".into()) },
    ))
}

/// The module actions `submit_homework` and `grade_student` run inline.
async fn with_actions<T, E>(
    call: &ServiceCall,
    root: i64,
    f: impl Future<Output = Result<T, E>>,
) -> Result<Result<T, E>, Fallback> {
    let env = crate::routes::modules::module_action::ActionEnv {
        app: &call.app,
        clock: &call.clock,
        domain_root_account_id: call.domain_root_account_id.unwrap_or(root),
    };
    crate::routes::modules::module_action::with_module_actions_env(env, f).await
}

/// `check_outcome`'s `Canvas::Errors.capture("Grade pass back #{code_major}", info)`.
async fn capture(
    call: &ServiceCall,
    parts: &Parts,
    req: &Asked<'_>,
    res: &LtiResponse,
    xml: Option<String>,
    rc: Option<&RequestContext>,
) -> Result<i64, Fallback> {
    let now = call.now_naive();
    let account_id = match call.domain_root_account_id {
        Some(id) => id,
        None => crate::site_admin::default_at(&call.app, now).await?.id,
    };
    let mut extra: Vec<(&str, Y)> = Vec::new();
    // `useful_http_headers`: `OAuth::Helper.parse_header`
    let auth = call.authorization.as_deref().unwrap_or("");
    let oauth = parse_oauth_header(auth).ok_or(Fallback("grade_passback malformed OAuth header"))?;
    let mut keys: Vec<String> = Vec::new();
    let mut vals: Vec<String> = Vec::new();
    for (k, v) in oauth {
        match keys.iter().position(|x| *x == k) {
            Some(i) => vals[i] = v,
            None => {
                keys.push(k);
                vals.push(v);
            }
        }
    }
    let oauth_pairs: Vec<(String, String)> = keys.into_iter().zip(vals).collect();
    for (k, v) in &oauth_pairs {
        extra.push((k.as_str(), Y::Str(v.clone())));
    }
    extra.push(("description", res.description.clone().map_or(Y::Nil, Y::Str)));
    if let Some(x) = xml {
        extra.push(("xml", Y::Str(x)));
    }
    let request_parameters = match req.kind {
        Kind::Pox => "{}".to_string(),
        Kind::Legacy => crate::api::error_report::inspect_form(&call.raw_body),
    };
    let meta = rc.map(|r| r.meta()).unwrap_or_default();
    let request_context_id = rc.map(|r| r.id()).or_else(|| call.request_id.clone()).unwrap_or_default();
    let who = crate::api::error_report::Who { user_id: None, account_id };
    let category = format!("Grade pass back {}", res.code_major);
    let c = crate::api::error_report::Captured {
        category: &category,
        type_symbol: "grade_passback",
        message: res.code_major,
        meta_headers: &meta,
        request_parameters: &request_parameters,
        extra,
    };
    Ok(crate::api::error_report::log_captured(&call.pool, now, &who, parts, &c, &request_context_id).await?)
}

/// `OAuth::Helper.parse_header`: `None` where it raises (odd pieces).
fn parse_oauth_header(h: &str) -> Option<Vec<(String, String)>> {
    if !h.starts_with("OAuth") {
        return Some(vec![]);
    }
    let rest = h.get(6..).unwrap_or("");
    let pieces: Vec<&str> = rest.split([',', '=', '&']).collect();
    if pieces.len() % 2 != 0 {
        return None;
    }
    let un = |v: &str| {
        let v = v.trim();
        let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v);
        percent_decode(&v.replace('+', "%2B"))
    };
    Some(pieces.chunks(2).map(|c| (un(c[0]), un(c[1]))).collect())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_floats_like_ruby() {
        for (s, v) in [(".5", Some(0.5)), ("5.", Some(5.0)), ("1e5", Some(1e5)), ("1E+5", Some(1e5)), ("+1", Some(1.0)), (" 1 ", Some(1.0)),
            ("\n1\n", Some(1.0)), ("0.6", Some(0.6)), ("00.5", Some(0.5)), ("\x0b1\x0c", Some(1.0)), ("", None), ("abc", None), ("1.5abc", None),
            ("Infinity", None), ("NaN", None), ("1 2", None)]
        {
            assert_eq!(ruby_float_parse(s).unwrap(), v, "{s:?}");
        }
        assert!(ruby_float_parse("1_0").is_err());
        assert!(ruby_float_parse("0x10").is_err());
        assert!(ruby_float_parse("1e").is_err());
    }

    #[test]
    fn decodes_base64_leniently() {
        assert_eq!(decode64("YS5iLmM="), b"a.b.c");
        assert_eq!(decode64("YS5i"), b"a.b");
    }

    #[test]
    fn underscores_like_activesupport() {
        assert_eq!(underscore("replaceResult"), "replace_result");
        assert_eq!(underscore("ReplaceResult"), "replace_result");
        assert_eq!(underscore("readHTMLResult"), "read_html_result");
        assert_eq!(underscore("delete-result"), "delete_result");
    }
}

/// The new comment's `update_participation` (`mark_item_unread("comment")`
/// and the stream item's read state) and `update_submission` (the count).
async fn no_points_comment_side_effects(
    call: &ServiceCall,
    sub_id: i64,
    user: i64,
    facts: &lgp::NoPointsComment,
    now: chrono::NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    use canvas_db::submissions_rows as sdb;
    sdb::participate_submission(&call.pool, sub_id, facts.course_id, user, facts.root_account_id, "comment", "unread", facts.content_posted, now)
        .await?;
    let state = if lgp::participation_unread(&call.pool, sub_id, user).await? { "unread" } else { "read" };
    sdb::update_stream_item_instances_read_state(&call.pool, sub_id, user, state).await?;
    canvas_db::submission_callbacks::send_comment_to_stream(&call.pool, sub_id, now).await?;
    // `after_commit :update_submission`
    sdb::refresh_submission_comments_count(&call.pool, sub_id).await?;
    Ok(())
}
