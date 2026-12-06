//! `AccountReportsController`, `SharedBrandConfigsController`, `ServicesApiController`,
//! and `AccountsController#remove_user` API endpoints.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YVal};
use canvas_db::accounts_ext_rows::{self as edb, AccountReportRow, SharedBrandConfigRow};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self as rjob, PerformableMethod, RubyJob, RubyOptions};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::{Duration, NaiveDateTime};
use serde_json::{Map, Value, json};

use super::roles::metadata;
use super::{
    Outcome, Perm, accept_language, apply_test_mode_default_tz, english, english_account,
    extract_includes, require_user, resolve_account, status_json, strip_json, unauthorized, view,
};
use canvas_serializers::{Need, Rows};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::error_pages::ErrorAt;

// ===========================================================================
// Axum entrypoints
// ===========================================================================

pub async fn available_reports(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| available_reports_inner(call, account_id, al)).await
}

pub async fn reports_index(
    State(app): State<AppState>,
    Path((account_id, report)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| reports_index_inner(call, account_id, report, al)).await
}

pub async fn reports_create(
    State(app): State<AppState>,
    Path((account_id, report)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| reports_create_inner(call, account_id, report, al)).await
}

pub async fn reports_show(
    State(app): State<AppState>,
    Path((account_id, report, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| reports_show_inner(call, account_id, report, id, al)).await
}

pub async fn reports_destroy(
    State(app): State<AppState>,
    Path((account_id, report, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| {
        reports_transition(call, account_id, report, id, "deleted", false, al)
    })
    .await
}

pub async fn reports_abort(
    State(app): State<AppState>,
    Path((account_id, report, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| {
        reports_transition(call, account_id, report, id, "aborted", true, al)
    })
    .await
}

pub async fn shared_brand_config_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| {
        shared_brand_config_create_inner(call, account_id, al)
    })
    .await
}

pub async fn shared_brand_config_update(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| {
        shared_brand_config_update_inner(call, account_id, id, al)
    })
    .await
}

pub async fn shared_brand_config_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| shared_brand_config_destroy_inner(call, id, al)).await
}

pub async fn show_kaltura_config(State(app): State<AppState>, req: Request) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| show_kaltura_config_inner(call, al)).await
}

