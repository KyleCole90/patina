//! The part of `routes::courses::settings` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/settings.rs.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::courses_rows as cdb;
use canvas_db::courses_rows::AccountChainRow;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api;
use crate::api::{Call, Fallback};
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user,
    strip_json, unauthorized,
};

pub async fn new_quizzes_selection_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| new_quizzes_selection_update_action(call, id, lang)).await
}

pub async fn new_quizzes_selection_update_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, strip_json(&raw), true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_edit = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !can_edit {
        return Ok(unauthorized(&call));
    }

    let enabled = flag_enabled(&call, ContextRef::Account(course.root_account_id), "newquizzes_on_quiz_page").await?;
    if !enabled {
        return Ok(axum::response::Response::builder()
            .status(axum::http::StatusCode::NO_CONTENT)
            .body(axum::body::Body::empty())
            .expect("empty 204"));
    }
    let existing_settings = decode_settings_yaml(course.settings.as_deref())?;
    let selected = call.params.get("newquizzes_engine_selected").map(str::to_string);
    let now = call.ctx.clock.now_naive();
    let exp = now.date() + chrono::Duration::days(30);
    let exp_yaml = yaml::Date {
        year: chrono::Datelike::year(&exp),
        month: chrono::Datelike::month(&exp) as u8,
        day: chrono::Datelike::day(&exp) as u8,
    };
    let sel_val = match &selected {
        Some(s) => YamlVal::Str(s.clone()),
        None => YamlVal::Nil,
    };
    let sel_obj = YamlVal::Hash(vec![
        (YamlVal::Symbol("newquizzes_engine_selected".into()), sel_val),
        (YamlVal::Symbol("expiration".into()), YamlVal::Date(exp_yaml)),
    ]);
    // `update_user_engine_choice`: `{ user_id: sel_obj }.reverse_merge!(old[:engine_selected])`
    let mut engine_entries = vec![(YamlVal::Symbol("user_id".into()), sel_obj)];
    if let Some(YamlVal::Hash(prev) | YamlVal::HashWithIndifferentAccess(prev)) =
        get_yaml_val(&existing_settings, "engine_selected")
    {
        for (k, v) in prev {
            if !matches!(k, YamlVal::Symbol(s) if s == "user_id") {
                engine_entries.push((k.clone(), v.clone()));
            }
        }
    }
    let mut new_entries = vec![(
        YamlVal::Symbol("engine_selected".into()),
        YamlVal::Hash(engine_entries),
    )];
    // `new_settings.reverse_merge!(old_settings)`
    for (k, v) in existing_settings {
        if !matches!(&k, YamlVal::Symbol(s) if s == "engine_selected") {
            new_entries.push((k, v));
        }
    }
    let mut out = Map::new();
    for (k, v) in &new_entries {
        out.insert(yaml_key_to_string(k), yaml_to_json(Some(v)));
    }
    let encoded = yaml::encode(&YamlVal::Hash(new_entries));
    let pool = call.ctx.app.db.default_pool();
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    cdb::save_course_settings_yaml_only(&mut conn, course.id, &encoded, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(Value::Object(out)))
}

pub async fn flag_enabled(call: &Call, ctx: ContextRef, name: &str) -> Result<bool, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    flag_enabled_in(&env, ctx, name).await
}

pub async fn flag_enabled_in(env: &Env<'_>, ctx: ContextRef, name: &str) -> Result<bool, Fallback> {
    let target = Target::load(env, ctx)
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("feature flag target missing"))?;
    env.feature_enabled(&target, name)
        .await
        .map_err(crate::routes::courses::flag_error)
}

pub fn decode_settings_yaml(raw: Option<&str>) -> Result<Vec<(YamlVal, YamlVal)>, Fallback> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(raw)? {
        YamlVal::Hash(entries) | YamlVal::HashWithIndifferentAccess(entries) => Ok(entries),
        YamlVal::Nil => Ok(vec![]),
        _ => Err(Fallback::raised(
            "ActiveRecord::SerializationTypeMismatch",
            "Attribute was supposed to be a Hash".into(),
        )),
    }
}

