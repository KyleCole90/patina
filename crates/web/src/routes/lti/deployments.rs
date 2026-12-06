//! `Lti::DeploymentsController` behind `gates::account_checks(Controls)`:
//! list, show and list_controls.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::lti_gates_rows::{self as rows, DeploymentRow, RegistrationRow};
use canvas_db::lti_rows::AccountRow;
use serde_json::{Value, json};

use super::bookmark::{self, Bookmark};
use super::controls_json::{self, Templates};
use super::gates::{self, Family};
use super::{Env, Outcome, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Fallback};

pub(crate) fn param<'p>(p: &'p [(String, String)], name: &str) -> &'p str {
    p.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str())
}

/// `params[:id]`-style lookups (`find`, `find_by(id:)`): a plain integer,
/// `None` for one AR can't cast to a row id.
pub(crate) fn int_id(e: &Env<'_>, raw: &str) -> Result<Option<i64>, Fallback> {
    let raw = path_id(raw)?;
    if raw.is_empty() || !raw.bytes().all(|c| c.is_ascii_digit()) {
        return Err(Fallback("lti id that isn't a plain integer"));
    }
    let id = e.local_id(raw)?;
    Ok(Some(id))
}

/// `Lti::Registration.find(params[:registration_id])` (any state).
pub(crate) async fn registration(e: &Env<'_>, raw: &str) -> Result<Option<RegistrationRow>, Fallback> {
    match int_id(e, raw)? {
        Some(id) => Ok(rows::find_registration(e.pool, id).await?),
        None => Ok(None),
    }
}

macro_rules! handler {
    ($name:ident, |$e:ident, $acc:ident, $p:ident, $path:ident| $body:expr) => {
        pub async fn $name(State(app): State<AppState>, Path($p): Path<Vec<(String, String)>>, req: Request) -> Response {
            let raw = param(&$p, "account_id").to_string();
            let $path = req.uri().path().to_string();
            let json = gates::api_json(&req);
            api::serve_json(app, req, move |call| async move {
                let ($e, $acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Controls).await?);
                let _ = &$path;
                $body
            })
            .await
        }
    };
}

/// `#deployment`: the registration's deployment in this root account
/// (any workflow state), else 404.
async fn deployment(e: &Env<'_>, acc: &AccountRow, p: &[(String, String)]) -> Result<Option<DeploymentRow>, Fallback> {
    let Some(reg) = registration(e, param(p, "id")).await? else {
        return Ok(None);
    };
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let Some(id) = int_id(e, param(p, "deployment_id"))? else {
        return Ok(None);
    };
    Ok(rows::registration_deployment(e.pool, reg.id, templates, id, acc.id).await?)
}

handler!(list, |e, acc, p, path| {
    let Some(reg) = registration(&e, param(&p, "id")).await? else {
        return e.render(ApiError::NotFound);
    };
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let per_page = bookmark::per_page_for(&e.call.params, api::paginate::PER_PAGE);
    let after = after_id(&e)?;
    let mut tools = rows::active_deployments_page(e.pool, reg.id, templates, after, per_page + 1).await?;
    let next = page_end(&mut tools, per_page, |t| t.id);
    let mut tpl = Templates::new(&e);
    let mut out = Vec::with_capacity(tools.len());
    for t in &tools {
        out.push(controls_json::deployment_json(&e, &mut tpl, t, None).await?);
    }
    // `api_v1_list_deployments_path`: a path, so the links are relative
    let link = bookmark::link_header(&e.call.params, &path, per_page, after.map(|a| json!([a])).as_ref(), next.as_ref());
    Ok(api::with_link(e.call.json(Value::Array(out)), &link))
});

handler!(show, |e, acc, p, _path| {
    let Some(d) = deployment(&e, &acc, &p).await? else {
        return e.render(ApiError::NotFound);
    };
    let mut tpl = Templates::new(&e);
    Ok(e.call.json(controls_json::deployment_json(&e, &mut tpl, &d, None).await?))
});

handler!(list_controls, |e, acc, p, path| {
    let per_page = bookmark::per_page_for(&e.call.params, 100);
    let Some(d) = deployment(&e, &acc, &p).await? else {
        return e.render(ApiError::NotFound);
    };
    list_controls_action(&e, &d, &path, per_page).await
});

async fn list_controls_action(e: &Env<'_>, d: &DeploymentRow, path: &str, per_page: i64) -> Outcome {
    let after = after_id(e)?;
    let mut controls = rows::deployment_controls_page(e.pool, d.id, after, per_page + 1).await?;
    let next = page_end(&mut controls, per_page, |c| c.id);
    let calc = controls_json::preload_calculated_attrs(e, &controls).await?;
    let mut tpl = Templates::new(e);
    let mut out = Vec::with_capacity(controls.len());
    for c in &controls {
        out.push(controls_json::control_json(e, &mut tpl, c, Some(&calc.get(&c.id).cloned().unwrap_or_default()), true).await?);
    }
    let link = bookmark::link_header(&e.call.params, path, per_page, after.map(|a| json!([a])).as_ref(), next.as_ref());
    Ok(api::with_link(e.call.json(Value::Array(out)), &link))
}

/// A `SimpleBookmarker(:id)` page start: `[id]`, else the first page.
pub(crate) fn after_id(e: &Env<'_>) -> Result<Option<i64>, Fallback> {
    Ok(match bookmark::page(&e.call.params)? {
        Bookmark::First => None,
        Bookmark::After(b) => match b.as_slice() {
            [id] => bookmark::int(id),
            _ => None,
        },
    })
}

/// Trims the `per_page + 1`th row; the next page's bookmark when there was one.
pub(crate) fn page_end<T>(rows: &mut Vec<T>, per_page: i64, id: impl Fn(&T) -> i64) -> Option<Value> {
    if rows.len() as i64 > per_page {
        rows.truncate(per_page as usize);
        rows.last().map(|r| json!([id(r)]))
    } else {
        None
    }
}