pub async fn remove_user(
    State(app): State<AppState>,
    Path((account_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let headers = req.headers().clone();
    api::serve(app, req, move |call| remove_user_inner(call, account_id, user_id, al, headers, false)).await
}

pub async fn remove_user_web(
    State(app): State<AppState>,
    Path((account_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let headers = req.headers().clone();
    let wants_json = req.uri().path().ends_with(".json")
        || headers
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json") && !a.contains("text/html"));
    api::serve(app, req, move |call| remove_user_inner(call, account_id, user_id, al, headers, !wants_json)).await
}

// ===========================================================================
// AccountReportsController
// ===========================================================================

async fn available_reports_inner(
    call: Call,
    account_id: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), me.map(UserId), "read_reports"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let includes = extract_includes(&call.params);
    // `add_description_partials`: Rails reads only these two includes
    let want_desc = includes.iter().any(|i| i == "description_html");
    let want_params = includes.iter().any(|i| i == "parameters_html");
    let mut term_id = None;
    if want_desc || want_params {
        // the partials as the captured reports tab renders them: the
        // default term only, no plugin report settings or institutional tags
        let pool = call.ctx.app.db.default_pool();
        let root_id = account.resolved_root_account_id();
        if canvas_db::outcomes_rubrics_rows::plugin_settings_by_name(pool, "account_reports").await?.is_some() {
            return Err(Fallback("available_reports html partials plugin settings"));
        }
        term_id = Some(
            edb::only_default_term(pool, root_id)
                .await?
                .ok_or(Fallback("available_reports html partials enrollment terms"))?,
        );
        if perm.feature_enabled_account(root_id, "institutional_tags").await? {
            return Err(Fallback("available_reports html partials institutional tags"));
        }
    }

    let meta = metadata();
    let keys: Vec<String> = meta.reports.keys().cloned().collect();
    let pool = call.ctx.app.db.default_pool();
    let last_rows = edb::last_reports_for_account(pool, account.id, &keys).await?;
    let atts = load_report_attachments(&call, last_rows.iter()).await?;
    let user_ids: Vec<i64> = last_rows.iter().map(|r| r.user_id).collect();
    let user_map = load_user_displays(&call, &user_ids).await?;
    let last_by_type: HashMap<&str, &AccountReportRow> = last_rows
        .iter()
        .filter_map(|r| r.report_type.as_deref().map(|t| (t, r)))
        .collect();

    let now = call.ctx.clock.now_naive();
    let mut results: Vec<(String, Value)> = Vec::with_capacity(meta.reports.len());
    for (key, rmeta) in &meta.reports {
        let last_run = match last_by_type.get(key.as_str()) {
            Some(row) => Value::Object(account_report_json(row, user_map.get(&row.user_id), &atts, &call.origin, now)?),
            None => Value::Null,
        };
        let params_val = if rmeta.parameters.is_empty() {
            Value::Null
        } else {
            let mut pmap = Map::new();
            for (pname, pinfo) in &rmeta.parameters {
                pmap.insert(
                    pname.clone(),
                    json!({
                        "required": pinfo.required,
                        "description": pinfo.description,
                    }),
                );
            }
            Value::Object(pmap)
        };
        let mut obj = Map::new();
        obj.insert("title".into(), rmeta.title.clone().into());
        obj.insert("parameters".into(), params_val);
        obj.insert("report".into(), key.clone().into());
        obj.insert("last_run".into(), last_run);
        if let Some(term) = term_id {
            let (desc, params) = super::pages::report_partials(key);
            let fill = |t: &str| t.replace("%%ACCOUNT%%", &account.id.to_string()).replace("%%TERM%%", &term.to_string());
            if want_desc && let Some(d) = desc {
                obj.insert("description_html".into(), fill(d).into());
            }
            if want_params && let Some(p) = params {
                let form = format!(
                    "<form id=\"{key}_form\" class=\"run_report_form\" action=\"/api/v1/accounts/{}/reports/{key}\">\n{}\n</form>\n",
                    account.id,
                    fill(p)
                );
                obj.insert("parameters_html".into(), form.into());
            }
        }
        results.push((rmeta.title.clone(), Value::Object(obj)));
    }
    results.sort_by(|a, b| a.0.cmp(&b.0));
    let out: Vec<Value> = results.into_iter().map(|(_, v)| v).collect();
    Ok(call.json(Value::Array(out)))
}

async fn reports_index_inner(
    call: Call,
    account_id: String,
    report_raw: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), me.map(UserId), "read_reports"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let report_type = strip_json(&report_raw);
    let pool = call.ctx.app.db.default_pool();
    let probe = Page::from_params(&call.params, usize::MAX)
        .ok_or(Fallback("invalid pagination params"))?;
    let offset = (probe.current.saturating_sub(1) * i128::from(probe.per_page)) as i64;
    let (rows, total) = edb::list_account_reports(
        pool,
        account.id,
        report_type,
        probe.per_page,
        offset,
    )
    .await?;
    let atts = load_report_attachments(&call, rows.iter()).await?;
    let page = Page::from_params(&call.params, total as usize)
        .ok_or(Fallback("invalid pagination params"))?;
    let user_ids: Vec<i64> = rows.iter().map(|r| r.user_id).collect();
    let user_map = load_user_displays(&call, &user_ids).await?;
    let now = call.ctx.clock.now_naive();
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(Value::Object(account_report_json(
            row,
            user_map.get(&row.user_id),
            &atts,
            &call.origin,
            now,
        )?));
    }
    let base = format!("{}/api/v1/accounts/{}/reports/{report_type}", call.origin, account.id);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn reports_create_inner(
    call: Call,
    account_id: String,
    report_raw: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), me.map(UserId), "read_reports"))
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let Some(me) = me else {
        return Ok(unauthorized(&call));
    };

    let report_type = strip_json(&report_raw);
    let meta = metadata();
    if !meta.reports.contains_key(report_type) {
        return Ok(call.error(ApiError::NotFound));
    }

    let pool = call.ctx.app.db.default_pool();
    let params_hash = match call.params.value("parameters") {
        Some(Param::Hash(map)) => Some(map),
        Some(Param::Null) | None => None,
        Some(_) => return Err(Fallback("non-hash account_report parameters")),
    };

    if let Some(map) = params_hash {
        let term_raw = map
            .get("enrollment_term_id")
            .or_else(|| map.get("enrollment_term"))
            .and_then(Param::text)
            .filter(|s| !s.is_empty());
        if let Some(t) = term_raw {
            if t != "active_terms" {
                let root_id = account.resolved_root_account_id();
                let mut ids = Vec::new();
                let mut found_sis = false;
                let mut bad = false;
                for part in t.split(',') {
                    let p = part.trim();
                    if let Some(sis_id) = p.strip_prefix("sis_term_id:") {
                        if let Some(tid) =
                            canvas_db::accounts_rows::find_enrollment_term_by_sis(pool, root_id, sis_id).await?
                        {
                            ids.push(tid);
                            found_sis = true;
                        } else {
                            bad = true;
                        }
                    } else if let Some(g) = GlobalId::parse(p) {
                        ids.push(g.0);
                    } else {
                        bad = true;
                    }
                }
                let ok = !bad
                    && (found_sis
                        || edb::any_enrollment_term_exists(pool, root_id, &ids).await?);
                if !ok {
                    return Ok(status_json(
                        &call,
                        StatusCode::BAD_REQUEST,
                        json!({ "error": format!("invalid enrollment_term_id '{t}'") }),
                    ));
                }
            }
        }
    }

    let params_yval = params_hash.map(param_map_to_yval);
    let params_yaml = params_yval.as_ref().map(yaml::encode);

    let now = call.ctx.clock.now_naive();
    let window_hours = edb::setting_get(pool, "recent_account_report_window_hours")
        .await?
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(12);
    let recent = edb::recent_reports_for_account(
        pool,
        account.id,
        report_type,
        now - Duration::hours(window_hours),
    )
    .await?;
    let existing = recent.into_iter().find(|r| match &params_yval {
        None => true,
        Some(wanted) => r
            .parameters
            .as_deref()
            .and_then(|s| yaml::decode(s).ok())
            .is_some_and(|got| yval_to_json(&got) == yval_to_json(wanted)),
    });
    if let Some(dup) = existing {
        let atts = load_report_attachments(&call, std::iter::once(&dup)).await?;
        let user_map = load_user_displays(&call, &[dup.user_id]).await?;
        let mut resp = status_json(
            &call,
            StatusCode::CONFLICT,
            Value::Object(account_report_json(&dup, user_map.get(&dup.user_id), &atts, &call.origin, now)?),
        );
        let loc = format!(
            "{}/api/v1/accounts/{}/reports/{report_type}/{}",
            call.origin, account.id, dup.id
        );
        if let Ok(hv) = HeaderValue::from_str(&loc) {
            resp.headers_mut().insert(header::LOCATION, hv);
        }
        return Ok(resp);
    }

    let created = edb::insert_account_report(
        pool,
        account.id,
        me,
        report_type,
        params_yaml.as_deref(),
        now,
    )
    .await?;

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let mut pm =
        PerformableMethod::on_record("AccountReport", created.id, "run_report_without_delay");
    pm.permanent_fail_cb = Some("mark_as_errored".into());
    let opts = RubyOptions {
        priority: priority::LOW,
        strand: Strand::N(
            "account_reports".into(),
            Some(account.resolved_root_account_id().to_string()),
        ),
        shard_id: rjob::shard_id_from_default(default_shard),
        ..Default::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    rjob::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, now)
        .await
        .map_err(Fallback::after_write)?;

    let user_map = load_user_displays(&call, &[created.user_id]).await.map_err(Fallback::after_write)?;
    Ok(call.json(Value::Object(
        account_report_json(
            &created,
            user_map.get(&created.user_id),
            &HashMap::new(),
            &call.origin,
            now,
        )
        .map_err(crate::api::Fallback::after_write)?,
    )))
}

