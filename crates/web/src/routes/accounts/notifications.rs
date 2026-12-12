//! `AccountNotificationsController` API endpoints:
//! `user_index`, `user_index_deprecated`, `show`, `show_deprecated`,
//! `create`, `update`, `user_close_notification`, `user_close_notification_deprecated`.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YVal};
use canvas_db::accounts_ext_rows::{self as edb, AccountNotificationRow, NotificationRoleRow};
use canvas_db::accounts_roles_rows as rdb;
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_jobs::queue::OnConflict;
use canvas_jobs::ruby::{self as rjob, PerformableMethod, RubyJob, RubyOptions};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::{Datelike, Duration, NaiveDateTime};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, accept_language, english, english_account, param_to_bool, require_user,
    resolve_account, status_json, strip_json, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::ctx::Ctx;
use crate::routes::calendar::tz::CalTz;

const VALID_SERVICES: &[&str] = &["account_survey_notifications"];

pub async fn user_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| user_index_inner(call, account_id, None, al)).await
}

pub async fn user_index_deprecated(
    State(app): State<AppState>,
    Path((account_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| {
        user_index_inner(call, account_id, Some(user_id), al)
    })
    .await
}

pub async fn show(
    State(app): State<AppState>,
    Path((_account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| show_inner(call, None, id, al)).await
}

pub async fn show_deprecated(
    State(app): State<AppState>,
    Path((_account_id, user_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| show_inner(call, Some(user_id), id, al)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| create_inner(call, account_id, al, None, true)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| update_inner(call, account_id, id, al, None)).await
}

pub async fn web_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let headers = req.headers().clone();
    let path_json = req.uri().path().ends_with(".json");
    api::serve_json(app, req, move |call| {
        create_inner(call, account_id, al, Some(headers), path_json)
    })
    .await
}

pub async fn web_update(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        update_inner(call, account_id, id, al, Some(headers))
    })
    .await
}

pub async fn web_destroy(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        web_destroy_inner(call, account_id, id, al, headers)
    })
    .await
}

pub async fn web_post_member(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase);
        match method.as_deref() {
            Some("put" | "patch") => update_inner(call, account_id, id, al, Some(headers)).await,
            Some("delete") => web_destroy_inner(call, account_id, id, al, headers).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

pub async fn user_close_notification(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| user_close_inner(call, account_id, None, id, al)).await
}

