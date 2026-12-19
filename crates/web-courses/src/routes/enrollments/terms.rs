//! `TermsApiController` (`#index`, `#show`) and `TermsController` (`#create`, `#update`, `#destroy`).

use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::enrollments_store::{self as store, AccountRow, TermOverrideRow, TermRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{
    api_find_account, api_find_term, check_english, format_iso8601_opt, is_root_account,
    unauthorized_with_no_cache,
};
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::{self, AccountShell, Crumb, Page as HtmlPage, Req, Shell};
use crate::redirect::html_escape;
use crate::routes::calendar::tz::CalTz;
use crate::routes::courses::{Outcome, Perm, require_user, ruby_array};

const OVERRIDE_TYPES: &[(&str, &str)] = &[
    ("StudentEnrollment", "StudentEnrollment"),
    ("student_enrollment", "StudentEnrollment"),
    ("student_enrollments", "StudentEnrollment"),
    ("TeacherEnrollment", "TeacherEnrollment"),
    ("teacher_enrollment", "TeacherEnrollment"),
    ("teacher_enrollments", "TeacherEnrollment"),
    ("TaEnrollment", "TaEnrollment"),
    ("ta_enrollment", "TaEnrollment"),
    ("ta_enrollments", "TaEnrollment"),
    ("DesignerEnrollment", "DesignerEnrollment"),
    ("designer_enrollment", "DesignerEnrollment"),
    ("designer_enrollments", "DesignerEnrollment"),
];

fn classify_override_type(raw: &str) -> Option<&'static str> {
    OVERRIDE_TYPES.iter().find(|(k, _)| *k == raw).map(|(_, v)| *v)
}

fn term_name(t: &TermRow) -> Value {
    match t.name.as_deref() {
        Some("Default Term") => Value::String("Default Term".into()),
        Some(n) => Value::String(n.into()),
        None => Value::Null,
    }
}

fn term_api_json(
    t: &TermRow,
    read_sis: bool,
    manage_sis: bool,
    includes: &[String],
    overrides: Option<&[TermOverrideRow]>,
    course_count: Option<i64>,
    used_in_subaccount: Option<bool>,
) -> Value {
    // Matches `Api::V1::EnrollmentTerm#enrollment_term_json` key order.
    let mut m = Map::new();
    m.insert("id".into(), t.id.into());
    m.insert("name".into(), term_name(t));
    m.insert("start_at".into(), format_iso8601_opt(t.start_at));
    m.insert("end_at".into(), format_iso8601_opt(t.end_at));
    m.insert("workflow_state".into(), t.workflow_state.clone().into());
    m.insert(
        "grading_period_group_id".into(),
        t.grading_period_group_id.map_or(Value::Null, Into::into),
    );
    m.insert("created_at".into(), format_iso8601_opt(Some(t.created_at)));
    if read_sis || manage_sis {
        m.insert("sis_term_id".into(), t.sis_source_id.clone().map_or(Value::Null, Into::into));
    }
    if manage_sis {
        m.insert("sis_import_id".into(), t.sis_batch_id.map_or(Value::Null, Into::into));
    }
    if includes.iter().any(|i| i == "overrides") {
        let mut ov_map = Map::new();
        if let Some(list) = overrides {
            for o in list {
                if o.start_at.is_some() || o.end_at.is_some() {
                    if let Some(et) = &o.enrollment_type {
                        let mut pair = Map::new();
                        pair.insert("start_at".into(), format_iso8601_opt(o.start_at));
                        pair.insert("end_at".into(), format_iso8601_opt(o.end_at));
                        ov_map.insert(et.clone(), Value::Object(pair));
                    }
                }
            }
        }
        m.insert("overrides".into(), Value::Object(ov_map));
    }
    if includes.iter().any(|i| i == "course_count") {
        m.insert("course_count".into(), course_count.unwrap_or(0).into());
    }
    if let Some(used) = used_in_subaccount {
        m.insert("used_in_subaccount".into(), used.into());
    }
    Value::Object(m)
}

/// Non-API `TermsController` JSON:
/// `@term.as_json(include: :enrollment_dates_overrides, methods: :filter_courses_by_term)`
/// or plain `@term.as_json` for `#destroy`.
fn term_web_json(t: &TermRow, overrides: Option<&[TermOverrideRow]>, with_extras: bool) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), t.id.into());
    m.insert("root_account_id".into(), t.root_account_id.into());
    m.insert("name".into(), term_name(t));
    m.insert("term_code".into(), t.term_code.clone().map_or(Value::Null, Into::into));
    m.insert("sis_source_id".into(), t.sis_source_id.clone().map_or(Value::Null, Into::into));
    m.insert("sis_batch_id".into(), t.sis_batch_id.map_or(Value::Null, Into::into));
    m.insert("start_at".into(), format_iso8601_opt(t.start_at));
    m.insert("end_at".into(), format_iso8601_opt(t.end_at));
    m.insert(
        "accepting_enrollments".into(),
        t.accepting_enrollments.map_or(Value::Null, Into::into),
    );
    m.insert(
        "can_manually_enroll".into(),
        t.can_manually_enroll.map_or(Value::Null, Into::into),
    );
    m.insert("created_at".into(), format_iso8601_opt(Some(t.created_at)));
    m.insert("updated_at".into(), format_iso8601_opt(Some(t.updated_at)));
    m.insert("workflow_state".into(), t.workflow_state.clone().into());
    m.insert("stuck_sis_fields".into(), stuck_fields_json(t.stuck_sis_fields.as_deref()));
    m.insert("integration_id".into(), t.integration_id.clone().map_or(Value::Null, Into::into));
    m.insert(
        "grading_period_group_id".into(),
        t.grading_period_group_id.map_or(Value::Null, Into::into),
    );
    if with_extras {
        m.insert(
            "filter_courses_by_term".into(),
            format!("/accounts/{}?enrollment_term_id={}", t.root_account_id, t.id).into(),
        );
        let list = overrides.unwrap_or(&[]).iter().map(override_web_json).collect();
        m.insert("enrollment_dates_overrides".into(), Value::Array(list));
    }
    json!({"enrollment_term": Value::Object(m)})
}

/// `StickySisFields#stuck_sis_fields`: the column split into a set.
fn stuck_fields_json(raw: Option<&str>) -> Value {
    raw.unwrap_or("").split(',').filter(|f| !f.is_empty()).map(|f| Value::from(f)).collect::<Vec<_>>().into()
}

