//! Remaining `CommunicationChannelsController` write and report endpoints:
//! - `DELETE /communication_channels/:id` (`destroy` web)
//! - `DELETE /api/v1/users/self/communication_channels/push` (`delete_push_token`)
//! - `POST   /api/v1/users/:user_id/communication_channels/:id` (`reset_bounce_count`)
//! - `GET    /api/v1/accounts/:account_id/bounced_communication_channels[.csv]`
//! - `GET    /api/v1/accounts/:account_id/unconfirmed_communication_channels[.csv]`
//! - `POST   /api/v1/accounts/:account_id/bounced_communication_channels/reset`
//! - `POST   /api/v1/accounts/:account_id/unconfirmed_communication_channels/confirm`

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::auth_rows::{self as db, AuthCommChannelRow};
use canvas_db::comm_channels_extra::{self as cdb, BulkFilter, BulkKind};
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::communication_channels::{
    can_edit_own_comm_channels, can_manage_user_details, can_read_bounce_details,
    communication_channel_json, extract_bounce_summary, reject_fake_student,
};
use super::{
    Outcome, account_setting_bool, eval_policy, fmt_time, fmt_time_opt, parse_local_id,
    resolve_user_id,
};
use crate::AppState;
use crate::page::env_helpers::iso8601_in;
use crate::routes::calendar::tz::CalTz;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::auth::login_redirect::no_cache;

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn wants_json(req: &Request) -> bool {
    req.uri().path().ends_with(".json")
        || req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"))
        || is_xhr(req)
}

fn finish_web(res: Response, xhr: bool) -> Response {
    if xhr { res } else { no_cache(res) }
}

/// `CommunicationChannel#as_json` (excludes `:confirmation_code`).
fn comm_channel_as_json(cc: &AuthCommChannelRow) -> Value {
    let eff_type = if cc.path_type == "personal_email" {
        "email"
    } else {
        cc.path_type.as_str()
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(cc.id));
    m.insert("path".into(), json!(cc.path));
    m.insert("path_type".into(), json!(eff_type));
    m.insert("position".into(), json!(cc.position));
    m.insert("user_id".into(), json!(cc.user_id));
    m.insert("pseudonym_id".into(), json!(cc.pseudonym_id));
    m.insert("bounce_count".into(), json!(cc.bounce_count));
    m.insert("workflow_state".into(), json!(cc.workflow_state));
    m.insert("created_at".into(), json!(fmt_time(cc.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(cc.updated_at)));
    m.insert("build_pseudonym_on_confirm".into(), json!(cc.build_pseudonym_on_confirm));
    m.insert("last_bounce_at".into(), fmt_time_opt(cc.last_bounce_at));
    m.insert("last_bounce_details".into(), json!(cc.last_bounce_details));
    m.insert("last_suppression_bounce_at".into(), fmt_time_opt(cc.last_suppression_bounce_at));
    m.insert("last_transient_bounce_at".into(), fmt_time_opt(cc.last_transient_bounce_at));
    m.insert("last_transient_bounce_details".into(), json!(cc.last_transient_bounce_details));
    m.insert("confirmation_code_expires_at".into(), fmt_time_opt(cc.confirmation_code_expires_at));
    m.insert("confirmation_sent_count".into(), json!(cc.confirmation_sent_count));
    m.insert(
        "root_account_ids".into(),
        json!(cc.root_account_ids.as_deref().unwrap_or(&[])),
    );
    m.insert("confirmation_redirect".into(), json!(cc.confirmation_redirect));
    json!({ "communication_channel": Value::Object(m) })
}

pub async fn index_web(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    api::serve(app, req, move |call| index_web_action(call, json_fmt, xhr)).await
}

async fn index_web_action(call: Call, json_fmt: bool, xhr: bool) -> Outcome {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let Some(raw_uid) = call.params.get("user_id").filter(|s| !s.is_empty()) else {
        return Err(Fallback::NOT_FOUND);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(target_user_id) = resolve_user_id(pool, raw_uid, actor_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let allowed = eval_policy(&call.ctx, &[actor_id, target_user_id], &[], |p| {
        p.facts
            .users
            .get(&UserId(target_user_id))
            .is_some_and(|u| p.grants(u, Some(UserId(actor_id)), "read"))
    })
    .await?;
    if !allowed {
        if !json_fmt && !xhr {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                no_context: true,
                ..Default::default()
            }));
        }
        return Ok(finish_web(
            crate::routes::courses::unauthorized(&call),
            xhr,
        ));
    }
    // Rails calls `api_v1_communication_channels_url` without `:user_id` -> 500
    crate::after_write::note_no_context();
    Err(Fallback::raised(
        "ActionController::UrlGenerationError",
        r#"No route matches {action: "index", controller: "communication_channels", format: "json"}, missing required keys: [:user_id]"#.into(),
    ))
}