pub async fn user_close_notification_deprecated(
    State(app): State<AppState>,
    Path((account_id, user_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| {
        user_close_inner(call, account_id, Some(user_id), id, al)
    })
    .await
}

async fn user_index_inner(
    call: Call,
    account_id: String,
    user_id_param: Option<String>,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    if let Some(uid_raw) = user_id_param {
        if let Some(resp) = check_user_param(&call, &uid_raw, me)? {
            return Ok(resp);
        }
    }

    let include_near_past = param_to_bool(call.params.value("include_past"))?;
    let show_is_closed = param_to_bool(call.params.value("show_is_closed"))?;
    let include_all = param_to_bool(call.params.value("include_all"))?;
    let pool = call.ctx.app.db.default_pool();

    let (notifications, display_author) = if include_all {
        let account = match resolve_account(&call, &account_id).await? {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };
        english_account(&call, account.id).await?;
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        if !perm
            .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_alerts"))
            .await?
        {
            return Ok(unauthorized(&call));
        }
        let list = notifications_for_account(&call.ctx, &account, None, false, true).await?;
        (list, true)
    } else {
        let domain_root = adb::find_account(pool, call.ctx.domain_root_account.id)
            .await?
            .ok_or(Fallback("missing domain root account"))?;
        let list =
            notifications_for_user_and_account(&call.ctx, me, &domain_root, include_near_past).await?;
        (list, false)
    };

    let notif_ids: Vec<i64> = notifications.iter().map(|n| n.id).collect();
    let role_rows = edb::load_notification_roles(pool, &notif_ids).await?;
    let mut roles_by_notif: HashMap<i64, Vec<NotificationRoleRow>> = HashMap::new();
    for r in role_rows {
        roles_by_notif.entry(r.account_notification_id).or_default().push(r);
    }

    let closed_ids: HashSet<i64> = if show_is_closed {
        load_closed_notification_ids(pool, me).await?.into_iter().collect()
    } else {
        HashSet::new()
    };

    let mut out = Vec::with_capacity(notifications.len());
    for n in &notifications {
        let roles = roles_by_notif.get(&n.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut obj = notification_json(n, roles, display_author);
        if show_is_closed {
            obj.insert("closed".into(), closed_ids.contains(&n.id).into());
        }
        out.push(Value::Object(obj));
    }

    Ok(call.json(Value::Array(out)))
}

async fn show_inner(
    call: Call,
    user_id_param: Option<String>,
    id_raw: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    if let Some(uid_raw) = user_id_param {
        if let Some(resp) = check_user_param(&call, &uid_raw, me)? {
            return Ok(resp);
        }
    }
    let Some(nid) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let domain_root = adb::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("missing domain root account"))?;
    let notifications = notifications_for_user_and_account(&call.ctx, me, &domain_root, false).await?;

    let Some(target) = edb::find_active_notification(pool, nid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !notifications.iter().any(|n| n.id == target.id) {
        return Ok(unauthorized(&call));
    }
    let roles = edb::load_notification_roles(pool, &[target.id]).await?;
    Ok(call.json(Value::Object(notification_json(&target, &roles, false))))
}

async fn create_inner(
    call: Call,
    account_id: String,
    al: Option<String>,
    web_headers: Option<HeaderMap>,
    path_json: bool,
) -> Outcome {
    english(&call, al.as_deref()).await?;
    let is_api = web_headers.is_none();
    let is_json = is_api
        || path_json
        || web_headers
            .as_ref()
            .is_some_and(|h| wants_json(h, &account_id, &call));

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => {
            if is_api {
                return Ok(r);
            }
            return Err(Fallback::not_found_for(call.ctx.login.as_ref()));
        }
    };
    english_account(&call, account.id).await?;

    if let Some(r) = require_user(&call)? {
        if is_json {
            return Ok(r);
        }
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_alerts"))
        .await?
    {
        if is_json {
            return Ok(unauthorized(&call));
        }
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Account", account.id, None) }));
    }

    let an_map = match call.params.require("account_notification") {
        Ok(Param::Hash(h)) => h,
        Ok(p) => return Err(super::no_permit(p)),
        Err(e) if is_api => return Ok(call.error(e)),
        Err(_) => {
            return Err(Fallback::parameter_missing_at(
                crate::page::error_pages::ErrorAt::new("Account", account.id, None),
            ));
        }
    };

    let subject = an_map.get("subject").and_then(Param::text).unwrap_or("").to_string();
    let raw_message = an_map.get("message").and_then(Param::text).unwrap_or("");
    let message = sanitize_notification_message(&call, raw_message).await?;
    let associations = plan_notification_associations(&call, &message, None, account_root_id(&account)).await?;
    let icon = an_map
        .get("icon")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .unwrap_or("warning")
        .to_string();
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let start_at = parse_datetime_opt(&zone, an_map.get("start_at").and_then(Param::text), now);
    let end_at = parse_datetime_opt(&zone, an_map.get("end_at").and_then(Param::text), now);
    let required_account_service = an_map
        .get("required_account_service")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let months_in_display_cycle = parse_opt_i32(an_map.get("months_in_display_cycle"))?;
    let domain_specific = param_to_bool(an_map.get("domain_specific"))?;
    let send_message = param_to_bool(an_map.get("send_message"))?;

    let is_site_admin = perm.ask(|p| p.site_admin() == AccountId(account.id)).await?;
    let mut errors: Map<String, Value> = Map::new();
    validate_notification(
        &subject,
        an_map.get("message").is_some().then_some(message.as_str()),
        start_at,
        end_at,
        required_account_service.as_deref(),
        months_in_display_cycle,
        send_message,
        is_site_admin,
        &mut errors,
    );
    if !errors.is_empty() {
        if !is_json {
            let target = format!("{}/accounts/{}/settings#tab-announcements", call.origin, account.id);
            return Ok(redirect_with_flash(
                &call,
                web_headers.as_ref().unwrap(),
                &target,
                "error",
                "Announcement creation failed",
            ));
        }
        return Ok(status_json(&call, StatusCode::BAD_REQUEST, json!({ "errors": Value::Object(errors) })));
    }
    let start_at = start_at.unwrap();
    let end_at = end_at.unwrap();

    let pool = call.ctx.app.db.default_pool();
    if start_at <= now
        && edb::has_observer_alert_thresholds_for_announcement(pool, account.id).await?
    {
        return Err(Fallback("account_notification observer alerts"));
    }

    let role_ids =
        resolve_notification_roles(pool, &account, call.params.value("account_notification_roles"))
            .await?;
    let created = edb::insert_notification(
        pool,
        &edb::CreateNotificationArgs {
            account_id: account.id,
            user_id: me,
            subject,
            message,
            icon,
            start_at,
            end_at,
            required_account_service,
            months_in_display_cycle,
            domain_specific,
            send_message,
        },
        &role_ids,
        now,
    )
    .await?;
    associations.apply(&crate::user_content::Req::from(&call), created.id).await?;

    enqueue_notification_jobs(pool, created.id, start_at, send_message, None, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    if !is_json {
        let target = format!("{}/accounts/{}/settings#tab-announcements", call.origin, account.id);
        return Ok(redirect_with_flash(
            &call,
            web_headers.as_ref().unwrap(),
            &target,
            "notice",
            "Announcement successfully created",
        ));
    }
    if !is_api {
        return Ok(call.json(ar_notification_json(&created)));
    }
    let roles = edb::load_notification_roles(pool, &[created.id]).await?;
    Ok(call.json(Value::Object(notification_json(&created, &roles, false))))
}

async fn update_inner(
    call: Call,
    account_id: String,
    id_raw: String,
    al: Option<String>,
    web_headers: Option<HeaderMap>,
) -> Outcome {
    english(&call, al.as_deref()).await?;
    let is_api = web_headers.is_none();
    let is_json = is_api
        || web_headers
            .as_ref()
            .is_some_and(|h| wants_json(h, &id_raw, &call));

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => {
            if is_api {
                return Ok(r);
            }
            return Err(Fallback::not_found_for(call.ctx.login.as_ref()));
        }
    };
    english_account(&call, account.id).await?;

    if let Some(r) = require_user(&call)? {
        if is_json {
            return Ok(r);
        }
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_alerts"))
        .await?
    {
        if is_json {
            return Ok(unauthorized(&call));
        }
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Account", account.id, None) }));
    }

    let Some(nid) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Account", account.id, None)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = edb::find_account_notification(pool, account.id, nid).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Account", account.id, None)));
    };
    let an_map = match call.params.require("account_notification") {
        Ok(Param::Hash(h)) => h,
        Ok(p) => return Err(super::no_permit(p)),
        Err(e) if is_api => return Ok(call.error(e)),
        Err(_) => {
            return Err(Fallback::parameter_missing_at(
                crate::page::error_pages::ErrorAt::new("Account", account.id, None),
            ));
        }
    };

    let now = call.ctx.clock.now_naive();
    let subject = match an_map.get("subject") {
        Some(p) => p.text().unwrap_or("").to_string(),
        None => existing.subject.clone().unwrap_or_default(),
    };
    // `account_notification_params` always assigns `message`: nil when absent
    let message_param = an_map.get("message").is_some();
    let message = match an_map.get("message") {
        Some(p) => sanitize_notification_message(&call, p.text().unwrap_or("")).await?,
        None => String::new(),
    };
    let icon = match an_map.get("icon") {
        Some(p) => p.text().unwrap_or("").to_string(),
        None => existing.icon.clone().unwrap_or_else(|| "warning".into()),
    };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let start_at = match an_map.get("start_at") {
        Some(p) => parse_datetime_opt(&zone, p.text(), now),
        None => Some(existing.start_at),
    };
    let end_at = match an_map.get("end_at") {
        Some(p) => parse_datetime_opt(&zone, p.text(), now),
        None => Some(existing.end_at),
    };
    let required_account_service = match an_map.get("required_account_service") {
        Some(p) => p.text().filter(|s| !s.is_empty()).map(str::to_string),
        None => existing.required_account_service.clone(),
    };
    let months_in_display_cycle = match an_map.get("months_in_display_cycle") {
        Some(p) => parse_opt_i32(Some(p))?,
        None => existing.months_in_display_cycle,
    };
    let domain_specific = match an_map.get("domain_specific") {
        Some(p) => param_to_bool(Some(p))?,
        None => existing.domain_specific,
    };
    let send_message = match an_map.get("send_message") {
        Some(p) => param_to_bool(Some(p))?,
        None => existing.send_message,
    };
    let messages_sent_at = if an_map.get("send_message").is_some() && send_message {
        None
    } else {
        existing.messages_sent_at
    };

    let is_site_admin = perm.ask(|p| p.site_admin() == AccountId(account.id)).await?;
    let mut errors: Map<String, Value> = Map::new();
    validate_notification(
        &subject,
        message_param.then_some(message.as_str()),
        start_at,
        end_at,
        required_account_service.as_deref(),
        months_in_display_cycle,
        send_message,
        is_site_admin,
        &mut errors,
    );
    if !errors.is_empty() {
        if !is_json {
            let target = format!("{}/accounts/{}/settings#tab-announcements", call.origin, account.id);
            return Ok(redirect_with_flash(
                &call,
                web_headers.as_ref().unwrap(),
                &target,
                "error",
                "Announcement update failed",
            ));
        }
        return Ok(status_json(&call, StatusCode::BAD_REQUEST, json!({ "errors": Value::Object(errors) })));
    }
    let start_at = start_at.unwrap();
    let end_at = end_at.unwrap();

    if start_at <= now
        && edb::has_observer_alert_thresholds_for_announcement(pool, account.id).await?
    {
        return Err(Fallback("account_notification observer alerts"));
    }

    let existing_roles = edb::load_notification_roles(pool, &[existing.id]).await?;
    let existing_rids: Vec<Option<i64>> = existing_roles.iter().map(|r| r.role_id).collect();
    let requested_rids =
        resolve_notification_roles(pool, &account, call.params.value("account_notification_roles"))
            .await?;

    let new_rids: Vec<Option<i64>> = requested_rids
        .iter()
        .copied()
        .filter(|r| !existing_rids.contains(r))
        .collect();
    let remove_rids: Vec<Option<i64>> = existing_rids
        .iter()
        .copied()
        .filter(|r| !requested_rids.contains(r))
        .collect();

    let associations = if existing.message.as_deref() != Some(message.as_str()) {
        Some(plan_notification_associations(&call, &message, Some(existing.id), account_root_id(&account)).await?)
    } else {
        None
    };
    let updated = edb::update_notification(
        pool,
        &edb::UpdateNotificationArgs {
            id: existing.id,
            account_id: account.id,
            subject,
            message,
            icon,
            start_at,
            end_at,
            required_account_service,
            months_in_display_cycle,
            domain_specific,
            send_message,
            messages_sent_at,
        },
        &new_rids,
        &remove_rids,
        now,
    )
    .await?;
    if let Some(a) = &associations {
        a.apply(&crate::user_content::Req::from(&call), existing.id).await?;
    }

    enqueue_notification_jobs(pool, updated.id, start_at, send_message, messages_sent_at, now).await.map_err(crate::api::Fallback::after_write)?;

    if !is_json {
        let target = format!("{}/accounts/{}/settings#tab-announcements", call.origin, account.id);
        return Ok(redirect_with_flash(
            &call,
            web_headers.as_ref().unwrap(),
            &target,
            "notice",
            "Announcement successfully updated",
        ));
    }
    let roles = edb::load_notification_roles(pool, &[updated.id]).await?;
    Ok(call.json(Value::Object(notification_json(&updated, &roles, false))))
}