async fn reports_show_inner(
    call: Call,
    account_id: String,
    report_type: String,
    id_raw: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), me.map(UserId), "read_reports"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(rid) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(row) = edb::find_active_report(pool, account.id, &report_type, rid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let atts = load_report_attachments(&call, std::iter::once(&row)).await?;
    let user_map = load_user_displays(&call, &[row.user_id]).await?;
    let now = call.ctx.clock.now_naive();
    Ok(call.json(Value::Object(account_report_json(
        &row,
        user_map.get(&row.user_id),
        &atts,
        &call.origin,
        now,
    )?)))
}

async fn reports_transition(
    call: Call,
    account_id: String,
    report_type: String,
    id_raw: String,
    target_state: &str,
    only_running: bool,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), me.map(UserId), "read_reports"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(rid) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let found = if only_running {
        edb::find_created_or_running_report(pool, account.id, &report_type, rid).await?
    } else {
        edb::find_active_report(pool, account.id, &report_type, rid).await?
    };
    let Some(row) = found else {
        return Ok(call.error(ApiError::NotFound));
    };
    let atts = load_report_attachments(&call, std::iter::once(&row)).await?;

    let now = call.ctx.clock.now_naive();
    let updated = edb::update_account_report_state(pool, row.id, target_state, now).await?;

    if row.workflow_state != target_state {
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let pm =
            PerformableMethod::on_record("AccountReport", updated.id, "delete_account_report_rows");
        let opts = RubyOptions {
            priority: priority::LOWER,
            shard_id: rjob::shard_id_from_default(default_shard),
            ..Default::default()
        };
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        let _ = rjob::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, now).await;
    }

    let user_map = load_user_displays(&call, &[updated.user_id]).await.map_err(Fallback::after_write)?;
    Ok(call.json(Value::Object(
        account_report_json(
            &updated,
            user_map.get(&updated.user_id),
            &atts,
            &call.origin,
            now,
        )
        .map_err(crate::api::Fallback::after_write)?,
    )))
}

