//! `OutcomesAcademicBenchmarkImportApiController`
//! (`app/controllers/outcomes_academic_benchmark_import_api_controller.rb`).
//! - `GET  /api/v1/global/outcomes_import/available`
//! - `POST /api/v1/global/outcomes_import`
//! - `GET  /api/v1/global/outcomes_import/migration_status/{migration_id}`

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::outcomes_rubrics_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::json;

use super::common::{Outcome, Perm, parse_id, unauthorized};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

pub async fn available(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, available_action).await
}

pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, create_action).await
}

pub async fn migration_status(
    State(app): State<AppState>,
    Path(migration_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| migration_status_action(call, migration_id)).await
}

async fn check_global_and_config(call: &Call) -> Result<Option<Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Some(unauthorized(call)));
    };
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::account(&call.ctx).await?;
    let me = Some(UserId(login.user.id));
    let mut perm = Perm::load(
        call,
        GroupScope {
            users: vec![UserId(login.user.id)],
            accounts: vec![AccountId(site_admin.id)],
            ..GroupScope::default()
        },
        &OutcomesRubricsScope::default(),
    )
    .await?;
    let sa_id = AccountId(site_admin.id);
    if !perm
        .ask(|p| p.grants(p.account(sa_id), me, "manage_global_outcomes"))
        .await?
    {
        return Ok(Some(unauthorized(call)));
    }

    // `AcademicBenchmark.check_config`: reads `Canvas::Plugin.find("academic_benchmark_importer").settings`
    let plugin = db::plugin_settings_by_name(pool, "academic_benchmark_importer").await?;
    let (has_key, has_id) = match plugin {
        None => (false, false),
        Some((settings_yaml, _disabled)) => match settings_yaml.as_deref() {
            None => (false, false),
            Some(raw) => match api::raised::yaml(raw)? {
                Yaml::Hash(pairs) | Yaml::HashWithIndifferentAccess(pairs) => {
                    let non_blank = |key: &str| {
                        pairs.iter().any(|(k, v)| {
                            let k_match = matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key);
                            k_match && matches!(v, Yaml::Str(s) if !s.trim().is_empty())
                        })
                    };
                    (non_blank("partner_key"), non_blank("partner_id"))
                }
                Yaml::Nil => (false, false),
                other => return Err(super::common::symbol_key_error(&other)?),
            },
        },
    };
    if !has_key {
        return Ok(Some(call.json(json!({
            "error": "The AcademicBenchmark API is not configured (needs partner_key)"
        }))));
    }
    if !has_id {
        return Ok(Some(call.json(json!({
            "error": "The AcademicBenchmark API is not configured (needs partner_id)"
        }))));
    }
    Ok(None)
}

async fn available_action(call: Call) -> Outcome {
    if let Some(res) = check_global_and_config(&call).await? {
        return Ok(res);
    }
    Err(Fallback("AcademicBenchmark.list_of_available_guids"))
}

fn valid_guid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 36 {
        return false;
    }
    // Rails regex: /[A-F0-9]{8}-[A-F0-9]{4}-[A-F0-9]{4}-[A-F0-9]{4}-[A-F0-9]{12}/i
    for start in 0..=(b.len() - 36) {
        let w = &b[start..start + 36];
        let ok = w[8] == b'-'
            && w[13] == b'-'
            && w[18] == b'-'
            && w[23] == b'-'
            && w.iter()
                .enumerate()
                .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) || c.is_ascii_hexdigit());
        if ok {
            return true;
        }
    }
    false
}

fn parse_ruby_int(p: Option<&Param>) -> Result<i64, String> {
    match p {
        Some(Param::Num(s)) | Some(Param::Str(s)) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("invalid value, must be integer: {s}")),
        other => Err(format!("invalid value, must be integer: {other:?}")),
    }
}

async fn create_action(call: Call) -> Outcome {
    if let Some(res) = check_global_and_config(&call).await? {
        return Ok(res);
    }
    let Some(guid) = call.params.get("guid") else {
        return Ok(call.json(json!({ "error": "must specify a guid to import" })));
    };
    // Validate options matching `valid_options`
    if let Some(cm) = call.params.get("calculation_method") {
        let valid_cm = matches!(
            cm,
            "decaying_average" | "n_mastery" | "highest" | "latest" | "average" | "weighted_average"
        );
        if !valid_cm {
            return Ok(call.json(json!({
                "error": format!("Invalid parameters: invalid calculation_method: {cm}")
            })));
        }
        let ci_param = call.params.value("calculation_int");
        let ci = match ci_param {
            None | Some(Param::Null) => None,
            other => match parse_ruby_int(other) {
                Ok(v) => Some(v),
                Err(e) => return Ok(call.json(json!({ "error": format!("Invalid parameters: {e}") }))),
            },
        };
        let ci_ok = match cm {
            "decaying_average" | "weighted_average" => ci.is_some_and(|v| (1..=99).contains(&v)),
            "n_mastery" => ci.is_some_and(|v| (1..=10).contains(&v)),
            _ => ci.is_none(),
        };
        if !ci_ok {
            let disp = ci.map(|v| v.to_string()).unwrap_or_default();
            return Ok(call.json(json!({
                "error": format!("Invalid parameters: invalid calculation_int: {disp}")
            })));
        }
    }
    if call.params.has("mastery_points") {
        if let Err(e) = parse_ruby_int(call.params.value("mastery_points")) {
            return Ok(call.json(json!({ "error": format!("Invalid parameters: {e}") })));
        }
    }
    if call.params.has("points_possible") {
        if let Err(e) = parse_ruby_int(call.params.value("points_possible")) {
            return Ok(call.json(json!({ "error": format!("Invalid parameters: {e}") })));
        }
    }
    if let Some(ratings) = call.params.value("ratings") {
        if !matches!(ratings, Param::Null) {
            let Param::List(items) = ratings else {
                return Ok(call.json(json!({
                    "error": "Invalid parameters: ratings expected to be an array"
                })));
            };
            for r in items {
                let Param::Hash(_) = r else {
                    return Ok(call.json(json!({
                        "error": "Invalid parameters: invalid ratings value"
                    })));
                };
                if !matches!(r.get("description"), Some(Param::Str(_))) {
                    return Ok(call.json(json!({
                        "error": "Invalid parameters: invalid description value"
                    })));
                }
                if let Err(e) = parse_ruby_int(r.get("points")) {
                    return Ok(call.json(json!({ "error": format!("Invalid parameters: {e}") })));
                }
            }
        }
    }
    if !valid_guid(guid) {
        return Ok(call.json(json!({
            "error": format!("Invalid parameters: GUID is invalid: {guid}")
        })));
    }
    Err(Fallback("AcademicBenchmark.import"))
}

async fn migration_status_action(call: Call, raw_migration_id: String) -> Outcome {
    if let Some(res) = check_global_and_config(&call).await? {
        return Ok(res);
    }
    if raw_migration_id.is_empty() {
        return Ok(call.json(json!({ "error": "must specify a migration id" })));
    }
    let pool = call.ctx.app.db.default_pool();
    let Ok(mid) = parse_id(&raw_migration_id) else {
        return Ok(call.json(json!({
            "error": format!("no content migration matching id {raw_migration_id}")
        })));
    };
    let Some(migration) = canvas_db::migrations_rows::content_migration_by_id(pool, mid).await? else {
        return Ok(call.json(json!({
            "error": format!("no content migration matching id {raw_migration_id}")
        })));
    };
    let data = crate::routes::migrations::migration_with_issues(&call, &migration).await?;
    Ok(call.json(data))
}