pub async fn destroy_web(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    api::serve(app, req, move |call| destroy_web_action(call, id, json_fmt, xhr)).await
}

async fn destroy_web_action(call: Call, raw_id: String, json_fmt: bool, xhr: bool) -> Outcome {
    if call.ctx.login.is_none() && !json_fmt && !xhr {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    // `destroy` gives the type/address pair precedence over the route id.
    let cc = match (call.params.get("type"), call.params.get("address")) {
        (Some(kind), Some(path)) => db::find_comm_channel_by_path_type(pool, actor_id, path, kind, true).await,
        _ => {
            let Some(id) = parse_local_id(&raw_id)? else { return Err(Fallback::NOT_FOUND) };
            db::find_comm_channel_by_id_for_user(pool, actor_id, id, true).await
        }
    }.map_err(crate::api::raised::db_err)?.ok_or(Fallback::NOT_FOUND)?;

    let manage_details = can_manage_user_details(&call.ctx, actor_id, actor_id).await?;
    let allowed = if manage_details {
        true
    } else if can_edit_own_comm_channels(&call.ctx, actor_id, actor_id).await? {
        let imported = db::comm_channel_is_imported(pool, cc.id)
            .await
            .map_err(crate::api::raised::db_err)?;
        if !imported {
            true
        } else {
            let root = db::find_account(pool, call.ctx.domain_root_account.id)
                .await
                .map_err(crate::api::raised::db_err)?;
            account_setting_bool(
                root.as_ref().and_then(|a| a.settings.as_deref()),
                "edit_institution_email",
                true,
            )
        }
    } else {
        false
    };
    if !allowed {
        if !json_fmt && !xhr {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                no_context: true,
                ..Default::default()
            }));
        }
        return Ok(finish_web(call.error(ApiError::Unauthorized), xhr));
    }

    if cc.path_type == "sms"
        && let Some(u) = db::find_user(pool, actor_id)
            .await
            .map_err(crate::api::raised::db_err)?
        && u.otp_communication_channel_id == Some(cc.id)
    {
        let res = call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "workflow_state": ["Can't remove a user's SMS that is used for one time passwords"] }),
        ));
        return Ok(finish_web(res, xhr));
    }

    let retired = super::communication_channels::retire_channel(&call, &cc).await?;
    Ok(finish_web(call.json(comm_channel_as_json(&retired)), xhr))
}

pub async fn reset_bounce_count(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| reset_bounce_count_action(call, user_id, id)).await
}