async fn load_user_displays(
    call: &Call,
    user_ids: &[i64],
) -> Result<HashMap<i64, Value>, Fallback> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut ids = user_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let need = Need {
        users: ids.clone(),
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_default_tz(call, &mut rows);
    let mut perm = Perm::load(call, &rows.policy_scope(me, call.ctx.domain_root_account.id)).await?;
    perm.ask(|p| {
        let v = view(call, p, &rows);
        let mut map = HashMap::with_capacity(ids.len());
        for &uid in &ids {
            let obj = v.user_display_json(uid, None, &[])?;
            map.insert(uid, Value::Object(obj));
        }
        Ok::<_, canvas_serializers::Unported>(map)
    })
    .await?
    .map_err(|u| Fallback(u.0))
}

fn account_report_json(
    r: &AccountReportRow,
    user_val: Option<&Value>,
    atts: &HashMap<i64, Value>,
    origin: &str,
    now: NaiveDateTime,
) -> Result<Map<String, Value>, Fallback> {
    // `report.attachment`: loaded by `load_report_attachments`
    let att = match r.attachment_id {
        Some(aid) => Some((aid, atts.get(&aid).ok_or(Fallback("account_report attachment not loaded"))?)),
        None => None,
    };
    let params_val = match r.parameters.as_deref() {
        Some(s) if !s.trim().is_empty() => {
            let rv = crate::api::raised::yaml(s)?;
            yval_to_json(&rv)
        }
        _ => Value::Object(Map::new()),
    };
    let end = r.end_at.unwrap_or(now);
    let start = r.start_at.unwrap_or(r.created_at);
    // `Time - Time` keeps the microseconds the columns store
    let diff = (end - start).num_microseconds().unwrap_or(i64::MAX) as f64 / 1e6;
    let run_time = diff.max(0.0);

    let mut obj = Map::new();
    obj.insert("id".into(), r.id.into());
    obj.insert(
        "progress".into(),
        r.progress.map(Value::from).unwrap_or(Value::Null),
    );
    obj.insert("parameters".into(), params_val);
    obj.insert(
        "current_line".into(),
        r.current_line.map(Value::from).unwrap_or(Value::Null),
    );
    obj.insert("status".into(), r.workflow_state.clone().into());
    obj.insert(
        "report".into(),
        r.report_type
            .as_deref()
            .map(Value::from)
            .unwrap_or(Value::Null),
    );
    obj.insert(
        "created_at".into(),
        r.created_at.format("%Y-%m-%dT%H:%M:%SZ").to_string().into(),
    );
    obj.insert(
        "started_at".into(),
        r.start_at
            .map(|d| Value::String(d.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
            .unwrap_or(Value::Null),
    );
    obj.insert(
        "ended_at".into(),
        r.end_at
            .map(|d| Value::String(d.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
            .unwrap_or(Value::Null),
    );
    obj.insert("run_time".into(), json!(run_time));
    obj.insert(
        "file_url".into(),
        att.map_or(Value::Null, |(aid, _)| {
            format!("{origin}/accounts/{}/files/{aid}/download", r.account_id).into()
        }),
    );
    obj.insert(
        "message".into(),
        r.message.as_deref().map(Value::from).unwrap_or(Value::Null),
    );
    obj.insert("user".into(), user_val.cloned().unwrap_or(Value::Null));
    if let Some((_, aj)) = att {
        obj.insert("attachment".into(), aj.clone());
    }
    Ok(obj)
}

/// `attachment_json(report.attachment, user)` for each report's attachment.
/// A report whose attachment row is gone keeps no entry.
async fn load_report_attachments<'a>(
    call: &Call,
    rows: impl Iterator<Item = &'a AccountReportRow>,
) -> Result<HashMap<i64, Value>, Fallback> {
    use canvas_flags::Env as FlagEnv;
    use canvas_policy::Policy;
    use canvas_policy::files_facts::load_files;
    use canvas_serializers::Unported;
    use canvas_serializers::attachment::{AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json};

    let ids: Vec<i64> = rows.filter_map(|r| r.attachment_id).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let domain_root = call.ctx.domain_root_account.id;
    let arows = AttachmentRows::load(
        pool,
        &AttachmentNeed { attachments: ids.clone(), ..AttachmentNeed::default() },
        domain_root,
    )
    .await?;
    if ids.iter().any(|id| !arows.attachments.contains_key(id)) {
        return Err(Fallback("account_report attachment row missing"));
    }
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let mut fscope = arows.policy_scope(me, domain_root);
    fscope.accounts.push(AccountId(site_admin));
    let facts = load_files(pool, &fscope).await?;
    let mut pflags = crate::policy_flags::PolicyFlags::new(&call.ctx.app.flags);
    let fenv = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: call.ctx.app.test_mode,
    };
    let now = call.ctx.clock.now_naive();
    let (url_opts, att_opts) = (AttachmentUrlOpts::default(), AttachmentOpts::default());
    pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let mut m = HashMap::new();
            for &aid in &ids {
                if !facts.files.attachments.contains_key(&aid) {
                    return Err(Unported("account_report attachment policy facts"));
                }
                let obj = attachment_json(&p, &arows, me, domain_root, &call.origin, aid, &url_opts, &att_opts)?;
                m.insert(aid, Value::Object(obj));
            }
            Ok(m)
        })
        .await?
        .map_err(|Unported(why)| Fallback(why))
}