fn override_web_json(o: &TermOverrideRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), o.id.into());
    m.insert("enrollment_term_id".into(), o.enrollment_term_id.map_or(Value::Null, Into::into));
    m.insert("enrollment_type".into(), o.enrollment_type.clone().map_or(Value::Null, Into::into));
    m.insert("context_id".into(), o.context_id.into());
    m.insert("context_type".into(), o.context_type.clone().map_or(Value::Null, Into::into));
    m.insert("start_at".into(), format_iso8601_opt(o.start_at));
    m.insert("end_at".into(), format_iso8601_opt(o.end_at));
    m.insert("created_at".into(), format_iso8601_opt(Some(o.created_at)));
    m.insert("updated_at".into(), format_iso8601_opt(Some(o.updated_at)));
    m.insert("root_account_id".into(), o.root_account_id.map_or(Value::Null, Into::into));
    m.insert("stuck_sis_fields".into(), stuck_fields_json(o.stuck_sis_fields.as_deref()));
    json!({"enrollment_dates_override": Value::Object(m)})
}

async fn load_account_for_terms_api(
    call: &Call,
    raw_account: &str,
    lang: Option<&str>,
) -> Result<Result<(AccountRow, bool, bool), Response>, Fallback> {
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let account = match api_find_account(call, raw_account, true).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    if crate::api::locale::settled_locale(call, None).await?.is_none() {
        check_english(call, lang).await?;
    }
    // `require_root_account` and `require_account_access` are
    // before_actions: their refusals halt the chain
    if !is_root_account(&account) {
        return Ok(Err(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "Terms only belong to root_accounts."}),
        )))));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(account.id), AccountId(call.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let (can_read, read_sis, manage_sis) = Perm::load(call, &scope)
        .await?
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            (
                p.grants(a, me.map(UserId), "read_terms"),
                p.grants(a, me.map(UserId), "read_sis"),
                p.grants(a, me.map(UserId), "manage_sis"),
            )
        })
        .await?;
    if !can_read {
        return Ok(Err(crate::session_sync::Filters::Halted.mark(unauthorized_with_no_cache(call))));
    }
    Ok(Ok((account, read_sis, manage_sis)))
}

pub async fn api_index(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    let (account, read_sis, manage_sis) = match load_account_for_terms_api(&call, &raw_account, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let params = &call.params;

    // Filter `workflow_state` exactly as Rails:
    // `state = Array(params[:workflow_state]) & %w[all active deleted]`
    // `state = "active" if state == []`
    // `state = nil if Array(state).include?("all")`
    let raw_states = ruby_array(params, "workflow_state").unwrap_or_default();
    let mut kept: Vec<String> = raw_states
        .into_iter()
        .filter(|s| matches!(s.as_str(), "all" | "active" | "deleted"))
        .collect();
    let state_filter: Option<Vec<String>> = if kept.iter().any(|s| s == "all") {
        None
    } else if kept.is_empty() {
        Some(vec!["active".into()])
    } else {
        kept.sort();
        kept.dedup();
        Some(kept)
    };

    let term_name_filter = params.get("term_name").filter(|s| !s.is_empty());
    let all_terms = store::list_terms(pool, account.id, state_filter.as_deref(), term_name_filter).await?;
    let page = Page::from_params(params, all_terms.len()).ok_or(Fallback::INVALID_PAGE)?;
    let shown = page.slice(&all_terms);
    let shown_ids: Vec<i64> = shown.iter().map(|t| t.id).collect();

    let includes = ruby_array(params, "include").unwrap_or_default();
    let mut overrides_map: HashMap<i64, Vec<TermOverrideRow>> = HashMap::new();
    if includes.iter().any(|i| i == "overrides") && !shown_ids.is_empty() {
        for ov in store::term_overrides(pool, &shown_ids).await? {
            if let Some(tid) = ov.enrollment_term_id {
                overrides_map.entry(tid).or_default().push(ov);
            }
        }
    }
    let mut counts_map: HashMap<i64, i64> = HashMap::new();
    if includes.iter().any(|i| i == "course_count") && !shown_ids.is_empty() {
        for (tid, cnt) in store::term_course_counts(pool, &shown_ids).await? {
            counts_map.insert(tid, cnt);
        }
    }
    let filtered_terms: Option<HashSet<i64>> = if let Some(raw_sub) = params.get("subaccount_id") {
        let sub_id = api::paginate::ruby_to_i(raw_sub);
        let Some(valid_sub) = store::subaccount_in_root(pool, account.id, sub_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let default_id = store::ensure_default_term_id(pool, account.id, call.ctx.clock.now_naive()).await?;
        let mut set: HashSet<i64> = store::term_ids_used_in_subaccount(pool, &shown_ids, account.id, valid_sub)
            .await?
            .into_iter()
            .collect();
        set.insert(default_id);
        Some(set)
    } else {
        None
    };

    let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::Account(account.id)).await?;
    let items: Vec<Value> = shown
        .iter()
        .map(|t| {
            let mut item = term_api_json(
                t,
                read_sis,
                manage_sis,
                &includes,
                overrides_map.get(&t.id).map(Vec::as_slice),
                counts_map.get(&t.id).copied(),
                filtered_terms.as_ref().map(|s| s.contains(&t.id)),
            );
            if t.name.as_deref() == Some("Default Term") {
                item["name"] = json!(crate::i18n::t(&locale, "account.default_term_name", "Default Term", &[]));
            }
            item
        })
        .collect();

    let base = format!("{}/api/v1/accounts/{}/terms", call.origin, account.id);
    let link = page.link_header(&base, params);
    Ok(api::with_link(call.json(json!({"enrollment_terms": items})), &link))
}

/// The term id in the route's last segment: an `/api/v1` route keeps every
/// dot but a final `.json`; the web route splits off `(.:format)`, and the
/// controller explicitly renders JSON regardless of the requested format.
fn term_id(raw: &str, is_api: bool) -> Result<&str, Fallback> {
    if is_api {
        api::format::api_id(raw)
    } else {
        Ok(api::format::split(raw)?.0)
    }
}

pub async fn api_show(call: Call, raw_account: String, raw_id: String, lang: Option<String>) -> Outcome {
    let (account, read_sis, manage_sis) = match load_account_for_terms_api(&call, &raw_account, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let term = match api_find_term(&call, account.id, term_id(&raw_id, true)?).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let overrides = store::term_overrides(pool, &[term.id]).await?;
    let counts = store::term_course_counts(pool, &[term.id]).await?;
    let count = counts.into_iter().next().map(|(_, c)| c).unwrap_or(0);
    let includes = vec!["course_count".to_string(), "overrides".to_string()];
    let mut item = term_api_json(
        &term,
        read_sis,
        manage_sis,
        &includes,
        Some(&overrides),
        Some(count),
        None,
    );
    if term.name.as_deref() == Some("Default Term") {
        let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::Account(account.id)).await?;
        item["name"] = json!(crate::i18n::t(&locale, "account.default_term_name", "Default Term", &[]));
    }
    Ok(call.json(item))
}

async fn load_account_for_terms_write(
    call: &Call,
    raw_account: &str,
    is_api: bool,
    lang: Option<&str>,
) -> Result<Result<(AccountRow, bool, bool), Response>, Fallback> {
    check_english(call, lang).await?;
    if !is_api && call.ctx.login.is_none() {
        // outside `/api`, `require_user` answers a login redirect or a 401
        // without `WWW-Authenticate`, by format
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let account = match api_find_account(call, raw_account, true).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::Account(account.id)).await?;
    if !is_root_account(&account) {
        let loc = format!("{}/accounts/{}", call.origin, account.id);
        return Ok(Err(crate::routes::modules::redirect_302(&loc, false)?));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(account.id), AccountId(call.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let (can_manage, read_sis, manage_sis) = Perm::load(call, &scope)
        .await?
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            (
                p.grants(a, me.map(UserId), "manage_account_settings"),
                p.grants(a, me.map(UserId), "read_sis"),
                p.grants(a, me.map(UserId), "manage_sis"),
            )
        })
        .await?;
    if !can_manage {
        return Ok(Err(unauthorized_with_no_cache(call)));
    }
    Ok(Ok((account, read_sis, manage_sis)))
}

/// `start_at=`/`end_at=` with a param: the time-zone-aware attribute cast
/// in `Time.zone`.
fn parse_optional_datetime(zone: &CalTz, now: NaiveDateTime, param: Option<&Param>) -> Result<Option<crate::time_parse::WideTime>, Fallback> {
    match param {
        None | Some(Param::Null) => Ok(None),
        // StrongParameters drops non-scalar values.
        Some(p) => match p.text() {
            None => Ok(None),
            Some(s) => Ok(crate::time_parse::wide_ar_cast(zone, s, now)),
        },
    }
}

struct ParsedOverride {
    enrollment_type: &'static str,
    start_at: Option<crate::time_parse::WideTime>,
    end_at: Option<crate::time_parse::WideTime>,
}

fn parse_overrides(call: &Call, zone: &CalTz, now: NaiveDateTime) -> Result<Result<Vec<ParsedOverride>, Response>, Fallback> {
    let Some(ov_param) = call.params.value("enrollment_term[overrides]") else {
        return Ok(Ok(vec![]));
    };
    if matches!(ov_param, Param::Null) {
        return Ok(Ok(vec![]));
    }
    let Param::Hash(map) = ov_param else {
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'to_unsafe_h' for an instance of String".into(),
        ));
    };
    let mut out = Vec::with_capacity(map.len());
    for (k, v) in map {
        let Some(et) = classify_override_type(k) else {
            return Ok(Err(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"message": "Invalid enrollment type in overrides"}),
            ))));
        };
        let Param::Hash(inner) = v else {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            ));
        };
        let start_at = parse_optional_datetime(zone, now, inner.get("start_at"))?;
        let end_at = parse_optional_datetime(zone, now, inner.get("end_at"))?;
        out.push(ParsedOverride { enrollment_type: et, start_at, end_at });
    }
    Ok(Ok(out))
}