async fn reset_bounce_count_action(call: Call, raw_user_id: String, raw_id: String) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(target_user_id) = resolve_user_id(pool, &raw_user_id, actor_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(cc_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(cc) = db::find_comm_channel_by_id_for_user(pool, target_user_id, cc_id, true)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let can_current = can_read_bounce_details(&call.ctx, actor_id).await?;
    let can_real = match call.ctx.login.as_ref().and_then(|l| l.real.as_ref()) {
        Some(real) => can_read_bounce_details(&call.ctx, real.user.id).await?,
        None => false,
    };
    if !can_current && !can_real {
        return Ok(call.error(ApiError::Unauthorized));
    }
    let now = call.ctx.clock.now_naive();
    let updated = cdb::reset_comm_channel_bounce_count(pool, cc.id, now)
        .await
        .map_err(Fallback::after_write)?;
    if cc.bounce_count.unwrap_or(0) >= 1 {
        super::communication_channels::update_bouncing_message(&call, &updated).await.map_err(Fallback::after_write)?;
    }
    Ok(call.json(communication_channel_json(&updated, can_current)))
}

pub async fn delete_push_token(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, delete_push_token_action).await
}

async fn delete_push_token_action(call: Call) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(_cc_id) = cdb::find_unretired_push_channel(pool, actor_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let push_token = match call.params.value("push_token") {
        None | Some(api::Param::Null) => return Err(Fallback::nil_method("downcase")),
        Some(api::Param::Str(s)) => s.as_str(),
        Some(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'downcase' for {}", crate::api::raised::receiver(other)),
            ));
        }
    };

    let endpoints = cdb::find_user_notification_endpoints(pool, actor_id, &push_token.to_lowercase())
        .await
        .map_err(crate::api::raised::db_err)?;
    let creds = if endpoints.is_empty() {
        None
    } else {
        // check encrypted-credentials / HTTP-Vault fallback before any DB write
        super::sns::creds(call.ctx.app.test_mode)?
    };

    let now = call.ctx.clock.now_naive();
    for ep in &endpoints {
        cdb::soft_delete_notification_endpoint(pool, ep.id, now)
            .await
            .map_err(Fallback::after_write)?;
        delete_platform_endpoint(pool, ep, creds.as_ref()).await?;
    }
    let _ = db::touch_user(pool, actor_id, now).await;
    Ok(call.json(json!({ "success": true })))
}

pub async fn bouncing_report_json(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let wants_csv = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/csv") && !a.contains("application/json"));
    api::serve(app, req, move |call| {
        bulk_report_action(call, account_id, BulkKind::Bounced, wants_csv)
    })
    .await
}

pub async fn bouncing_report_csv(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        bulk_report_action(call, account_id, BulkKind::Bounced, true)
    })
    .await
}

pub async fn unconfirmed_report_json(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let wants_csv = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/csv") && !a.contains("application/json"));
    api::serve(app, req, move |call| {
        bulk_report_action(call, account_id, BulkKind::Unconfirmed, wants_csv)
    })
    .await
}

pub async fn unconfirmed_report_csv(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        bulk_report_action(call, account_id, BulkKind::Unconfirmed, true)
    })
    .await
}

pub async fn bulk_reset_bounce_counts(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        bulk_action_perform(call, account_id, BulkKind::Bounced)
    })
    .await
}

pub async fn bulk_confirm(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        bulk_action_perform(call, account_id, BulkKind::Unconfirmed)
    })
    .await
}

async fn resolve_account_id(call: &Call, raw: &str) -> Result<Option<i64>, Fallback> {
    if raw == "self" {
        return Ok(Some(call.ctx.domain_root_account.id));
    }
    let Some(id) = parse_local_id(raw)? else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    let acct = db::find_account(pool, id)
        .await
        .map_err(crate::api::raised::db_err)?;
    Ok(acct.map(|a| a.id))
}

/// `Time.zone.parse(after) if after` (`CommunicationChannel::BulkActions`),
/// compared at the microseconds Rails quotes.
fn parse_bulk_ts(call: &Call, zone: &CalTz, raw: Option<&str>) -> Result<Option<NaiveDateTime>, Fallback> {
    let Some(s) = raw else {
        return Ok(None);
    };
    // `CommunicationChannelsController` has no `get_context`
    crate::after_write::note_no_context();
    let t = crate::time_parse::zone_parse(zone, s, call.ctx.clock.now_naive())?;
    Ok(t)
}

