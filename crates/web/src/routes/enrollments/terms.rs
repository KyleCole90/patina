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
    api_find_account, api_find_term, check_english, format_iso8601_opt, is_root_account, parse_iso8601,
    strip_json_suffix, unauthorized_with_no_cache,
};
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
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
    m.insert("stuck_sis_fields".into(), t.stuck_sis_fields.clone().map_or(Value::Null, Into::into));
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
    m.insert("stuck_sis_fields".into(), o.stuck_sis_fields.clone().map_or(Value::Null, Into::into));
    json!({"enrollment_dates_override": Value::Object(m)})
}

async fn load_account_for_terms_api(
    call: &Call,
    raw_account: &str,
    lang: Option<&str>,
) -> Result<Result<(AccountRow, bool, bool), Response>, Fallback> {
    check_english(call, lang).await?;
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let account = match api_find_account(call, raw_account, true).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    if account.default_locale.is_some() {
        return Err(Fallback("account locale"));
    }
    if !is_root_account(&account) {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "Terms only belong to root_accounts."}),
        ))));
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
        return Ok(Err(unauthorized_with_no_cache(call)));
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
    let page = Page::from_params(params, all_terms.len()).ok_or(Fallback("terms invalid page"))?;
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
        let Some(default_id) = store::default_term_id(pool, account.id).await? else {
            return Err(Fallback("default_enrollment_term creation"));
        };
        let mut set: HashSet<i64> = store::term_ids_used_in_subaccount(pool, &shown_ids, account.id, valid_sub)
            .await?
            .into_iter()
            .collect();
        set.insert(default_id);
        Some(set)
    } else {
        None
    };

    let items: Vec<Value> = shown
        .iter()
        .map(|t| {
            term_api_json(
                t,
                read_sis,
                manage_sis,
                &includes,
                overrides_map.get(&t.id).map(Vec::as_slice),
                counts_map.get(&t.id).copied(),
                filtered_terms.as_ref().map(|s| s.contains(&t.id)),
            )
        })
        .collect();

    let base = format!("{}/api/v1/accounts/{}/terms", call.origin, account.id);
    let link = page.link_header(&base, params);
    Ok(api::with_link(call.json(json!({"enrollment_terms": items})), &link))
}

pub async fn api_show(call: Call, raw_account: String, raw_id: String, lang: Option<String>) -> Outcome {
    let (account, read_sis, manage_sis) = match load_account_for_terms_api(&call, &raw_account, lang.as_deref()).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let term = match api_find_term(&call, account.id, strip_json_suffix(&raw_id)?).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let overrides = store::term_overrides(pool, &[term.id]).await?;
    let counts = store::term_course_counts(pool, &[term.id]).await?;
    let count = counts.into_iter().next().map(|(_, c)| c).unwrap_or(0);
    let includes = vec!["course_count".to_string(), "overrides".to_string()];
    Ok(call.json(term_api_json(
        &term,
        read_sis,
        manage_sis,
        &includes,
        Some(&overrides),
        Some(count),
        None,
    )))
}