fn check_sis_id_param(call: &Call) -> Result<Result<Option<Option<String>>, Response>, Fallback> {
    let p = call
        .params
        .value("enrollment_term[sis_source_id]")
        .or_else(|| call.params.value("enrollment_term[sis_term_id]"));
    match p {
        None | Some(Param::Null) => Ok(Ok(None)),
        Some(Param::Str(s)) => {
            if s.trim().is_empty() {
                Ok(Ok(Some(None)))
            } else {
                Ok(Ok(Some(Some(s.clone()))))
            }
        }
        Some(Param::Num(n)) => Ok(Ok(Some(Some(n.clone())))),
        Some(_) => Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "Invalid SIS ID"}),
        )))),
    }
}

pub async fn create(call: Call, raw_account: String, is_api: bool, lang: Option<String>) -> Outcome {
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let (account, read_sis, manage_sis) =
        match load_account_for_terms_write(&call, &raw_account, is_api, lang.as_deref()).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    match call.params.require("enrollment_term") {
        Ok(Param::Hash(_)) => {}
        Ok(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Err(e) if is_api => return Ok(call.error(e)),
        Err(_) => return Err(Fallback::parameter_missing_at(crate::page::error_pages::ErrorAt::new("Account", account.id, None))),
    }
    let overrides = match parse_overrides(&call, &zone, now)? {
        Ok(o) => o,
        Err(res) => return Ok(res),
    };
    let sis_param = match check_sis_id_param(&call)? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let start_at = parse_optional_datetime(&zone, now, call.params.value("enrollment_term[start_at]"))?;
    let end_at = parse_optional_datetime(&zone, now, call.params.value("enrollment_term[end_at]"))?;
    let name = call.params.get("enrollment_term[name]").map(str::to_string);

    let invalid_dates = (start_at.is_some() && end_at.is_some() && end_at < start_at)
        || overrides
            .iter()
            .any(|o| o.start_at.is_some() && o.end_at.is_some() && o.end_at < o.start_at);
    if invalid_dates {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"errors": {"base": [{"attribute": null, "message": "End dates cannot be before start dates", "type": "End dates cannot be before start dates"}]}}),
        )));
    }

    let pool = call.ctx.app.db.default_pool();
    let sis_source_id: Option<String> = match sis_param {
        Some(val) if manage_sis => {
            if let Some(ref s) = val {
                if Some(s.as_str()) == account.sis_source_id.as_deref() {
                    None
                } else if store::term_sis_taken(pool, account.id, s, None).await? {
                    let msg = format!("SIS ID \"{s}\" is already in use");
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({"errors": {"sis_source_id": [{"attribute": "sis_source_id", "message": msg, "type": msg}]}}),
                    )));
                } else {
                    Some(s.clone())
                }
            } else {
                None
            }
        }
        _ => None,
    };

    let now = call.ctx.clock.now_naive();
    let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), account.id).await?;
    let local_account = scope.stored(account.id)?;
    let mut term = store::insert_term(
        &mut *scope.tx,
        local_account,
        name.as_deref(),
        sis_source_id.as_deref(),
        start_at,
        end_at,
        now,
    )
    .await?;
    let mut saved_overrides = Vec::with_capacity(overrides.len());
    for ov in &overrides {
        let mut row = store::upsert_term_override(
            &mut *scope.tx,
            term.id,
            local_account,
            local_account,
            ov.enrollment_type,
            ov.start_at,
            ov.end_at,
            now,
        )
        .await?;
        row.id = scope.returned(row.id)?;
        row.enrollment_term_id = row.enrollment_term_id.map(|id| scope.returned(id)).transpose()?;
        saved_overrides.push(row);
    }
    term.id = scope.returned(term.id)?;
    term.root_account_id = scope.returned(term.root_account_id)?;
    term.grading_period_group_id = term.grading_period_group_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;

    if is_api {
        let includes = vec!["overrides".to_string()];
        Ok(call.json(term_api_json(&term, read_sis, manage_sis, &includes, Some(&saved_overrides), None, None)))
    } else {
        Ok(call.json(term_web_json(&term, Some(&saved_overrides), true)))
    }
}