fn path_description<'a>(path_type: &str, path: &'a str) -> &'a str {
    if path_type == "push" {
        "For All Devices"
    } else {
        path
    }
}

fn write_csv_row(out: &mut String, fields: &[&str]) {
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if field.contains([',', '"', '\n', '\r']) {
            out.push('"');
            for ch in field.chars() {
                if ch == '"' {
                    out.push_str("\"\"");
                } else {
                    out.push(ch);
                }
            }
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out.push('\n');
}

async fn bulk_report_action(
    call: Call,
    raw_account: String,
    kind: BulkKind,
    csv: bool,
) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let Some(account_id) = resolve_account_id(&call, &raw_account).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let allowed = eval_policy(&call.ctx, &[actor_id], &[account_id], |p| {
        p.grants(
            p.account(AccountId(account_id)),
            Some(UserId(actor_id)),
            "view_bounced_emails",
        )
    })
    .await?;
    if !allowed {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let after = parse_bulk_ts(&call, &zone, call.params.get("after"))?;
    let before = parse_bulk_ts(&call, &zone, call.params.get("before"))?;
    let pattern_owned = call
        .params
        .get("pattern")
        .filter(|s| !s.is_empty())
        .map(|s| s.replace('*', "%"));
    let path_type = call.params.get("path_type").filter(|s| !s.is_empty());
    let with_invalid_paths = call.params.has("with_invalid_paths")
        && call.params.get("with_invalid_paths").is_some_and(|v| !v.is_empty() && v != "false" && v != "0");
    let desc = call
        .params
        .get("order")
        .is_some_and(|o| o.eq_ignore_ascii_case("desc"));
    let limit = match kind {
        BulkKind::Bounced => 1000,
        BulkKind::Unconfirmed => 10_000,
    };

    let pool = call.ctx.app.db.default_pool();
    let rows = cdb::query_bulk_channels(
        pool,
        &BulkFilter {
            account_id,
            kind,
            after,
            before,
            pattern: pattern_owned.as_deref(),
            path_type,
            with_invalid_paths,
            desc,
            limit,
        },
    )
    .await
    .map_err(crate::api::raised::db_err)?;

    let headers: Vec<&str> = match kind {
        BulkKind::Bounced => vec![
            "User ID",
            "Name",
            "Communication channel ID",
            "Type",
            "Path",
            "Date of most recent bounce",
            "Bounce reason",
        ],
        BulkKind::Unconfirmed => vec![
            "User ID",
            "Name",
            "Communication channel ID",
            "Type",
            "Path",
            "Created at",
        ],
    };

    if csv {
        let mut out = String::new();
        write_csv_row(&mut out, &headers);
        for r in &rows {
            let eff_type = if r.path_type == "personal_email" {
                "email"
            } else {
                r.path_type.as_str()
            };
            let uid = r.user_id.to_string();
            let cid = r.id.to_string();
            let uname = r.user_name.as_deref().unwrap_or("");
            let pdesc = path_description(eff_type, &r.path);
            match kind {
                BulkKind::Bounced => {
                    let bounce_at = r.last_bounce_at.map(|t| iso8601_in(&zone, t)).unwrap_or_default();
                    let summary = extract_bounce_summary(r.last_bounce_details.as_deref());
                    let summary_s = summary.as_str().unwrap_or("");
                    write_csv_row(&mut out, &[&uid, uname, &cid, eff_type, pdesc, &bounce_at, summary_s]);
                }
                BulkKind::Unconfirmed => {
                    let created = iso8601_in(&zone, r.created_at);
                    write_csv_row(&mut out, &[&uid, uname, &cid, eff_type, pdesc, &created]);
                }
            }
        }
        let mut res = (StatusCode::OK, out).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=0, private, must-revalidate"),
        );
        Ok(res)
    } else {
        let mut data: Vec<Value> = Vec::with_capacity(rows.len() + 1);
        data.push(json!(headers));
        for r in &rows {
            let eff_type = if r.path_type == "personal_email" {
                "email"
            } else {
                r.path_type.as_str()
            };
            let pdesc = path_description(eff_type, &r.path);
            let row_vals = match kind {
                BulkKind::Bounced => {
                    let bounce_at = json!(r.last_bounce_at.map(|t| iso8601_in(&zone, t)));
                    let summary = extract_bounce_summary(r.last_bounce_details.as_deref());
                    json!([
                        r.user_id.to_string(),
                        r.user_name,
                        r.id.to_string(),
                        eff_type,
                        pdesc,
                        bounce_at,
                        summary,
                    ])
                }
                BulkKind::Unconfirmed => {
                    json!([
                        r.user_id.to_string(),
                        r.user_name,
                        r.id.to_string(),
                        eff_type,
                        pdesc,
                        iso8601_in(&zone, r.created_at),
                    ])
                }
            };
            data.push(row_vals);
        }
        let body = serde_json::to_string(&data).unwrap_or_else(|_| "[]".to_string());
        let mut res = (StatusCode::OK, body).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=0, private, must-revalidate"),
        );
        Ok(res)
    }
}