async fn web_destroy_inner(
    call: Call,
    account_id: String,
    id_raw: String,
    al: Option<String>,
    headers: HeaderMap,
) -> Outcome {
    english(&call, al.as_deref()).await?;
    let is_json = wants_json(&headers, &id_raw, &call);
    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        // the web route: Rails' 404 (or login) in any format
        Err(_) => return Err(Fallback::not_found_for(call.ctx.login.as_ref())),
    };
    english_account(&call, account.id).await?;
    if let Some(r) = require_user(&call)? {
        if is_json {
            return Ok(r);
        }
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_alerts"))
        .await?
    {
        if is_json {
            return Ok(unauthorized(&call));
        }
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Account", account.id, None) }));
    }
    let Some(nid) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Account", account.id, None)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(mut notif) = edb::find_active_notification(pool, nid).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Account", account.id, None)));
    };
    let now = call.ctx.clock.now_naive();
    edb::soft_delete_notification(pool, notif.id, notif.account_id, now).await?;
    notif.workflow_state = "deleted".into();
    notif.updated_at = Some(now);
    if !is_json {
        let target = format!("{}/accounts/{}/settings#tab-announcements", call.origin, account.id);
        return Ok(redirect_with_flash(
            &call,
            &headers,
            &target,
            "message",
            "Announcement successfully deleted",
        ));
    }
    Ok(call.json(ar_notification_json(&notif)))
}