fn param_map_to_yval(map: &indexmap::IndexMap<String, Param>) -> YVal {
    YVal::HashWithIndifferentAccess(
        map.iter()
            .map(|(k, v)| (YVal::Str(k.clone()), param_to_yval(v)))
            .collect(),
    )
}

fn param_to_yval(p: &Param) -> YVal {
    match p {
        Param::Str(s) => YVal::Str(s.clone()),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                YVal::Int(i)
            } else if let Ok(f) = s.parse::<f64>() {
                YVal::Float(f)
            } else {
                YVal::Str(s.clone())
            }
        }
        Param::Bool(b) => YVal::Bool(*b),
        Param::Null => YVal::Nil,
        Param::List(list) => YVal::Array(list.iter().map(param_to_yval).collect()),
        Param::Hash(map) => param_map_to_yval(map),
    }
}

fn yval_to_json(v: &YVal) -> Value {
    match v {
        YVal::Nil => Value::Null,
        YVal::Bool(b) => Value::Bool(*b),
        YVal::Int(i) => Value::Number((*i).into()),
        YVal::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        YVal::Str(s) | YVal::Symbol(s) => Value::String(s.clone()),
        YVal::Array(items) => Value::Array(items.iter().map(yval_to_json).collect()),
        YVal::Hash(pairs) | YVal::HashWithIndifferentAccess(pairs) => {
            let mut m = Map::new();
            for (k, val) in pairs {
                let ks = match k {
                    YVal::Str(s) | YVal::Symbol(s) => s.clone(),
                    YVal::Int(i) => i.to_string(),
                    _ => continue,
                };
                m.insert(ks, yval_to_json(val));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

// ===========================================================================
// SharedBrandConfigsController
// ===========================================================================

async fn shared_brand_config_create_inner(
    call: Call,
    account_id: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    // `new(shared_brand_config_params)` runs before `authorized_action`;
    // a logged-out request is refused earlier, without no-cache headers
    if call.ctx.login.is_none() {
        return Ok(call.error(crate::api::ApiError::Unauthenticated));
    }
    let sbc = match call.params.require("shared_brand_config") {
        Ok(Param::Hash(h)) => h,
        Ok(_) => return Err(Fallback("non-hash shared_brand_config param")),
        Err(e) => return Ok(call.error(e)),
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                me.map(UserId),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let md5 = sbc.get("brand_config_md5").and_then(Param::text).unwrap_or("");
    let name = sbc.get("name").and_then(Param::text);

    let pool = call.ctx.app.db.default_pool();
    if md5.is_empty() || !edb::brand_config_exists(pool, md5).await? {
        return Ok(status_json(
            &call,
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "brand_config": ["can't be blank"] }),
        ));
    }

    let row =
        edb::insert_shared_brand_config(pool, account.id, name, md5, call.ctx.clock.now_naive())
            .await?;
    Ok(status_json(
        &call,
        StatusCode::CREATED,
        shared_brand_config_json(&row),
    ))
}

async fn shared_brand_config_update_inner(
    call: Call,
    account_id: String,
    id_raw: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let _account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    let Some(id) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = edb::find_shared_brand_config(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sbc_acct_id) = existing.account_id else {
        return Ok(unauthorized(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(sbc_acct_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(sbc_acct_id)),
                me.map(UserId),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let sbc = match call.params.require("shared_brand_config") {
        Ok(Param::Hash(h)) => h,
        Ok(_) => return Err(Fallback("non-hash shared_brand_config param")),
        Err(e) => return Ok(call.error(e)),
    };
    let name = match sbc.get("name") {
        Some(p) => p.text(),
        None => existing.name.as_deref(),
    };
    let md5 = match sbc.get("brand_config_md5") {
        Some(p) => p.text().unwrap_or(""),
        None => existing.brand_config_md5.as_str(),
    };
    if md5.is_empty() || !edb::brand_config_exists(pool, md5).await? {
        return Ok(status_json(
            &call,
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "brand_config": ["can't be blank"] }),
        ));
    }

    let updated =
        edb::update_shared_brand_config(pool, existing.id, name, md5, call.ctx.clock.now_naive())
            .await?;
    Ok(call.json(shared_brand_config_json(&updated)))
}

async fn shared_brand_config_destroy_inner(
    call: Call,
    id_raw: String,
    al: Option<String>,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let Some(id) = GlobalId::parse(strip_json(&id_raw)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = edb::find_shared_brand_config(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sbc_acct_id) = existing.account_id else {
        return Ok(unauthorized(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(sbc_acct_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(sbc_acct_id)),
                me.map(UserId),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    edb::delete_shared_brand_config(pool, existing.id).await?;
    Ok(call.json(shared_brand_config_json(&existing)))
}

fn shared_brand_config_json(r: &SharedBrandConfigRow) -> Value {
    json!({
        "id": r.id,
        "account_id": r.account_id,
        "brand_config_md5": r.brand_config_md5,
        "name": r.name,
        "created_at": r.created_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "updated_at": r.updated_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    })
}

// ===========================================================================
// ServicesApiController (show_kaltura_config)
// ===========================================================================

async fn show_kaltura_config_inner(call: Call, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }

    let pool = call.ctx.app.db.default_pool();
    let ps = edb::find_plugin_setting(pool, "kaltura").await?;
    let enabled_cfg = match ps {
        Some(row) if row.disabled != Some(true) => match row.settings.as_deref() {
            Some(s) if !s.trim().is_empty() => {
                let rv = crate::api::raised::yaml(s)?;
                let enabled = rv.get("enabled").and_then(YVal::as_bool).unwrap_or(true);
                if enabled { Some(rv) } else { None }
            }
            _ => None,
        },
        _ => None,
    };

    match enabled_cfg {
        None => Ok(call.json(json!({ "enabled": false }))),
        Some(rv) => {
            let partner_id = rv.get("partner_id").and_then(yval_scalar_str);
            let domain = rv.get("domain").and_then(yval_scalar_str);
            if partner_id.is_none() && domain.is_none() {
                return Ok(call.json(json!({ "enabled": false })));
            }
            let mut obj = Map::new();
            obj.insert("enabled".into(), Value::Bool(true));
            obj.insert("domain".into(), domain.map(Value::String).unwrap_or(Value::Null));
            obj.insert(
                "resource_domain".into(),
                rv.get("resource_domain")
                    .and_then(yval_scalar_str)
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert(
                "rtmp_domain".into(),
                rv.get("rtmp_domain")
                    .and_then(yval_scalar_str)
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            obj.insert(
                "partner_id".into(),
                partner_id.map(Value::String).unwrap_or(Value::Null),
            );
            Ok(call.json(Value::Object(obj)))
        }
    }
}

fn yval_scalar_str(v: &YVal) -> Option<String> {
    match v {
        YVal::Str(s) => Some(s.clone()),
        YVal::Int(i) => Some(i.to_string()),
        _ => None,
    }
}

// ===========================================================================
// AccountsController#remove_user (404 / 403 fast-paths; fallback for full removal)
// ===========================================================================

async fn remove_user_inner(
    call: Call,
    account_id: String,
    user_id_raw: String,
    al: Option<String>,
    headers: axum::http::HeaderMap,
    web_html: bool,
) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    if !account.is_root() {
        return Ok(call.error(ApiError::NotFound));
    }
    if call.ctx.login.is_none() {
        return Ok(if web_html {
            crate::redirect::found(&format!("{}/login", call.origin))
        } else {
            call.error(ApiError::Unauthenticated)
        });
    }
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let pool = call.ctx.app.db.default_pool();
    // `api_find(User, params[:user_id])`
    let raw = strip_json(&user_id_raw).trim();
    let target_uid = if let Some(sis) = raw.strip_prefix("sis_user_id:") {
        let ids = edb::user_ids_by_sis_user_id(pool, call.ctx.domain_root_account.id, sis).await?;
        match ids.as_slice() {
            [] => return Ok(call.error(ApiError::NotFound)),
            [one] => *one,
            _ => return Err(Fallback("accounts#remove_user ambiguous sis_user_id")),
        }
    } else {
        let me = call.ctx.login.as_ref().map(|l| l.user.id);
        let root = call.ctx.domain_root_account.id;
        match crate::api::find::user_id(pool, root, me, strip_json(&user_id_raw)).await? {
            Some(id) => id,
            // Rails' 404 in `@context`: the page (or XHR body) outside /api
            None => return Err(Fallback::not_found_at(ErrorAt::new("Account", account.id, None))),
        }
    };
    if canvas_db::users::profile(pool, target_uid).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    if !edb::user_associated_with_account(pool, account.id, target_uid).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;

    // `allows_user_to_remove_from_account?`: the first visible pseudonym by
    // [position, id] grants :delete, and :manage_sis or the remover has no
    // SIS login in the account
    let pseudonyms = edb::active_pseudonyms_for_user(pool, target_uid).await?;
    if pseudonyms.iter().any(|p| p.account_id != account.id) {
        return Err(Fallback("accounts#remove_user pseudonyms in another account"));
    }
    let Some(check) = pseudonyms.first() else {
        return Err(Fallback("accounts#remove_user without a pseudonym"));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_uid)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (update, manage_sis) = perm
        .ask(|p| {
            let acct = p.account(AccountId(account.id));
            let logins = p.grants(acct, Some(UserId(me)), "manage_user_logins");
            let subset = p.has_subset_of_account_permissions(UserId(target_uid), Some(UserId(me)), AccountId(account.id));
            let read = p.facts.users.get(&UserId(target_uid)).is_some_and(|u| p.grants(u, Some(UserId(me)), "read"));
            let update = logins && subset && read;
            (update, update && p.grants(acct, Some(UserId(me)), "manage_sis"))
        })
        .await?;
    let delete = if check.sis_user_id.is_some() { manage_sis } else { update };
    let allowed = delete && (manage_sis || !edb::has_active_sis_pseudonym(pool, account.id, me).await?);
    if !allowed {
        if web_html {
            let mut res = axum::response::IntoResponse::into_response((
                StatusCode::UNAUTHORIZED,
                [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "<h1>Access Denied</h1>",
            ));
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            return Ok(res);
        }
        return Ok(unauthorized(&call));
    }

    // `remove_from_root_account`: only what the Rails measurement covers
    let rs = edb::remove_scope(pool, account.id, target_uid).await?;
    if rs.other_rows {
        return Err(Fallback("User#remove_from_root_account full cascade"));
    }
    for (_, course_id, _) in &rs.enrollments {
        if canvas_db::enrollments_store::has_enrollment_write_side_effects(pool, *course_id, target_uid).await? {
            return Err(Fallback("User#remove_from_root_account full cascade"));
        }
    }
    let Some(user_row) = edb::user_json_row(pool, target_uid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // fail before writing if the answer can't be printed
    user_to_json(&user_row, call.ctx.clock.now_naive())?;

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    {
        use canvas_db::enrollments_store as es;
        for (eid, course_id, _) in &rs.enrollments {
            es::update_enrollment_workflow_state(&mut tx, *eid, "deleted", None, now).await?;
            es::upsert_enrollment_state(&mut tx, *eid, account.id, "deleted", None, None, false, now).await?;
            es::delete_student_allocation_rules(&mut tx, target_uid, *course_id).await?;
            es::soft_delete_enrollment_scores(&mut tx, *eid, now).await?;
        }
    }
    for p in &pseudonyms {
        let mut raw = [0u8; 15];
        getrandom::fill(&mut raw).map_err(|_| Fallback("random token"))?;
        let token = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, raw);
        edb::delete_pseudonym_for_removal(&mut tx, p.id, &token, now).await?;
    }
    if !rs.other_roots {
        edb::retire_user_channels(&mut tx, target_uid, now).await?;
    }
    edb::delete_root_user_associations(&mut tx, account.id, target_uid).await?;
    canvas_db::enrollments_store::touch_user(&mut tx, target_uid, now).await?;
    tx.commit().await?;

    // auditors, after the rows they name (as Rails' after_save hooks)
    if canvas_db::settings::get(pool, "pseudonym_auditor_killswitch").await?.as_deref() != Some("true") {
        let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".to_string());
        let pid = std::process::id().to_string();
        for p in &pseudonyms {
            // `Canvas.infer_user` has no performing user here: 0
            canvas_db::auth_rows::insert_pseudonym_audit(
                pool, p.id, account.id, 0, "deleted", &hostname, &pid, &crate::page::uuid_v4(), None, now,
            )
            .await?;
        }
    }
    for au in &rs.account_user_ids {
        canvas_db::accounts_roles_rows::soft_delete_account_user(pool, *au, target_uid, account.id, me, false, &crate::page::uuid_v4(), now)
            .await?;
    }

    let row = edb::user_json_row(pool, target_uid).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut res = if web_html {
        crate::redirect::found(&format!("{}/accounts/{}/users", call.origin, account.id))
    } else {
        let body =
            json!({ "user": user_to_json(&row, now).map_err(crate::api::Fallback::after_write)? });
        call.json(body)
    };
    if let (Some(name), crate::auth::Source::Session) =
        (row.name.as_deref(), &call.ctx.login.as_ref().unwrap().source)
    {
        // `flash[:notice]` in the session
        add_flash_cookie(&call, &headers, &mut res, "notice", &format!("{name} successfully deleted"));
    }
    Ok(res)
}

/// `User#to_json`: every column but `serialization_excludes`, through the
/// readers `User` overrides.
fn user_to_json(u: &edb::UserJsonRow, _now: chrono::NaiveDateTime) -> Result<Value, Fallback> {
    let t = |d: Option<chrono::NaiveDateTime>| d.map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string());
    if u.time_zone.is_some() || u.locale.is_some() || u.pronouns.is_some() {
        return Err(Fallback("remove_user user json time zone, locale or pronouns"));
    }
    let Some(sortable) = u.sortable_name.clone() else {
        return Err(Fallback("remove_user user json sortable_name"));
    };
    // `self["preferences"] ||= {}`, then the hash's own `as_json`
    let preferences = match u.preferences.as_deref().map(str::trim) {
        None | Some("") => json!({}),
        Some(text) => match crate::api::raised::yaml(text)? {
            YVal::Nil => json!({}),
            v @ (YVal::Hash(_) | YVal::HashWithIndifferentAccess(_)) => preference_json(&v)?,
            _ => return Err(Fallback("remove_user user json preferences")),
        },
    };
    let avatar_state = match u.avatar_state.as_deref() {
        Some(s @ ("none" | "submitted" | "approved" | "locked" | "reported" | "re_reported")) => s,
        _ => "none",
    };
    let stuck: Vec<&str> = u.stuck_sis_fields.as_deref().unwrap_or("").split(',').filter(|s| !s.is_empty()).collect();
    Ok(json!({
        "id": u.id,
        "name": u.name,
        "sortable_name": sortable,
        "workflow_state": u.workflow_state,
        "time_zone": null,
        "created_at": t(Some(u.created_at)),
        "updated_at": t(Some(u.updated_at)),
        "avatar_image_url": u.avatar_image_url,
        "avatar_image_source": u.avatar_image_source,
        "avatar_image_updated_at": t(u.avatar_image_updated_at),
        "school_name": u.school_name,
        "school_position": u.school_position,
        "short_name": u.short_name.clone().or_else(|| u.name.clone()),
        "deleted_at": t(u.deleted_at),
        "show_user_services": u.show_user_services,
        "reminder_time_for_due_dates": u.reminder_time_for_due_dates,
        "reminder_time_for_grading": u.reminder_time_for_grading,
        "storage_quota": u.storage_quota,
        "visible_inbox_types": u.visible_inbox_types,
        "subscribe_to_emails": u.subscribe_to_emails,
        "preferences": preferences,
        "avatar_state": avatar_state,
        "locale": null,
        "browser_locale": u.browser_locale,
        "unread_conversations_count": u.unread_conversations_count,
        "stuck_sis_fields": stuck,
        "public": u.public,
        "initial_enrollment_type": u.initial_enrollment_type,
        "crocodoc_id": u.crocodoc_id,
        "last_logged_out": t(u.last_logged_out),
        "lti_context_id": u.lti_context_id,
        "turnitin_id": u.turnitin_id,
        "lti_id": u.lti_id,
        "pronouns": null,
        "root_account_ids": u.root_account_ids.clone().unwrap_or_default(),
        "merged_into_user_id": u.merged_into_user_id,
        "instructure_identity_id": u.instructure_identity_id,
    }))
}

/// A preferences value's `as_json`: UTC times at second precision (Canvas's
/// JSON time precision), anything else as the accounts YAML-to-JSON does.
fn preference_json(v: &YVal) -> Result<Value, Fallback> {
    Ok(match v {
        YVal::Time(t) | YVal::DateTime(t) if t.utc || t.utc_offset == 0 => Value::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        YVal::Array(items) => Value::Array(items.iter().map(preference_json).collect::<Result<_, _>>()?),
        YVal::Hash(entries) | YVal::HashWithIndifferentAccess(entries) => {
            let mut map = Map::new();
            for (k, val) in entries {
                let key = match k {
                    YVal::Str(s) | YVal::Symbol(s) => s.clone(),
                    YVal::Int(n) => n.to_string(),
                    _ => return Err(Fallback("remove_user user json preferences key")),
                };
                map.insert(key, preference_json(val)?);
            }
            Value::Object(map)
        }
        other => super::web_update::yaml_to_json(other)?,
    })
}

/// `flash[key] = msg` written into the session cookie on an API answer.
pub(crate) fn add_flash_cookie(call: &Call, headers: &axum::http::HeaderMap, res: &mut Response, key: &str, msg: &str) {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let Some(cookie_key) = call.ctx.app.cookie_key.as_ref() else { return };
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, headers, now_ts);
    let flash = marshal_hash(vec![
        ("discard", SessionVal::Array(Vec::new())),
        (
            "flashes",
            marshal_hash(vec![(key, SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8))]),
        ),
    ]);
    sess.set("flash", flash);
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
}