async fn bulk_action_perform(call: Call, raw_account: String, kind: BulkKind) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let allowed = can_read_bounce_details(&call.ctx, actor_id).await?;
    if !allowed {
        return Ok(call.error(ApiError::Unauthorized));
    }
    let Some(account_id) = resolve_account_id(&call, &raw_account).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let after = parse_bulk_ts(&call, &zone, call.params.get("after"))?;
    let before = parse_bulk_ts(&call, &zone, call.params.get("before"))?;
    let raw_pattern = call.params.get("pattern");
    let pattern_owned = raw_pattern.map(|s| s.replace('*', "%"));
    let path_type = call.params.get("path_type");
    // `unless @with_invalid_paths` tests Ruby truthiness, including "0".
    let with_invalid_paths = match call.params.value("with_invalid_paths") {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(_) | Param::Num(_)) => true,
        _ => false,
    };
    let desc = call
        .params
        .get("order")
        .is_some_and(|o| o.eq_ignore_ascii_case("desc"));

    let pool = call.ctx.app.db.default_pool();
    match kind {
        BulkKind::Unconfirmed => {
            let count = cdb::bulk_confirm_channels(
                pool,
                &BulkFilter {
                    account_id,
                    kind,
                    after,
                    before,
                    pattern: pattern_owned.as_deref(),
                    path_type,
                    with_invalid_paths,
                    desc,
                    limit: 10_000,
                },
            )
            .await
            .map_err(Fallback::after_write)?;
            Ok(call.json(json!({ "confirmed_count": count })))
        }
        BulkKind::Bounced => {
            use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyValue as R};

            let string = |s: &str| R::Str(s.to_string());
            let invalid = match call.params.value("with_invalid_paths") {
                Some(Param::Str(s)) => string(s),
                Some(Param::Num(n)) => n.parse::<i64>().map_or_else(|_| string(n), R::Int),
                Some(Param::Null) => R::Nil,
                _ => R::Bool(with_invalid_paths),
            };
            let mut ivars = vec![
                (string("account"), R::ActiveRecord { class: "Account".into(), id: account_id }),
                (string("pattern"), raw_pattern.map_or(R::Nil, string)),
                (string("path_type"), path_type.map_or(R::Nil, string)),
                (string("with_invalid_paths"), invalid),
            ];
            // Psych emits an anchor when the two timestamps share Time.zone.
            for (key, time) in [("after", after), ("before", before)] {
                if call.params.get(key).is_none() {
                    continue;
                }
                let mut value = time.map_or(R::Nil, |t| crate::routes::quizzes::common::time_with_zone_in(&zone, t).into());
                if after.is_some() && before.is_some()
                    && let R::Object { ivars, .. } = &mut value
                    && let Some((_, tz)) = ivars.iter_mut().find(|(k, _)| *k == string("zone"))
                {
                    *tz = if key == "after" { R::Anchor(1, Box::new(tz.clone())) } else { R::Alias(1) };
                }
                ivars.push((string(key), value));
            }
            ivars.push((string("order"), R::Symbol(if desc { "desc" } else { "asc" }.into())));
            let method = PerformableMethod::on_object(
                "CommunicationChannel::BulkActions::ResetBounceCounts", ivars, "reset_bounce_counts!",
            ).sender(canvas_jobs::ruby::Sender::SelfObject);
            let job = RubyJob::PerformableMethod(method);
            let opts = canvas_jobs::ruby::RubyOptions {
                shard_id: canvas_jobs::ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
                ..Default::default()
            };
            {
                let mut conn = pool.acquire().await?;
                canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, call.ctx.clock.now_naive())
                    .await
                    .map_err(Fallback::after_write)?;
            }
            let count = cdb::count_bulk_channels(
                pool,
                &BulkFilter {
                    account_id,
                    kind,
                    after,
                    before,
                    pattern: pattern_owned.as_deref(),
                    path_type,
                    with_invalid_paths,
                    desc,
                    limit: 1000,
                },
            )
            .await
            .map_err(Fallback::after_write)?;
            Ok(call.json(json!({ "scheduled_reset_approximate_count": count })))
        }
    }
}