async fn user_close_inner(
    call: Call,
    account_id: String,
    user_id_param: Option<String>,
    id_raw: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    if let Some(uid_raw) = user_id_param {
        if let Some(resp) = check_user_param(&call, &uid_raw, me)? {
            return Ok(resp);
        }
    }
    let Some(nid) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(notif) = edb::find_active_notification(pool, nid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let roles = edb::load_notification_roles(pool, &[notif.id]).await?;
    let remove = param_to_bool(call.params.value("remove"))?;
    let now = call.ctx.clock.now_naive();

    if remove {
        let account = match resolve_account(&call, &account_id).await? {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        if !perm
            .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_alerts"))
            .await?
        {
            return Ok(unauthorized(&call));
        }
        edb::soft_delete_notification(pool, notif.id, notif.account_id, now).await?;
    } else {
        add_closed_notification_id(pool, me, notif.id, now).await.map_err(Fallback::after_write)?;
    }

    Ok(call.json(Value::Object(notification_json(&notif, &roles, false))))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn check_user_param(call: &Call, raw: &str, me: i64) -> Result<Option<Response>, Fallback> {
    let raw = strip_json(raw);
    if raw == "self" {
        return Ok(None);
    }
    let Some(gid) = GlobalId::parse(raw) else {
        return Ok(Some(call.error(ApiError::NotFound)));
    };
    if gid.0 != me {
        return Ok(Some(call.error(ApiError::NotFound)));
    }
    Ok(None)
}

fn wants_json(headers: &HeaderMap, raw_tail: &str, call: &Call) -> bool {
    if raw_tail.ends_with(".json") || call.params.get("format") == Some("json") {
        return true;
    }
    let Some(accept) = crate::api::format::negotiated_accept(headers) else {
        return false;
    };
    let mut best_json: Option<f32> = None;
    let mut best_html: Option<f32> = None;
    for part in accept.split(',') {
        let mut pieces = part.split(';').map(str::trim);
        let mime = pieces.next().unwrap_or("").to_ascii_lowercase();
        let mut q = 1.0_f32;
        for param in pieces {
            if let Some(qv) = param.strip_prefix("q=") {
                if let Ok(parsed) = qv.trim().parse::<f32>() {
                    q = parsed;
                }
            }
        }
        if mime == "application/json" || mime == "text/json" {
            best_json = Some(best_json.map_or(q, |prev| prev.max(q)));
        } else if mime == "text/html" || mime == "application/xhtml+xml" {
            best_html = Some(best_html.map_or(q, |prev| prev.max(q)));
        }
    }
    match (best_json, best_html) {
        (Some(jq), Some(hq)) => jq > hq,
        (Some(jq), None) => jq > 0.0,
        _ => false,
    }
}

fn redirect_with_flash(
    call: &Call,
    headers: &HeaderMap,
    target: &str,
    flash_key: &str,
    flash_msg: &str,
) -> Response {
    let mut res = crate::redirect::found(target);
    {
        let cookie_key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers(
            cookie_key, headers, now_ts,
        );
        let flash = crate::routes::auth::session_cookie::marshal_hash(vec![
            (
                "discard",
                crate::routes::auth::session_cookie::SessionVal::Array(Vec::new()),
            ),
            (
                "flashes",
                crate::routes::auth::session_cookie::marshal_hash(vec![(
                    flash_key,
                    crate::routes::auth::session_cookie::SessionVal::Str(
                        flash_msg.as_bytes().to_vec(),
                        canvas_core::marshal::Encoding::Utf8,
                    ),
                )]),
            ),
        ]);
        sess.set("flash", flash);
        let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);
        res.headers_mut().append(header::SET_COOKIE, sess_cookie);
    }
    res
}

/// `process_incoming_html_content(message)`, then `sanitize_field :message`.
async fn sanitize_notification_message(call: &Call, msg: &str) -> Result<String, Fallback> {
    let html = crate::user_content::process_incoming(&crate::user_content::Req::from(call), msg).await?;
    crate::user_content::sanitize(&html)
}

/// `LinkedAttachmentHandler` for the notification's `message`.
async fn plan_notification_associations(
    call: &Call,
    message: &str,
    id: Option<i64>,
    root_account_id: i64,
) -> Result<crate::user_content::Associations, Fallback> {
    let owner = crate::user_content::Owner {
        class: "AccountNotification",
        id,
        context: None,
        root_account_id: Some(root_account_id),
        concern: None,
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    crate::user_content::plan_associations(&crate::user_content::Req::from(call), Some(message), &owner, me).await
}

async fn enqueue_notification_jobs(
    pool: &canvas_db::PgPool,
    notif_id: i64,
    start_at: NaiveDateTime,
    send_message: bool,
    messages_sent_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let need_alert_job = start_at > now;
    let need_broadcast_job = send_message && messages_sent_at.is_none();
    if !need_alert_job && !need_broadcast_job {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let global_id = if default_shard == 0 {
        notif_id
    } else {
        default_shard * 10_000_000_000_000 + notif_id
    };
    let mut conn = pool.acquire().await.map_err(|_| Fallback("db acquire"))?;
    if need_alert_job {
        let pm = PerformableMethod::on_record("AccountNotification", notif_id, "create_alert")
            .sender(rjob::Sender::SelfObject);
        let opts = RubyOptions {
            run_at: Some(start_at),
            singleton: Some(format!("create_notification_alert:{global_id}")),
            on_conflict: Some(OnConflict::Overwrite),
            shard_id: rjob::shard_id_from_default(default_shard),
            ..Default::default()
        };
        rjob::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if need_broadcast_job {
        let pm =
            PerformableMethod::on_record("AccountNotification", notif_id, "broadcast_messages")
                .sender(rjob::Sender::SelfObject);
        let opts = RubyOptions {
            run_at: Some(start_at),
            singleton: Some(format!("account_notification_broadcast_messages:{global_id}")),
            on_conflict: Some(OnConflict::Overwrite),
            shard_id: rjob::shard_id_from_default(default_shard),
            ..Default::default()
        };
        rjob::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

fn ar_notification_json(n: &AccountNotificationRow) -> Value {
    json!({
        "account_notification": {
            "id": n.id,
            "subject": n.subject,
            "icon": n.icon,
            "message": n.message,
            "account_id": n.account_id,
            "user_id": n.user_id,
            "start_at": format_iso8601(n.start_at),
            "end_at": format_iso8601(n.end_at),
            "created_at": n.created_at.map(format_iso8601),
            "updated_at": n.updated_at.map(format_iso8601),
            "required_account_service": n.required_account_service,
            "months_in_display_cycle": n.months_in_display_cycle,
            "domain_specific": n.domain_specific,
            "send_message": n.send_message,
            "messages_sent_at": n.messages_sent_at.map(format_iso8601),
            "workflow_state": n.workflow_state,
        }
    })
}

/// `start_at=`/`end_at=` with a string: the time-zone-aware attribute cast.
fn parse_datetime_opt(zone: &CalTz, raw: Option<&str>, now: NaiveDateTime) -> Option<NaiveDateTime> {
    raw.and_then(|s| crate::time_parse::ar_cast(zone, s, now))
}

fn parse_opt_i32(p: Option<&Param>) -> Result<Option<i32>, Fallback> {
    let Some(p) = p else {
        return Ok(None);
    };
    if matches!(p, Param::Null) {
        return Ok(None);
    }
    let Some(t) = p.text().map(str::trim) else {
        return Err(Fallback("non-scalar months_in_display_cycle"));
    };
    if t.is_empty() {
        return Ok(None);
    }
    t.parse::<i32>()
        .map(Some)
        .map_err(|_| Fallback("non-integer months_in_display_cycle"))
}

#[allow(clippy::too_many_arguments)]
fn validate_notification(
    subject: &str,
    message: Option<&str>,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
    required_service: Option<&str>,
    months: Option<i32>,
    send_message: bool,
    is_site_admin: bool,
    errors: &mut Map<String, Value>,
) {
    let mut add = |field: &str, err_type: &str, msg: &str| {
        let arr = errors
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(v) = arr {
            v.push(json!({ "attribute": field, "type": err_type, "message": msg }));
        }
    };
    if start_at.is_none() {
        add("start_at", "blank", "can't be blank");
    }
    if end_at.is_none() {
        add("end_at", "blank", "can't be blank");
    }
    if subject.trim().is_empty() {
        add("subject", "blank", "can't be blank");
    } else if subject.chars().count() > 255 {
        add("subject", "too_long", "is too long (maximum is 255 characters)");
    }
    // `presence`, then `length: {maximum:, allow_blank: false}` (an implied
    // minimum of 1; a nil value fails both bounds)
    match message {
        None => {
            add("message", "blank", "can't be blank");
            add("message", "too_short", "is too short (minimum is 1 character)");
            add("message", "too_long", "is too long (maximum is 65,535 characters)");
        }
        Some(m) => {
            if m.trim().is_empty() {
                add("message", "blank", "can't be blank");
            }
            if m.is_empty() {
                add("message", "too_short", "is too short (minimum is 1 character)");
            }
        }
    }
    if let (Some(s), Some(e)) = (start_at, end_at) {
        if e < s {
            add("end_at", "Account notification end time precedes start time", "Account notification end time precedes start time");
        }
    }
    if send_message && is_site_admin {
        add("send_message", "Cannot send messages for site admin accounts", "Cannot send messages for site admin accounts");
    }
    if let Some(svc) = required_service {
        if !VALID_SERVICES.contains(&svc) {
            add("required_account_service", "inclusion", "is not included in the list");
        }
    }
    if let Some(m) = months {
        if !(1..=48).contains(&m) {
            add("months_in_display_cycle", "inclusion", "is not included in the list");
        }
    }
}

async fn resolve_notification_roles(
    pool: &canvas_db::PgPool,
    account: &AccountRow,
    param: Option<&Param>,
) -> Result<Vec<Option<i64>>, Fallback> {
    let Some(param) = param else {
        return Ok(Vec::new());
    };
    let items: Vec<Option<String>> = match param {
        Param::List(list) => list
            .iter()
            .map(|p| match p {
                Param::Null => None,
                other => other.text().map(str::to_string),
            })
            .collect(),
        Param::Null => return Ok(Vec::new()),
        other => vec![other.text().map(str::to_string)],
    };

    let root_id = account.resolved_root_account_id();
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let built_ins = rdb::built_in_roles(pool, root_id).await?;

    let mut out: Vec<Option<i64>> = Vec::new();
    for item in items {
        let Some(raw) = item else {
            if !out.contains(&None) {
                out.push(None);
            }
            continue;
        };
        if raw == "NilEnrollment" {
            if !out.contains(&None) {
                out.push(None);
            }
            continue;
        }
        let mut found: Option<rdb::RoleRow> = None;
        if let Some(gid) = GlobalId::parse(&raw) {
            if let Some(r) = rdb::find_role_by_id(pool, gid.0).await? {
                if r.workflow_state != "deleted"
                    && (r.is_built_in() || r.account_id.is_some_and(|a| chain_ids.contains(&a)))
                {
                    found = Some(r);
                }
            }
        }
        if found.is_none() {
            if let Some(b) = built_ins.iter().find(|r| r.name == raw) {
                found = Some(b.clone());
            } else {
                let custom = rdb::find_custom_roles_by_name(pool, &chain_ids, &raw).await?;
                found = custom.into_iter().find(|r| r.workflow_state == "active");
            }
        }
        if let Some(r) = found {
            let target_id = if r.is_built_in() && r.root_account_id != root_id {
                built_ins
                    .iter()
                    .find(|b| b.name == r.name)
                    .map(|b| b.id)
                    .unwrap_or(r.id)
            } else {
                r.id
            };
            if !out.contains(&Some(target_id)) {
                out.push(Some(target_id));
            }
        }
    }
    Ok(out)
}

async fn notifications_for_account(
    ctx: &Ctx,
    root_account: &AccountRow,
    all_visible_account_ids: Option<&[i64]>,
    include_near_past: bool,
    include_all: bool,
) -> Result<Vec<AccountNotificationRow>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|s| s.id);

    let mut account_ids: Vec<i64> = adb::account_chain(pool, root_account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    if let Some(sa) = site_admin {
        if !account_ids.contains(&sa) {
            account_ids.push(sa);
        }
    }
    if let Some(extra) = all_visible_account_ids {
        for &id in extra {
            if !account_ids.contains(&id) {
                account_ids.push(id);
            }
        }
    }

    let now = ctx.clock.now_naive();
    let start_at_max = if include_near_past {
        now
    } else {
        now.date().and_hms_opt(23, 59, 59).unwrap()
    };
    let end_at_min = if include_near_past {
        (now - Duration::days(125)).date().and_hms_opt(0, 0, 0).unwrap()
    } else {
        now.date().and_hms_opt(0, 0, 0).unwrap()
    };

    let mut rows = edb::load_notifications_for_accounts(
        pool,
        &account_ids,
        root_account.resolved_root_account_id(),
        include_all,
        start_at_max,
        end_at_min,
    )
    .await?;

    let allowed_services = parse_allowed_services(root_account.allowed_services.as_deref());
    rows.retain(|n| match &n.required_account_service {
        None => true,
        Some(svc) => allowed_services.contains(svc),
    });

    if !include_near_past && !include_all {
        rows.retain(|n| now >= n.start_at && now <= n.end_at);
    } else if include_near_past && !include_all {
        let four_months_ago = subtract_months(now, 4);
        rows.retain(|n| {
            n.start_at <= now && n.end_at >= four_months_ago.date().and_hms_opt(0, 0, 0).unwrap()
        });
    }

    Ok(rows)
}

/// `AccountNotification.for_user_and_account(user, root_account)`.
pub(crate) async fn notifications_for_user_and_account(
    ctx: &Ctx,
    user_id: i64,
    root_account: &AccountRow,
    include_near_past: bool,
) -> Result<Vec<AccountNotificationRow>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|s| s.id);
    let is_site_admin = site_admin_id == Some(root_account.id);

    let enrollments = edb::user_active_or_pending_enrollment_contexts(pool, user_id).await?;
    let account_users = edb::user_active_account_roles(pool, user_id).await?;

    let mut current = if is_site_admin {
        notifications_for_account(ctx, root_account, None, include_near_past, false).await?
    } else {
        let mut seed_ids: Vec<i64> = Vec::new();
        for e in &enrollments {
            if !seed_ids.contains(&e.course_account_id) {
                seed_ids.push(e.course_account_id);
            }
            if !seed_ids.contains(&e.course_root_account_id) {
                seed_ids.push(e.course_root_account_id);
            }
        }
        for au in &account_users {
            if !seed_ids.contains(&au.account_id) {
                seed_ids.push(au.account_id);
            }
        }
        let mut all_visible: Vec<i64> = Vec::new();
        for sid in seed_ids {
            for a in adb::account_chain(pool, sid).await? {
                if !all_visible.contains(&a.id) {
                    all_visible.push(a.id);
                }
            }
        }
        notifications_for_account(ctx, root_account, Some(&all_visible), include_near_past, false)
            .await?
    };

    if current.is_empty() {
        return Ok(current);
    }

    let notif_ids: Vec<i64> = current.iter().map(|n| n.id).collect();
    let role_rows = edb::load_notification_roles(pool, &notif_ids).await?;
    let mut roles_by_notif: HashMap<i64, Vec<NotificationRoleRow>> = HashMap::new();
    for r in role_rows {
        roles_by_notif.entry(r.account_notification_id).or_default().push(r);
    }

    let mut all_role_ids: Vec<i64> = enrollments.iter().map(|e| e.role_id).collect();
    all_role_ids.extend(account_users.iter().map(|au| au.role_id));
    all_role_ids.sort_unstable();
    all_role_ids.dedup();
    let role_map: HashMap<i64, edb::SimpleRoleRow> =
        edb::find_simple_roles_by_ids(pool, &all_role_ids)
            .await?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();

    let mut sub_account_cache: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut filtered = Vec::with_capacity(current.len());
    for ann in current {
        let ann_roles = roles_by_notif.get(&ann.id).map(Vec::as_slice).unwrap_or(&[]);
        if !ann_roles.is_empty() {
            let ann_is_site_admin = site_admin_id == Some(ann.account_id);
            let ann_is_root = ann.account_root_account_id.is_none_or(|id| id == 0);
            let ann_root = match ann.account_root_account_id {
                Some(r) if r != 0 => r,
                _ => ann.account_id,
            };

            let sub_set = if !ann_is_root {
                if let Some(s) = sub_account_cache.get(&ann.account_id) {
                    Some(s.clone())
                } else {
                    let mut subs = adb::all_sub_accounts_recursive_ids(pool, ann.account_id).await?;
                    subs.push(ann.account_id);
                    let set: HashSet<i64> = subs.into_iter().collect();
                    sub_account_cache.insert(ann.account_id, set.clone());
                    Some(set)
                }
            } else {
                None
            };

            let mut user_match_keys: HashSet<Option<String>> = HashSet::new();
            let mut has_any_enrollment = false;
            for e in &enrollments {
                let in_scope = if ann_is_site_admin {
                    true
                } else if ann_is_root {
                    e.course_root_account_id == ann_root
                } else {
                    e.course_root_account_id == ann_root
                        && sub_set.as_ref().is_some_and(|s| s.contains(&e.course_account_id))
                };
                if in_scope {
                    has_any_enrollment = true;
                    if let Some(r) = role_map.get(&e.role_id) {
                        user_match_keys.insert(Some(simple_role_match_key(r)));
                    }
                }
            }
            if !has_any_enrollment {
                user_match_keys.insert(None);
            }
            for au in &account_users {
                if ann_is_site_admin || au.root_account_id == ann_root {
                    if let Some(r) = role_map.get(&au.role_id) {
                        user_match_keys.insert(Some(simple_role_match_key(r)));
                    }
                }
            }

            let matched = ann_roles.iter().any(|ar| {
                let key = match (ar.role_id, &ar.role_name) {
                    (None, _) => None,
                    (Some(_), Some(name)) if is_built_in_role_name(name) => {
                        Some(format!("builtin:{name}"))
                    }
                    (Some(rid), _) => Some(format!("id:{rid}")),
                };
                user_match_keys.contains(&key)
            });
            if !matched {
                continue;
            }
        }
        filtered.push(ann);
    }
    current = filtered;

    if !include_near_past {
        let closed = load_closed_notification_ids(pool, user_id).await?;
        if !closed.is_empty() {
            let current_ids: HashSet<i64> = current.iter().map(|n| n.id).collect();
            let stale = closed.iter().any(|id| !current_ids.contains(id));
            if stale {
                let kept: Vec<i64> = closed
                    .iter()
                    .copied()
                    .filter(|id| current_ids.contains(id))
                    .collect();
                save_closed_notification_ids(pool, user_id, &kept, ctx.clock.now_naive())
                    .await?;
            }
            let closed_set: HashSet<i64> = closed.into_iter().collect();
            current.retain(|n| !closed_set.contains(&n.id));
        }
    }

    let now = ctx.clock.now_naive();
    let month = (now.year() - 1970) * 12 + now.month0() as i32;
    current.retain(|ann| {
        ann.months_in_display_cycle.is_none_or(|period| {
            period > 0 && user_id.rem_euclid(i64::from(period)) == i64::from(display_cohort(month, period))
        })
    });

    if current
        .iter()
        .any(|a| a.required_account_service.as_deref() == Some("account_survey_notifications"))
    {
        let include_students = root_account
            .settings
            .as_deref()
            .and_then(|s| yaml::decode(s).ok())
            .and_then(|v| {
                v.get("include_students_in_global_survey")
                    .and_then(|inner| inner.get("value"))
                    .and_then(YVal::as_bool)
            })
            .unwrap_or(false);
        if !include_students {
            let mut types: Vec<&str> = enrollments.iter().map(|e| e.enrollment_type.as_str()).collect();
            types.sort_unstable();
            types.dedup();
            if types == ["StudentEnrollment"] {
                current.retain(|a| {
                    a.required_account_service.as_deref() != Some("account_survey_notifications")
                });
            }
        }
    }

    current.sort_by(|a, b| a.end_at.cmp(&b.end_at));
    current.reverse();
    Ok(current)
}

/// AccountNotification.display_for_user? rotates the cohort monthly.
/// Random.new(period_number).rand(period) uses MT19937 seeded with one
/// word and rejection sampling of the low bits. Periods are 1..=48.
fn display_cohort(month: i32, period: i32) -> i32 {
    if period == 1 {
        return 0;
    }
    let mut state = [0u32; 624];
    state[0] = (month / period).unsigned_abs();
    for i in 1..624 {
        let prev = state[i - 1];
        state[i] = (prev ^ (prev >> 30)).wrapping_mul(1812433253).wrapping_add(i as u32);
    }
    let mask = (period as u32).next_power_of_two() - 1;
    for i in (0..624).cycle() {
        let joined = (state[i] & 0x80000000) | (state[(i + 1) % 624] & 0x7fffffff);
        let twist = if joined & 1 == 1 { 0x9908b0df } else { 0 };
        state[i] = state[(i + 397) % 624] ^ (joined >> 1) ^ twist;
        let mut y = state[i];
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c5680;
        y ^= (y << 15) & 0xefc60000;
        y ^= y >> 18;
        let value = (y & mask) as i32;
        if value < period {
            return (value + month % period) % period;
        }
    }
    unreachable!()
}

#[test]
fn display_cohort_matches_ruby_for_all_allowed_periods() {
    // December 2026, months since January 1970.
    let cohorts: Vec<_> = (1..=48).map(|period| display_cohort(683, period)).collect();
    assert_eq!(cohorts, [
        0, 0, 2, 1, 4, 4, 6, 5, 7, 5, 3, 4, 12, 11, 4, 1, 9, 14, 8, 4, 1, 19, 14, 12,
        2, 2, 12, 13, 6, 14, 22, 20, 16, 29, 12, 18, 36, 14, 35, 18, 32, 10, 3, 31, 16, 36, 21, 6,
    ]);
}

fn simple_role_match_key(r: &edb::SimpleRoleRow) -> String {
    if r.workflow_state == "built_in" {
        format!("builtin:{}", r.name)
    } else {
        format!("id:{}", r.id)
    }
}

fn is_built_in_role_name(name: &str) -> bool {
    matches!(
        name,
        "AccountAdmin"
            | "StudentEnrollment"
            | "TeacherEnrollment"
            | "TaEnrollment"
            | "ObserverEnrollment"
            | "DesignerEnrollment"
            | "StudentViewEnrollment"
            | "RootAccountAdmin"
    )
}

fn parse_allowed_services(raw: Option<&str>) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(s) = raw else { return out };
    for part in s.split(',') {
        let trimmed = part.trim().trim_start_matches('+').trim_start_matches('-');
        if !trimmed.is_empty() && !part.trim().starts_with('-') {
            out.insert(trimmed.to_string());
        }
    }
    out
}

fn subtract_months(dt: NaiveDateTime, months: u32) -> NaiveDateTime {
    let total_months = dt.year() * 12 + (dt.month() as i32 - 1) - months as i32;
    let y = total_months.div_euclid(12);
    let m = (total_months.rem_euclid(12) + 1) as u32;
    let d = dt.day().min(28);
    chrono::NaiveDate::from_ymd_opt(y, m, d)
        .unwrap()
        .and_time(dt.time())
}

async fn load_closed_notification_ids(
    pool: &canvas_db::PgPool,
    user_id: i64,
) -> Result<Vec<i64>, Fallback> {
    let Some(raw) = edb::user_preferences_yaml(pool, user_id).await? else {
        return Ok(Vec::new());
    };
    let parsed = crate::api::raised::yaml(&raw)?;
    let Some(val) = parsed.get("closed_notifications") else {
        return Ok(Vec::new());
    };
    if matches!(val, YVal::Symbol(s) | YVal::Str(s) if s == "external") {
        let Some(ext_raw) = edb::get_user_preference_value(pool, user_id, "closed_notifications").await? else {
            return Ok(Vec::new());
        };
        let ext_val = crate::api::raised::yaml(&ext_raw)?;
        let Some(items) = ext_val.as_array() else {
            return Ok(Vec::new());
        };
        return Ok(items.iter().filter_map(YVal::as_i64).collect());
    }
    let Some(items) = val.as_array() else {
        return Ok(Vec::new());
    };
    Ok(items.iter().filter_map(YVal::as_i64).collect())
}

async fn add_closed_notification_id(
    pool: &canvas_db::PgPool,
    user_id: i64,
    notification_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut ids = load_closed_notification_ids(pool, user_id).await?;
    if !ids.contains(&notification_id) {
        ids.push(notification_id);
        save_closed_notification_ids(pool, user_id, &ids, now).await?;
    }
    Ok(())
}

// write-safety: drops ids of expired notifications; Rails' rerun finds them dropped
async fn save_closed_notification_ids(
    pool: &canvas_db::PgPool,
    user_id: i64,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let raw = edb::user_preferences_yaml(pool, user_id).await?;
    let mut pairs: Vec<(YVal, YVal)> = match raw {
        Some(s) if !s.trim().is_empty() => match crate::api::raised::yaml(&s)? {
            YVal::Hash(h) | YVal::HashWithIndifferentAccess(h) => h,
            YVal::Nil => Vec::new(),
            _ => return Err(Fallback("unparseable user preferences yaml")),
        },
        _ => Vec::new(),
    };
    let seq = YVal::Array(ids.iter().map(|&id| YVal::Int(id)).collect());
    let pref_val = if ids.is_empty() {
        seq
    } else {
        let ext_yaml = yaml::encode(&seq);
        edb::upsert_user_preference_value(pool, user_id, "closed_notifications", &ext_yaml).await.map_err(Fallback::after_write)?;
        YVal::Symbol("external".into())
    };
    let key = YVal::Symbol("closed_notifications".into());
    if let Some(pos) = pairs.iter().position(|(k, _)| {
        matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == "closed_notifications")
    }) {
        pairs[pos].1 = pref_val;
    } else {
        pairs.push((key, pref_val));
    }
    let dumped = yaml::encode(&YVal::Hash(pairs));
    edb::update_user_preferences_yaml(pool, user_id, &dumped, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

fn notification_json(
    n: &AccountNotificationRow,
    roles: &[NotificationRoleRow],
    display_author: bool,
) -> Map<String, Value> {
    let mut obj = Map::new();
    obj.insert("id".into(), n.id.into());
    obj.insert(
        "subject".into(),
        n.subject.as_deref().map(Value::from).unwrap_or(Value::Null),
    );
    obj.insert("start_at".into(), format_iso8601(n.start_at).into());
    obj.insert("end_at".into(), format_iso8601(n.end_at).into());
    obj.insert(
        "icon".into(),
        n.icon.as_deref().map(Value::from).unwrap_or(Value::Null),
    );
    obj.insert(
        "message".into(),
        n.message.as_deref().map(Value::from).unwrap_or(Value::Null),
    );
    let role_ids: Vec<Value> = roles
        .iter()
        .map(|r| r.role_id.map(Value::from).unwrap_or(Value::Null))
        .collect();
    let role_names: Vec<Value> = roles
        .iter()
        .map(|r| {
            let name = match (r.role_id, r.role_name.as_deref()) {
                (Some(_), Some(nm)) => nm,
                _ => "NilEnrollment",
            };
            Value::String(name.to_string())
        })
        .collect();
    obj.insert("role_ids".into(), Value::Array(role_ids));
    obj.insert("roles".into(), Value::Array(role_names));
    if display_author {
        let name = n
            .author_short_name
            .as_deref()
            .or(n.author_name.as_deref())
            .unwrap_or("");
        obj.insert("author".into(), json!({ "id": n.user_id, "name": name }));
    } else {
        obj.insert("author".into(), Value::Null);
    }
    obj
}

fn format_iso8601(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// `AccountNotification#root_account_id` (delegated to the account's column).
fn account_root_id(account: &AccountRow) -> i64 {
    account.root_account_id
}

