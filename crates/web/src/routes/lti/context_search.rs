//! `Lti::RegistrationsController#context_search`: the accounts and
//! courses under an account deployment, by name, for the availability UI.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use canvas_db::lti_gates_rows::{self as rows, ContextSearch};
use serde_json::{Value, json};

use super::deployments::{int_id, param};
use super::gates::{self, Family};
use super::{Env, Outcome};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};

const LIMIT: i64 = 20;

/// `GET`, or a `POST` that `Rack::MethodOverride` turns into one (how
/// request specs send `get ..., as: :json`).
pub async fn context_search(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let unrouted = req.method() == Method::POST && !overridden_to_get(req.headers());
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        if unrouted {
            return Err(Fallback("POST context_search without a GET method override"));
        }
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Registrations(Some("lti_registrations_next"))).await?);
        search(&e, acc.id, &p).await
    })
    .await
}

/// `X-HTTP-Method-Override: GET` (Rack upcases it).
pub(crate) fn overridden_to_get(h: &HeaderMap) -> bool {
    h.get("x-http-method-override").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("get"))
}

/// A scalar param's `to_s`, `None` when absent.
fn scalar<'p>(e: &'p Env<'_>, name: &str) -> Result<Option<&'p str>, Fallback> {
    match e.call.params.value(name) {
        None | Some(Param::Null) => Ok(None),
        Some(v) => v.text().map(Some).ok_or(Fallback("lti context_search param that isn't a scalar")),
    }
}

async fn search(e: &Env<'_>, account_id: i64, p: &[(String, String)]) -> Outcome {
    // `Lti::Registration.active.find_by(id: params[:registration_id])`
    let reg = match int_id(e, param(p, "id"))? {
        Some(id) => rows::find_registration(e.pool, id).await?.filter(|r| r.workflow_state != "deleted"),
        None => None,
    };
    let Some(reg) = reg else {
        return e.render(ApiError::NotFound);
    };
    let templates = e.account_flag(account_id, "lti_registrations_templates").await?;
    let dep = match int_id(e, param(p, "deployment_id"))? {
        Some(id) => rows::registration_deployment(e.pool, reg.id, templates, id, account_id).await?,
        None => None,
    };
    let Some(dep) = dep.filter(|d| !matches!(d.workflow_state.as_str(), "deleted" | "disabled")) else {
        return e.render(ApiError::NotFound);
    };
    let empty = || e.call.json(json!({ "accounts": [], "courses": [] }));
    if dep.context_type != "Account" {
        return Ok(empty());
    }
    let within = rows::sub_account_ids_recursive(e.pool, dep.context_id).await?;
    let only_children_of = match scalar(e, "only_children_of")? {
        // `present?`
        Some(s) if !s.trim().is_empty() => {
            if !s.bytes().all(|c| c.is_ascii_digit()) || s.len() > 18 {
                return Err(Fallback("lti context_search only_children_of that isn't a plain integer"));
            }
            let id: i64 = s.parse().expect("digits");
            if !within.contains(&id) && id != dep.context_id {
                return Ok(e.call.enc.render(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "errors": [{ "code": "invalid_account_id", "message": "only_children_of account ID must be or belong to deployment's account" }] }),
                ));
            }
            Some(id)
        }
        _ => None,
    };
    // `params[:search_term].to_s.strip`
    let raw = scalar(e, "search_term")?.unwrap_or("");
    if raw.contains('\0') {
        return Err(Fallback("lti context_search term with a NUL"));
    }
    let term = raw.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'));
    let pattern = (!term.is_empty()).then(|| format!("%{term}%"));
    let id = Some(api::paginate::ruby_to_i(term)).filter(|n| *n > 0);
    let s = ContextSearch { deployment_context: dep.context_id, within: &within, only_children_of, pattern, id };
    // one row past the limit tells a tie at the cut from a clean one
    let accounts = rows::context_search_accounts(e.pool, &s, LIMIT + 1).await?;
    let courses = rows::context_search_courses(e.pool, &s, LIMIT + 1).await?;
    let tied = |names: Vec<&Option<String>>| names.windows(2).any(|w| w[0] == w[1]);
    if tied(accounts.iter().map(|a| &a.1).collect()) || tied(courses.iter().map(|c| &c.1).collect()) {
        return Err(Fallback("lti context_search names that tie under ORDER BY name"));
    }
    let accounts = &accounts[..accounts.len().min(LIMIT as usize)];
    let courses = &courses[..courses.len().min(LIMIT as usize)];
    let mut ids: Vec<i64> = accounts.iter().map(|a| a.0).chain(courses.iter().map(|c| c.4)).collect();
    ids.dedup();
    if ids.is_empty() {
        return Ok(empty());
    }
    // `account_chain_ids_for_multiple_accounts`, each chain without its
    // root, top first
    let mut chains: HashMap<i64, Vec<(i64, Option<String>)>> = HashMap::new();
    for (orig, id, _level, name) in rows::account_chains(e.pool, &ids).await? {
        chains.entry(orig).or_default().push((id, name));
    }
    for c in chains.values_mut() {
        c.pop();
        c.reverse();
    }
    let sis = e.grants_account(account_id, "read_sis").await? || e.grants_account(account_id, "manage_sis").await?;
    let sis_id = |v: &Option<String>| if sis { json!(v) } else { Value::Null };
    let chain = |acct: i64| chains.get(&acct).map_or(&[][..], Vec::as_slice);
    // accounts: `filter_map` (nil names drop out) without the account itself
    let accounts_json: Vec<Value> = accounts
        .iter()
        .map(|a| {
            let path: Vec<Value> = chain(a.0).iter().filter(|(id, n)| *id != a.0 && n.is_some()).map(|(_, n)| json!(n)).collect();
            json!({ "id": a.0.to_string(), "name": a.1, "sis_id": sis_id(&a.2), "display_path": path })
        })
        .collect();
    // courses: every name on the chain, nil included
    let courses_json: Vec<Value> = courses
        .iter()
        .map(|c| {
            let path: Vec<Value> = chain(c.4).iter().map(|(_, n)| json!(n)).collect();
            json!({ "id": c.0.to_string(), "name": c.1, "sis_id": sis_id(&c.2), "course_code": c.3, "display_path": path })
        })
        .collect();
    Ok(e.call.json(json!({ "accounts": accounts_json, "courses": courses_json })))
}