pub async fn update(call: Call, raw_account: String, raw_id: String, is_api: bool, lang: Option<String>) -> Outcome {
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let (account, read_sis, manage_sis) =
        match load_account_for_terms_write(&call, &raw_account, is_api, lang.as_deref()).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    let term = match api_find_term(&call, account.id, term_id(&raw_id, is_api)?).await? {
        Ok(t) if t.workflow_state != "deleted" => t,
        Ok(_) => return Ok(call.error(ApiError::NotFound)),
        Err(res) => return Ok(res),
    };
    match call.params.require("enrollment_term") {
        Ok(Param::Hash(_)) => {}
        Ok(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Err(e) if is_api => return Ok(call.error(e)),
        Err(_) => return Err(Fallback::parameter_missing_at(crate::page::error_pages::ErrorAt::new("Account", account.id, None))),
    }
    let respect_stickiness = call.params.has("override_sis_stickiness") && !call.params.boolean("override_sis_stickiness");
    let stuck_fields: Vec<&str> = if respect_stickiness {
        term.stuck_sis_fields.as_deref().unwrap_or("").split(',').filter(|s| !s.is_empty()).collect()
    } else {
        Vec::new()
    };
    let allow_name = !stuck_fields.contains(&"name");
    let allow_start = !stuck_fields.contains(&"start_at");
    let allow_end = !stuck_fields.contains(&"end_at");
    let overrides = match parse_overrides(&call, &zone, now)? {
        Ok(o) => o,
        Err(res) => return Ok(res),
    };
    let sis_param = match check_sis_id_param(&call)? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };

    let new_name = if allow_name && call.params.has("enrollment_term[name]") {
        call.params.get("enrollment_term[name]").map(str::to_string)
    } else {
        term.name.clone()
    };
    let new_start = if allow_start && call.params.has("enrollment_term[start_at]") {
        parse_optional_datetime(&zone, now, call.params.value("enrollment_term[start_at]"))?
    } else {
        term.start_at
    };
    let new_end = if allow_end && call.params.has("enrollment_term[end_at]") {
        parse_optional_datetime(&zone, now, call.params.value("enrollment_term[end_at]"))?
    } else {
        term.end_at
    };

    // `validate_dates`: checks submitted (permitted) params + submitted overrides.
    let submitted_start = if allow_start {
        parse_optional_datetime(&zone, now, call.params.value("enrollment_term[start_at]"))?
    } else {
        None
    };
    let submitted_end = if allow_end {
        parse_optional_datetime(&zone, now, call.params.value("enrollment_term[end_at]"))?
    } else {
        None
    };
    let invalid_dates = (submitted_start.is_some() && submitted_end.is_some() && submitted_end < submitted_start)
        || overrides
            .iter()
            .any(|o| o.start_at.is_some() && o.end_at.is_some() && o.end_at < o.start_at);
    if invalid_dates {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"errors": {"base": [{"attribute": null, "message": "End dates cannot be before start dates", "type": "End dates cannot be before start dates"}]}}),
        )));
    }

    let pool = call.ctx.app.db.default_pool();
    // `prevent_default_term_name_change`
    if new_name != term.name && term.name.as_deref() == Some("Default Term") {
        if store::default_term_id(pool, account.id).await? == Some(term.id) {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": {"name": [{"attribute": "name", "message": "Cannot change the default term name", "type": "Cannot change the default term name"}]}}),
            )));
        }
    }

    // `update_courses_and_states_later`: a term date change, then each
    // override whose save changed it, touch the term's courses and
    // recalculate its enrollments' states (the override's type only)
    let term_dates_changed = new_start != term.start_at || new_end != term.end_at;
    let old_overrides = store::term_overrides(pool, &[term.id]).await?;
    let changed_types: Vec<&str> = overrides
        .iter()
        .filter(|ov| {
            old_overrides
                .iter()
                .find(|o| o.enrollment_type.as_deref() == Some(ov.enrollment_type))
                .is_none_or(|o| o.start_at != ov.start_at || o.end_at != ov.end_at)
        })
        .map(|ov| ov.enrollment_type)
        .collect();
    let courses = if term_dates_changed || !changed_types.is_empty() {
        store::term_courses(pool, term.id).await?
    } else {
        vec![]
    };
    let mut new_sis = term.sis_source_id.clone();
    if let Some(val) = sis_param {
        if manage_sis {
            let differs_from_account = val.as_deref() != account.sis_source_id.as_deref();
            if differs_from_account || val.is_none() {
                if let Some(ref s) = val {
                    if val != term.sis_source_id && store::term_sis_taken(pool, account.id, s, Some(term.id)).await? {
                        let msg = format!("SIS ID \"{s}\" is already in use");
                        return Ok(call.error(ApiError::Json(
                            StatusCode::BAD_REQUEST,
                            json!({"errors": {"sis_source_id": [{"attribute": "sis_source_id", "message": msg, "type": msg}]}}),
                        )));
                    }
                }
                new_sis = val;
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), account.id).await?;
    let local_term = scope.stored(term.id)?;
    let local_account = scope.stored(account.id)?;
    let mut updated = store::update_term(
        &mut *scope.tx,
        local_term,
        new_name.as_deref(),
        new_sis.as_deref(),
        new_start,
        new_end,
        now,
    )
    .await?;
    for ov in &overrides {
        store::upsert_term_override(
            &mut *scope.tx,
            local_term,
            local_account,
            local_account,
            ov.enrollment_type,
            ov.start_at,
            ov.end_at,
            now,
        )
        .await?;
    }
    updated.id = scope.returned(updated.id)?;
    updated.root_account_id = scope.returned(updated.root_account_id)?;
    updated.grading_period_group_id = updated.grading_period_group_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;
    if !courses.is_empty() {
        store::touch_term_courses(call.ctx.app.db.login_pool(), term.id, now).await?;
        let kinds = term_dates_changed.then_some(None).into_iter().chain(changed_types.iter().map(|t| Some(*t)));
        for kind in kinds {
            for (course_id, ..) in &courses {
                crate::routes::courses::recalculate_course_enrollment_states_of(pool, *course_id, kind, now).await.map_err(crate::api::Fallback::after_write)?;
            }
        }
    }
    // terms#update republishes paced courses after a term date change
    if term_dates_changed {
        let paces = store::term_paced_course_pace_ids(pool, term.id).await.map_err(Fallback::after_write)?;
        super::create_publish_progresses(&call, &paces).await?;
    }
    let mut all_overrides = store::term_overrides(pool, &[term.id]).await?;
    // the overrides this request saved render their in-memory stuck set: the
    // fields stuck before, then the newly changed ones (the column is sorted)
    for ov in &overrides {
        let old = old_overrides.iter().find(|o| o.enrollment_type.as_deref() == Some(ov.enrollment_type));
        let mut order: Vec<String> = old
            .and_then(|o| o.stuck_sis_fields.as_deref())
            .unwrap_or("")
            .split(',')
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect();
        let (old_start, old_end) = old.map_or((None, None), |o| (o.start_at, o.end_at));
        for (f, changed) in [("start_at", ov.start_at != old_start), ("end_at", ov.end_at != old_end)] {
            if changed && !order.iter().any(|x| x == f) {
                order.push(f.to_string());
            }
        }
        if let Some(row) = all_overrides.iter_mut().find(|o| o.enrollment_type.as_deref() == Some(ov.enrollment_type)) {
            row.stuck_sis_fields = (!order.is_empty()).then(|| order.join(","));
        }
    }

    if is_api {
        let includes = vec!["overrides".to_string()];
        Ok(call.json(term_api_json(
            &updated,
            read_sis,
            manage_sis,
            &includes,
            Some(&all_overrides),
            None,
            None,
        )))
    } else {
        Ok(call.json(term_web_json(&updated, Some(&all_overrides), true)))
    }
}