pub fn yaml_key_to_string(k: &YamlVal) -> String {
    match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) | YamlVal::BigDecimal(s) => s.clone(),
        YamlVal::Int(n) => n.to_string(),
        YamlVal::Float(f) => f.to_string(),
        YamlVal::Bool(b) => b.to_string(),
        YamlVal::Nil => String::new(),
        YamlVal::Date(d) => format!("{:04}-{:02}-{:02}", d.year, d.month, d.day),
        YamlVal::Time(t) | YamlVal::DateTime(t) => format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        ),
        _ => String::new(),
    }
}

pub fn bool_setting(s: &Settings, key: &str, default: bool) -> Result<bool, Fallback> {
    Ok(match s.get(key) {
        None => default,
        Some(yaml_rust2::Yaml::Boolean(b)) => *b,
        Some(_) => true,
    })
}

/// Resolves an `Account` inheritable boolean setting (`{ value, locked }`) across the chain
/// (chain is ordered `[account, parent, ..., root]`, so we fold from root down to account).
pub fn resolve_inherited_bool(
    chain: &[AccountChainRow],
    key: &str,
    default: bool,
) -> Result<(bool, bool), Fallback> {
    let mut val = default;
    let mut locked = false;
    for acct in chain.iter().rev() {
        let Some(raw) = acct.settings.as_deref() else {
            continue;
        };
        if !raw.contains(key) {
            continue;
        }
        let doc = crate::api::raised::yaml(raw)?;
        let Some(entry) = doc.get(key) else {
            continue;
        };
        if matches!(entry, YamlVal::Nil) || locked {
            continue;
        }
        match entry {
            YamlVal::Hash(_) | YamlVal::HashWithIndifferentAccess(_) => {
                if let Some(v) = entry.get("value") {
                    match v {
                        YamlVal::Bool(b) => val = *b,
                        YamlVal::Nil => {}
                        _ => val = true,
                    }
                }
                if let Some(l) = entry.get("locked") {
                    locked = !matches!(l, YamlVal::Bool(false) | YamlVal::Nil);
                }
            }
            YamlVal::Bool(b) => val = *b,
            _ => val = true,
        }
    }
    Ok((val, locked))
}

pub fn course_inherited_bool(
    s: &Settings,
    chain: &[AccountChainRow],
    key: &str,
    default: bool,
) -> Result<bool, Fallback> {
    let (acct_val, locked) = resolve_inherited_bool(chain, key, default)?;
    if locked {
        return Ok(acct_val);
    }
    bool_setting(s, key, acct_val)
}

/// `DefaultDueTimeHelper#normalize_due_time`: `Time.zone.parse(due_time)&.strftime("%H:%M:%S")`,
/// nil on ArgumentError.
pub async fn normalize_due_time(call: &Call, raw: &str) -> Result<Option<String>, Fallback> {
    if raw.trim().is_empty() || raw == "inherit" {
        return Ok(None);
    }
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let t = crate::time_parse::zone_parse(&zone, raw, call.ctx.clock.now_naive()).ok().flatten();
    Ok(t.map(|t| zone.utc_to_local(t.representative).format("%H:%M:%S").to_string()))
}

pub fn get_yaml_val<'a>(entries: &'a [(YamlVal, YamlVal)], key: &str) -> Option<&'a YamlVal> {
    entries.iter().find_map(|(k, v)| match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub fn yaml_to_json(v: Option<&YamlVal>) -> Value {
    match v {
        None | Some(YamlVal::Nil) => Value::Null,
        Some(YamlVal::Bool(b)) => json!(*b),
        Some(YamlVal::Int(n)) => json!(*n),
        Some(YamlVal::Float(f)) => json!(*f),
        Some(YamlVal::BigDecimal(s)) => json!(s),
        Some(YamlVal::Str(s)) | Some(YamlVal::Symbol(s)) => json!(s),
        Some(YamlVal::Date(d)) => json!(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        Some(YamlVal::Time(t)) | Some(YamlVal::DateTime(t)) => json!(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        Some(YamlVal::Array(arr)) => {
            Value::Array(arr.iter().map(|x| yaml_to_json(Some(x))).collect())
        }
        Some(YamlVal::Hash(entries)) | Some(YamlVal::HashWithIndifferentAccess(entries)) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    YamlVal::Str(s) | YamlVal::Symbol(s) => s.clone(),
                    YamlVal::Int(n) => n.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(Some(val)));
            }
            Value::Object(m)
        }
        Some(YamlVal::Binary(_)) | Some(YamlVal::Object { .. }) => Value::Null,
    }
}