async fn load_account_for_terms_write(
    call: &Call,
    raw_account: &str,
    is_api: bool,
    lang: Option<&str>,
) -> Result<Result<(AccountRow, bool, bool), Response>, Fallback> {
    check_english(call, lang).await?;
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let account = match api_find_account(call, raw_account, true).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    if account.default_locale.is_some() {
        return Err(Fallback("account locale"));
    }
    if !is_root_account(&account) {
        if !is_api {
            return Err(Fallback("non-root account redirect on terms write"));
        }
        // `require_account_management(on_root_account: true)` redirects even on API; fall back so Rails matches status/location.
        return Err(Fallback("require_root_account_management redirect"));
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

fn parse_optional_datetime(param: Option<&Param>) -> Result<Option<NaiveDateTime>, Fallback> {
    match param {
        None | Some(Param::Null) => Ok(None),
        Some(p) => match p.text() {
            None => Err(Fallback("non-scalar datetime")),
            Some(s) if s.trim().is_empty() => Ok(None),
            Some(s) => parse_iso8601(s).map(Some).ok_or(Fallback("non-ISO8601 datetime")),
        },
    }
}

struct ParsedOverride {
    enrollment_type: &'static str,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
}

fn parse_overrides(call: &Call) -> Result<Result<Vec<ParsedOverride>, Response>, Fallback> {
    let Some(ov_param) = call.params.value("enrollment_term[overrides]") else {
        return Ok(Ok(vec![]));
    };
    if matches!(ov_param, Param::Null) {
        return Ok(Ok(vec![]));
    }
    let Param::Hash(map) = ov_param else {
        return Err(Fallback("non-hash overrides"));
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
            return Err(Fallback("non-hash override entry"));
        };
        let start_at = parse_optional_datetime(inner.get("start_at"))?;
        let end_at = parse_optional_datetime(inner.get("end_at"))?;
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
    let (account, read_sis, manage_sis) =
        match load_account_for_terms_write(&call, &raw_account, is_api, lang.as_deref()).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    if !matches!(call.params.value("enrollment_term"), Some(Param::Hash(h)) if !h.is_empty()) {
        return Err(Fallback("params.require(:enrollment_term)"));
    }
    let overrides = match parse_overrides(&call)? {
        Ok(o) => o,
        Err(res) => return Ok(res),
    };
    let sis_param = match check_sis_id_param(&call)? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let start_at = parse_optional_datetime(call.params.value("enrollment_term[start_at]"))?;
    let end_at = parse_optional_datetime(call.params.value("enrollment_term[end_at]"))?;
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
    let mut tx = pool.begin().await?;
    let term = store::insert_term(
        &mut *tx,
        account.id,
        name.as_deref(),
        sis_source_id.as_deref(),
        start_at,
        end_at,
        now,
    )
    .await?;
    let mut saved_overrides = Vec::with_capacity(overrides.len());
    for ov in &overrides {
        let row = store::upsert_term_override(
            &mut *tx,
            term.id,
            account.id,
            account.id,
            ov.enrollment_type,
            ov.start_at,
            ov.end_at,
            now,
        )
        .await?;
        saved_overrides.push(row);
    }
    tx.commit().await?;

    if is_api {
        let includes = vec!["overrides".to_string()];
        Ok(call.json(term_api_json(&term, read_sis, manage_sis, &includes, Some(&saved_overrides), None, None)))
    } else {
        Ok(call.json(term_web_json(&term, Some(&saved_overrides), true)))
    }
}

pub async fn update(call: Call, raw_account: String, raw_id: String, is_api: bool, lang: Option<String>) -> Outcome {
    let (account, read_sis, manage_sis) =
        match load_account_for_terms_write(&call, &raw_account, is_api, lang.as_deref()).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    let term = match api_find_term(&call, account.id, strip_json_suffix(&raw_id)?).await? {
        Ok(t) if t.workflow_state != "deleted" => t,
        Ok(_) => return Ok(call.error(ApiError::NotFound)),
        Err(res) => return Ok(res),
    };
    if !matches!(call.params.value("enrollment_term"), Some(Param::Hash(h)) if !h.is_empty()) {
        return Err(Fallback("params.require(:enrollment_term)"));
    }
    if call.params.has("override_sis_stickiness") && !call.params.boolean("override_sis_stickiness") {
        if term.stuck_sis_fields.as_deref().is_some_and(|s| !s.is_empty()) {
            return Err(Fallback("override_sis_stickiness on stuck term"));
        }
    }
    let overrides = match parse_overrides(&call)? {
        Ok(o) => o,
        Err(res) => return Ok(res),
    };
    let sis_param = match check_sis_id_param(&call)? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };

    let new_name = if call.params.has("enrollment_term[name]") {
        call.params.get("enrollment_term[name]").map(str::to_string)
    } else {
        term.name.clone()
    };
    let new_start = if call.params.has("enrollment_term[start_at]") {
        parse_optional_datetime(call.params.value("enrollment_term[start_at]"))?
    } else {
        term.start_at
    };
    let new_end = if call.params.has("enrollment_term[end_at]") {
        parse_optional_datetime(call.params.value("enrollment_term[end_at]"))?
    } else {
        term.end_at
    };

    // `validate_dates`: checks submitted params + submitted overrides.
    let submitted_start = parse_optional_datetime(call.params.value("enrollment_term[start_at]"))?;
    let submitted_end = parse_optional_datetime(call.params.value("enrollment_term[end_at]"))?;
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

    let dates_changed = new_start != term.start_at || new_end != term.end_at || !overrides.is_empty();
    if dates_changed && store::term_has_any_courses(pool, term.id).await? {
        return Err(Fallback("term date change with courses (touch/enrollment states/course paces)"));
    }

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
    let mut tx = pool.begin().await?;
    let updated = store::update_term(
        &mut *tx,
        term.id,
        new_name.as_deref(),
        new_sis.as_deref(),
        new_start,
        new_end,
        now,
    )
    .await?;
    for ov in &overrides {
        store::upsert_term_override(
            &mut *tx,
            term.id,
            account.id,
            account.id,
            ov.enrollment_type,
            ov.start_at,
            ov.end_at,
            now,
        )
        .await?;
    }
    tx.commit().await?;
    let all_overrides = store::term_overrides(pool, &[term.id]).await?;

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
    let term = match api_find_term(&call, account.id, strip_json_suffix(&raw_id)?).await? {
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
    let mut tx = pool.begin().await?;
    let deleted = store::soft_delete_term(&mut *tx, term.id, now).await?;
    tx.commit().await?;

    if is_api {
        Ok(call.json(term_api_json(&deleted, read_sis, manage_sis, &[], None, None, None)))
    } else {
        Ok(call.json(term_web_json(&deleted, None, false)))
    }
}