pub async fn destroy(call: Call, raw_account: String, raw_id: String, is_api: bool, lang: Option<String>) -> Outcome {
    let (account, read_sis, manage_sis) =
        match load_account_for_terms_write(&call, &raw_account, is_api, lang.as_deref()).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    let term = match api_find_term(&call, account.id, term_id(&raw_id, is_api)?).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    if term.workflow_state != "deleted" {
        if term.name.as_deref() == Some("Default Term") {
            let msg = "Cannot delete the default term";
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": {"workflow_state": [{"attribute": "workflow_state", "message": msg, "type": msg}]}}),
            )));
        }
        if store::term_has_active_courses(pool, term.id).await? {
            let msg = "Cannot delete a term with active courses";
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({"errors": {"workflow_state": [{"attribute": "workflow_state", "message": msg, "type": msg}]}}),
            )));
        }
    }
    let now = call.ctx.clock.now_naive();
    let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), account.id).await?;
    let local_term = scope.stored(term.id)?;
    let mut deleted = store::soft_delete_term(&mut *scope.tx, local_term, now).await?;
    deleted.id = scope.returned(deleted.id)?;
    deleted.root_account_id = scope.returned(deleted.root_account_id)?;
    deleted.grading_period_group_id = deleted.grading_period_group_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;

    if is_api {
        Ok(call.json(term_api_json(&deleted, read_sis, manage_sis, &[], None, None, None)))
    } else {
        Ok(call.json(term_web_json(&deleted, None, false)))
    }
}

const TERMS_HTML_PER_PAGE: usize = 20;

fn masked_csrf(token: &canvas_core::csrf::Raw) -> String {
    let mut pad = [0u8; 32];
    let _ = getrandom::fill(&mut pad);
    canvas_core::csrf::mask(token, pad)
}