/// NotificationEndpoint#delete_platform_endpoint after soft deletion.
/// A token may only remove a platform endpoint that it still owns.
pub(crate) async fn delete_platform_endpoint(
    pool: &canvas_db::PgPool,
    ep: &cdb::UserNotificationEndpointRow,
    creds: Option<&super::sns::SnsCreds>,
) -> Result<(), Fallback> {
    let Some(region) = ep.sns_arn.as_deref().and_then(super::sns::arn_region) else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "Aws::Errors::InvalidARNError",
            message: "Aws::Errors::InvalidARNError".into(),
        }));
    };
    let Some(creds) = creds else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'get_endpoint_attributes' for nil".into(),
        }));
    };
    let Some(ref arn) = ep.arn else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "ArgumentError",
            message: "missing required parameter params[:endpoint_arn]".into(),
        }));
    };
    let attrs = match super::sns::get_endpoint_attributes(creds, region, arn).await {
        Ok(a) => a,
        Err(super::sns::SnsCallError::Sns { code, .. }) if code == "NotFound" => return Ok(()),
        Err(super::sns::SnsCallError::Sns { code, message }) => {
            return Err(Fallback::after_write(crate::after_write::DynamicRubyError {
                class: format!("Aws::SNS::Errors::{code}"),
                message,
            }));
        }
        Err(super::sns::SnsCallError::Network(message)) => {
            return Err(Fallback::after_write(crate::after_write::RubyError {
                class: "Seahorse::Client::NetworkingError",
                message,
            }));
        }
        Err(super::sns::SnsCallError::Unexpected(message)) => {
            return Err(Fallback::after_write(crate::after_write::RubyError {
                class: "Aws::SNS::Errors::ServiceError",
                message,
            }));
        }
    };
    let global_at = crate::routes::speedgrader::common::global_id(pool, ep.access_token_id)
        .await
        .map_err(Fallback::after_write)?;
    if attrs.get("CustomUserData").is_some_and(|v| v == &global_at.to_string()) {
        match super::sns::delete_endpoint(creds, region, arn).await {
            Ok(()) => {}
            Err(super::sns::SnsCallError::Sns { code, message }) => {
                return Err(Fallback::after_write(crate::after_write::DynamicRubyError {
                    class: format!("Aws::SNS::Errors::{code}"),
                    message,
                }));
            }
            Err(super::sns::SnsCallError::Network(message)) => {
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "Seahorse::Client::NetworkingError",
                    message,
                }));
            }
            Err(super::sns::SnsCallError::Unexpected(message)) => {
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "Aws::SNS::Errors::ServiceError",
                    message,
                }));
            }
        }
    }
    Ok(())
}