fn render_bold_md(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    let mut bold = false;
    for part in raw.split("**") {
        if bold {
            out.push_str("<strong>");
            out.push_str(&html_escape(part));
            out.push_str("</strong>");
        } else {
            out.push_str(&html_escape(part));
        }
        bold = !bold;
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn render_timespan(
    out: &mut String,
    l: &str,
    start_at: Option<crate::time_parse::WideTime>,
    end_at: Option<crate::time_parse::WideTime>,
    now: NaiveDateTime,
    key: &str,
    start_tooltip: &str,
    end_tooltip: &str,
    date_class_prefix: &str,
    whenever_start: bool,
    whenever_end: bool,
) {
    let unspec = crate::i18n::t(l, "terms_api.timespan.date.unspecified", "whenever", &[]);
    let term_start_lbl = crate::i18n::t(l, "terms_api.timespan.date.term_start", "term start", &[]);
    let term_end_lbl = crate::i18n::t(l, "terms_api.timespan.date.term_end", "term end", &[]);
    let start_full = start_at
        .map(|d| crate::page::dates::event(d, now))
        .unwrap_or_else(|| if whenever_start { unspec.clone() } else { term_start_lbl });
    let start_long = start_at
        .map(|d| crate::page::dates::event(d, now))
        .unwrap_or_default();
    let end_full = end_at
        .map(|d| crate::page::dates::event(d, now))
        .unwrap_or_else(|| if whenever_end { unspec } else { term_end_lbl });
    let end_long = end_at
        .map(|d| crate::page::dates::event(d, now))
        .unwrap_or_default();
    let sr_prompt = html_escape(&crate::i18n::datepicker_screenreader_prompt(l));
    let fmt_title = html_escape(&crate::i18n::t(l, "helpers.accessible_date_format", "YYYY-MM-DD hh:mm", &[]));

    let start_td = format!(
        "    <td class=\"start_date\">\n\
           <div class=\"show_term\">\n\
             <span class=\"{date_class_prefix}start_at\">{}</span>\n\
           </div>\n\
           <div class=\"edit_term\">\n\
             <div class=\"date_field_container\">\n\
               <label class=\"screenreader-only\">\n\
                 {} {sr_prompt}\n\
               </label>\n\
               <input type=\"text\"\n\
                 name=\"enrollment_term{key}[start_at]\"\n\
                 value=\"{}\"\n\
                 class=\"date_field\"\n\
                 style=\"width: 120px;\"\n\
                 title=\"{fmt_title}\"\n\
                 data-tooltip />\n\
             </div>\n\
           </div>\n\
         </td>\n",
        html_escape(&start_full),
        html_escape(start_tooltip),
        html_escape(&start_long),
    );
    let end_td = format!(
        "    <td class=\"end_date\">\n\
           <div class=\"show_term\">\n\
             <span class=\"{date_class_prefix}end_at\">{}</span>\n\
           </div>\n\
           <div class=\"edit_term\">\n\
             <div class=\"date_field_container\">\n\
               <label class=\"screenreader-only\">\n\
                 {} {sr_prompt}\n\
               </label>\n\
               <input\n\
                 type=\"text\"\n\
                 name=\"enrollment_term{key}[end_at]\"\n\
                 value=\"{}\"\n\
                 class=\"date_field\"\n\
                 style=\"width: 120px;\"\n\
                 title=\"{fmt_title}\"\n\
                 data-tooltip />\n\
             </div>\n\
           </div>\n\
         </td>\n",
        html_escape(&end_full),
        html_escape(end_tooltip),
        html_escape(&end_long),
    );
    let raw_ts = crate::i18n::t(l, "terms_api.timespan.timespan", "%{start_at} *to* %{end_at}", &[]);
    let mut wrapped = String::with_capacity(raw_ts.len() + 32);
    let mut in_star = false;
    for part in raw_ts.split('*') {
        if in_star {
            wrapped.push_str("<td>\n  &nbsp;");
            wrapped.push_str(&html_escape(part));
            wrapped.push_str("&nbsp;\n</td>\n");
        } else {
            wrapped.push_str(&html_escape(part));
        }
        in_star = !in_star;
    }
    let rendered = wrapped
        .replace("%{start_at}", &start_td)
        .replace("%{end_at}", &end_td);
    out.push_str(&rendered);
}

#[allow(clippy::too_many_arguments)]
fn render_term_row(
    out: &mut String,
    l: &str,
    account_id: i64,
    account_name: &str,
    term: Option<&TermRow>,
    default_term_id: Option<i64>,
    overrides: &[TermOverrideRow],
    course_count: i64,
    gpg_titles: &HashMap<i64, Option<String>>,
    read_sis: bool,
    manage_sis: bool,
    csrf: &str,
    now: NaiveDateTime,
) {
    let tr_id = term.map(|t| t.id.to_string()).unwrap_or_else(|| "blank".to_string());
    let style = if term.is_some() { "" } else { "display: none;" };
    out.push_str(&format!("<tr class=\"term\" id=\"term_{tr_id}\" style=\"{style}\">\n"));
    out.push_str("  <td class=\"header\">\n");
    let default_term_name = crate::i18n::t(l, "account.default_term_name", "Default Term", &[]);
    let resolved_name = term.and_then(|t| t.name.as_deref()).map(|n| {
        if n == "Default Term" {
            default_term_name.as_str()
        } else {
            n
        }
    });
    let display_name_html = match resolved_name {
        Some(n) => html_escape(n),
        None => "&nbsp;".to_string(),
    };
    out.push_str(&format!(
        "    <div class=\"show_term\">\n      <span class=\"name\">{display_name_html}</span>\n    </div>\n\
             <div class=\"show_term\" style=\"font-size: 0.8em;\">\n"
    ));
    let sis_opt = term.and_then(|t| t.sis_source_id.as_deref());
    if (sis_opt.is_some() && read_sis) || manage_sis {
        let sis_esc = html_escape(sis_opt.unwrap_or(""));
        let sis_lbl = html_escape(&crate::i18n::before_label(
            l,
            &crate::i18n::t(l, "terms_api.term.labels.sis_id", "SIS ID", &[]),
        ));
        out.push_str(&format!(
            "      <div style=\"font-size: 0.8em;\">\n\
                     {sis_lbl} <span class=\"sis_source_id\">{sis_esc}</span>\n\
                   </div>\n"
        ));
    }
    if let Some(t) = term {
        if let Some(gid) = t.grading_period_group_id {
            if let Some(title_opt) = gpg_titles.get(&gid) {
                let title_text = match title_opt.as_deref() {
                    Some(s) if !s.trim().is_empty() => s.to_string(),
                    _ => crate::i18n::t_inferred(
                        l,
                        "Grading Period Set for %{account_name}",
                        &[("account_name", account_name)],
                    ),
                };
                let gps_lbl = html_escape(&crate::i18n::before_label(
                    l,
                    &crate::i18n::t(l, "terms_api.term.labels.grading_period_set_title", "Grading Period Set", &[]),
                ));
                out.push_str(&format!(
                    "      <div style=\"font-size: 0.8em;\">\n\
                             {gps_lbl}\n\
                             <span class=\"grading_period_set_title\">\n\
                               <a href=\"/accounts/{account_id}/grading_standards\">{}</a>\n\
                             </span>\n\
                           </div>\n",
                    html_escape(&title_text)
                ));
            }
        }
    }
    let filter_suffix = term.map(|t| t.id.to_string()).unwrap_or_else(|| "new".to_string());
    let filter_href = match term {
        Some(t) => format!("/accounts/{account_id}?enrollment_term_id={}", t.id),
        None => format!("/accounts/{account_id}"),
    };
    let count_label = html_escape(&crate::i18n::t_count(
        l,
        "terms_api.term.course_count",
        "1 Course",
        "%{count} Courses",
        course_count,
        &[],
    ));
    out.push_str(&format!(
        "      <a id=\"filter_link_{filter_suffix}\" class=\"filter_link\" target=\"_blank\" href=\"{filter_href}\">\n\
                 {count_label}\n\
               </a><br/>\n\
             </div>\n"
    ));

    let (form_id, form_action, method_input) = match term {
        Some(t) => (
            format!("edit_enrollment_term_{}", t.id),
            format!("/accounts/{account_id}/terms/{}", t.id),
            "<input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />",
        ),
        None => (
            "new_enrollment_term".to_string(),
            format!("/accounts/{account_id}/terms"),
            "",
        ),
    };
    let is_default = term.is_some() && term.map(|t| t.id) == default_term_id;
    let disabled_attr = if is_default { " disabled=\"disabled\"" } else { "" };
    let name_val_attr = resolved_name
        .map(|n| format!(" value=\"{}\"", html_escape(n)))
        .unwrap_or_default();
    let csrf_input = if csrf.is_empty() {
        String::new()
    } else {
        format!(
            "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
            html_escape(csrf)
        )
    };
    let term_name_lbl = html_escape(&crate::i18n::t(l, "terms_api.term.name", "Term Name:", &[]));
    out.push_str(&format!(
        "    <form class=\"enrollment_term_form\" id=\"{form_id}\" action=\"{form_action}\" accept-charset=\"UTF-8\" method=\"post\">\
             <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\
             {method_input}{csrf_input}\n\
               <div class=\"control-group edit_term\">\n\
                 <label class=\"control-label\" for=enrollment_term_name_{filter_suffix}>{term_name_lbl}</label>\n\
                 <div class=\"controls\">\n\
                   <input id=\"enrollment_term_name_{filter_suffix}\" class=\"input-large\"{disabled_attr} type=\"text\"{name_val_attr} name=\"enrollment_term[name]\" />\n\
                 </div>\n\
               </div>\n"
    ));
    if manage_sis {
        let sis_val_attr = sis_opt
            .map(|s| format!(" value=\"{}\"", html_escape(s)))
            .unwrap_or_default();
        let sis_id_lbl = html_escape(&crate::i18n::t(l, "terms_api.term.sis_source_id", "SIS ID:", &[]));
        out.push_str(&format!(
            "      <div class=\"control-group edit_term\">\n\
                     <label class=\"control-label\" for=enrollment_term_sis_source_id_{filter_suffix}>{sis_id_lbl}</label>\n\
                     <div class=\"controls\">\n\
                       <input id=\"enrollment_term_sis_source_id_{filter_suffix}\" class=\"input-large\" type=\"text\"{sis_val_attr} name=\"enrollment_term[sis_source_id]\" />\n\
                     </div>\n\
                   </div>\n"
        ));
    }
    let runs_from = render_bold_md(&crate::i18n::t(
        l,
        "terms_api.term.term_runs_from",
        "**Term Runs** from",
        &[],
    ));
    let term_starts_tip = crate::i18n::t(l, "terms_api.term.titles.term_starts", "Term starts", &[]);
    let term_ends_tip = crate::i18n::t(l, "terms_api.term.titles.term_ends", "Term ends", &[]);
    out.push_str(&format!(
        "    </form>\n  </td>\n  <td class=\"permissions\">\n    <table>\n      <tr class=\"general_dates\">\n        <td>\n          {runs_from}&nbsp;\n        </td>\n"
    ));
    render_timespan(
        out,
        l,
        term.and_then(|t| t.start_at),
        term.and_then(|t| t.end_at),
        now,
        "",
        &term_starts_tip,
        &term_ends_tip,
        "",
        true,
        true,
    );
    out.push_str("      </tr>\n");

    let types: &[(&str, &str, &str, &str, &str, &str, &str, &str, bool)] = &[
        (
            "StudentEnrollment",
            "student_enrollment",
            "terms_api.term.tooltips.term_starts_students",
            "For students the term starts",
            "terms_api.term.tooltips.term_ends_students",
            "For students the term ends",
            "terms_api.term.labels.students_can_access_from",
            "**Students** can access from",
            false,
        ),
        (
            "TeacherEnrollment",
            "teacher_enrollment",
            "terms_api.term.tooltips.term_starts_teachers",
            "For teachers the term starts",
            "terms_api.term.tooltips.term_ends_teachers",
            "For teachers the term ends",
            "terms_api.term.labels.teachers_can_access_from",
            "**Teachers** can access from",
            true,
        ),
        (
            "TaEnrollment",
            "ta_enrollment",
            "terms_api.term.tooltips.term_starts_tas",
            "For TAs the term starts",
            "terms_api.term.tooltips.term_ends_tas",
            "For TAs the term ends",
            "terms_api.term.labels.tas_can_access_from",
            "**TAs** can access from",
            true,
        ),
        (
            "DesignerEnrollment",
            "designer_enrollment",
            "terms_api.term.tooltips.term_starts_designers",
            "For designers the term starts",
            "terms_api.term.tooltips.term_ends_designers",
            "For designers the term ends",
            "terms_api.term.labels.designers_can_access_from",
            "**Designers** can access from",
            true,
        ),
    ];
    for &(et_class, et_under, sk, sd, ek, ed, lk, ld, start_whenever) in types {
        let ov = if term.is_some() {
            overrides.iter().find(|o| {
                o.context_type.as_deref() == Some("Account")
                    && o.context_id == account_id
                    && o.enrollment_type.as_deref() == Some(et_class)
            })
        } else {
            None
        };
        let label = render_bold_md(&crate::i18n::t(l, lk, ld, &[]));
        let start_tip = crate::i18n::t(l, sk, sd, &[]);
        let end_tip = crate::i18n::t(l, ek, ed, &[]);
        out.push_str(&format!(
            "      <tr class=\"{et_under}_dates\">\n        <td>\n          {label}\n          &nbsp;\n        </td>\n"
        ));
        render_timespan(
            out,
            l,
            ov.and_then(|o| o.start_at),
            ov.and_then(|o| o.end_at),
            now,
            &format!("[overrides][{et_under}]"),
            &start_tip,
            &end_tip,
            &format!("{et_under}_"),
            start_whenever,
            false,
        );
        out.push_str("      </tr>\n");
    }

    let cancel_lbl = html_escape(&crate::i18n::t(l, "buttons.cancel", "Cancel", &[]));
    let submit_label = html_escape(&if term.is_some() {
        crate::i18n::t(l, "terms_api.term.buttons.update", "Update Term", &[])
    } else {
        crate::i18n::t(l, "terms_api.term.buttons.add", "Add Term", &[])
    });
    out.push_str(&format!(
        "      <tr class=\"edit-buttons\">\n\
                 <td></td>\n\
                 <td></td>\n\
                 <td></td>\n\
                 <td class=\"edit_term edit_term_buttons\">\n\
                   <button class=\"btn button-secondary cancel_button\" type=\"button\">{cancel_lbl}</button>\n\
                   <button class=\"btn btn-primary submit_button\" type=\"button\">{submit_label}</button>\n"
    ));
    if term.is_some() {
        let pacing_note = html_escape(&crate::i18n::t_inferred(
            l,
            "Changing the course participation will republish all course pacing with any new dates using term participation.",
            &[],
        ));
        out.push_str(&format!("          <div>{pacing_note}</div>\n"));
    }
    out.push_str("        </td>\n      </tr>\n    </table>\n  </td>\n  <td class=\"links\">\n");
    let raw_name = resolved_name.unwrap_or("");
    let edit_title = html_escape(&crate::i18n::t_inferred(l, "Edit Term %{name}", &[("name", raw_name)]));
    let del_title = html_escape(&crate::i18n::t_inferred(l, "Delete Term %{name}", &[("name", raw_name)]));
    out.push_str(&format!(
        "    <button class=\"edit_term_link Button--icon-action\" title=\"{edit_title}\"><i class=\"icon-edit\"></i></button>\n"
    ));
    if term.is_some() && course_count > 0 {
        out.push_str(&format!(
            "    <button class=\"cant_delete_term_link Button--icon-action\" title=\"{del_title}\"><i class=\"icon-end\"></i></button>\n"
        ));
    } else if !is_default {
        out.push_str(&format!(
            "    <button class=\"delete_term_link Button--icon-action\" title=\"{del_title}\"><i class=\"icon-trash\"></i></button>\n"
        ));
    }
    out.push_str("  </td>\n</tr>\n");
}

pub async fn web_index_html(mut req: Req, raw_account: String) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_account)?;
    let Some(account_id) = crate::api::find::account_id(&req.ctx, &raw_account).await? else {
        return Err(Fallback::NOT_FOUND);
    };

    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(
        &req,
        &shell,
        account_id,
        &["read_terms", "manage_account_settings", "read_sis", "manage_sis"],
    )
    .await?;
    shell.configure_dates()?;

    // `require_root_account` before_action rejects non-root accounts with 400 JSON.
    let is_root = ctx.account.root_account_id.filter(|&r| r != 0).is_none();
    if !is_root {
        return Ok(crate::api::Encoding::default().render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Terms only belong to root_accounts." }),
        ));
    }
    if !ctx.can("read_terms") || !ctx.can("manage_account_settings") {
        return Err(match req.ctx.login { None => Fallback::LOGIN_REQUIRED, Some(_) => Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Account", account_id, None) }) });
    }

    let pool = req.ctx.app.db.default_pool();
    let term_name = req.params.get("term_name").filter(|s| !s.trim().is_empty());
    let mut terms = store::list_active_terms_for_html(pool, account_id, term_name).await?;
    // `@terms.paginate(per_page: PER_PAGE, page: params[:page])`: a page that
    // isn't a positive number, or one past the last, is `Folio::InvalidPage`
    let page = crate::api::paginate::Page::from_params(&req.params, terms.len())
        .map(|p| crate::api::paginate::Page { per_page: TERMS_HTML_PER_PAGE as i64, ..p })
        .filter(|p| p.current == 1 || p.current <= p.last())
        .ok_or_else(|| Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Account", account_id, None)))?;

    // Look up default_enrollment_term (Rails' `default_enrollment_term` creates it if missing).
    let default_term_id = match terms
        .iter()
        .find(|t| t.name.as_deref() == Some("Default Term"))
        .map(|t| t.id)
    {
        Some(id) => id,
        None => {
            let id = store::ensure_default_term_id(pool, account_id, req.ctx.clock.now_naive()).await?;
            if term_name.is_none() {
                terms = store::list_active_terms_for_html(pool, account_id, None).await?;
            }
            id
        }
    };
    let page = crate::api::paginate::Page { total: terms.len() as i64, ..page };
    let total_pages = i64::try_from(page.last()).unwrap_or(i64::MAX);
    let current = i64::try_from(page.current).unwrap_or(i64::MAX);
    let terms: Vec<_> = terms.drain(page.range()).collect();
    let defaults = [("context_id", account_id.to_string()), ("context_type", "Account".to_string())];
    let pagination = crate::page::will_paginate::render(
        current,
        total_pages,
        |p| crate::page::will_paginate::href(&format!("/accounts/{account_id}/terms"), &req.params, &defaults, p),
        None,
    );

    let term_ids: Vec<i64> = terms.iter().map(|t| t.id).collect();
    let overrides_all = store::term_overrides(pool, &term_ids).await?;
    let mut ov_by_term: HashMap<i64, Vec<TermOverrideRow>> = HashMap::new();
    for o in overrides_all {
        if let Some(tid) = o.enrollment_term_id {
            ov_by_term.entry(tid).or_default().push(o);
        }
    }
    let course_counts: HashMap<i64, i64> = store::term_course_counts(pool, &term_ids)
        .await?
        .into_iter()
        .collect();
    let gpg_ids: Vec<i64> = terms.iter().filter_map(|t| t.grading_period_group_id).collect();
    let gpg_titles: HashMap<i64, Option<String>> = store::active_grading_period_group_titles(pool, &gpg_ids)
        .await?
        .into_iter()
        .collect();

    let account_name = ctx.account.name.clone().unwrap_or_default();
    let read_sis = ctx.can("read_sis");
    let manage_sis = ctx.can("manage_sis");
    let csrf = if req.ctx.csrf.protect {
        masked_csrf(&req.ctx.csrf.token)
    } else {
        String::new()
    };
    let now = req.ctx.clock.now_naive();

    let l = shell.locale.as_str();
    let h1 = html_escape(&crate::i18n::t(l, "terms_api.index.titles.term_details", "Term Details", &[]));
    let search_lbl = html_escape(&crate::i18n::t(l, "terms_api.index.terms_search_name", "Search by term name", &[]));
    let search_btn = html_escape(&crate::i18n::t(l, "buttons.search", "Search", &[]));
    let view_all = html_escape(&crate::i18n::t(l, "terms_api.index.terms_view_all", "View all terms", &[]));
    let add_new = html_escape(&crate::i18n::t(l, "terms_api.index.terms_add_new", "Add New Term", &[]));

    let mut content = String::with_capacity(8192);
    let term_name_val = html_escape(term_name.unwrap_or(""));
    content.push_str(&format!(
        "<h1>{h1}</h1>\n\n\
         <div class=\"terms-controls\">\n\
           <form class=\"edit_account\" id=\"edit_account_{account_id}\" action=\"/accounts/{account_id}/terms\" accept-charset=\"UTF-8\" method=\"get\">\
             <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n\
             <label for=\"term_search\">\n\
               {search_lbl}\n\
             </label>\n\
             <input id=\"term_search\"\n\
                    type=\"text\"\n\
                    name=\"term_name\"\n\
                    maxlength=\"50\"\n\
                    placeholder=\"{search_lbl} …\"\n\
                    value=\"{term_name_val}\">\n\
             <button type=\"submit\" class=\"btn\">\n\
               {search_btn}\n\
             </button>\n"
    ));
    if term_name.is_some() {
        content.push_str(&format!(
            "    <a id=\"view_all_terms\" href=\"/accounts/{account_id}/terms\">\n\
                   {view_all}\n\
                 </a>\n"
        ));
    }
    content.push_str(&format!(
        "  </form>\n\
           <button type=\"button\" class=\"btn button-secondary add_term_link\">\n\
             {add_new}\n\
           </button>\n\
         </div>\n\n\
         <div class=\"terms-wrapper\">\n"
    ));
    if terms.is_empty() {
        if let Some(tn) = term_name {
            let msg = html_escape(&crate::i18n::t(
                l,
                "terms_api.index.terms_no_results_name",
                "No terms found with name “%{name}”",
                &[("name", tn)],
            ));
            content.push_str(&format!("  <p>\n    {msg}\n  </p>\n"));
        } else {
            let msg = html_escape(&crate::i18n::t(l, "terms_api.index.terms_no_results", "No terms found", &[]));
            content.push_str(&format!("  <p>\n    {msg}\n  </p>\n"));
        }
    }
    content.push_str("  <table id=\"terms\">\n");
    for t in &terms {
        let ovs = ov_by_term.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
        let cnt = course_counts.get(&t.id).copied().unwrap_or(0);
        render_term_row(
            &mut content,
            l,
            account_id,
            &account_name,
            Some(t),
            Some(default_term_id),
            ovs,
            cnt,
            &gpg_titles,
            read_sis,
            manage_sis,
            &csrf,
            now,
        );
    }
    render_term_row(
        &mut content,
        l,
        account_id,
        &account_name,
        None,
        Some(default_term_id),
        &[],
        0,
        &gpg_titles,
        read_sis,
        manage_sis,
        &csrf,
        now,
    );
    content.push_str(&format!(
        "  </table>\n\
         </div>\n\n\
         <a href=\"/accounts/{account_id}/terms/%7B%7B%20id%20%7D%7D\"\n\
            class=\"term_url\"\n\
            style=\"display: none\"\n\
         >&nbsp;</a>\n"
    ));
    if !pagination.is_empty() {
        content.push_str(&format!("\n\n    {pagination}\n"));
    }

    let page_spec = ctx.page(HtmlPage {
        // `provide :page_title do %>\n  <%= t ... %>\n<% end %>`
        title: Some(format!(
            "  {}\n",
            crate::i18n::t(l, "terms_api.index.page_title", "%{account} Terms", &[("account", &account_name)])
        )),
        js_bundles: vec!["terms_index"],
        css_bundles: vec!["terms"],
        crumbs: vec![Crumb::text(crate::i18n::t_inferred(l, "Terms", &[]))],
        active_tab: Some("terms".into()),
        instui_topnav: true,
        js_env_from_view: true,
        content,
        ..Default::default()
    });
    page::render(&req, &shell, page_spec).await
}
