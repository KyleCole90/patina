//! `Lti::ContextControlsController` behind `gates::account_checks(Controls)`.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::lti_gates_rows::{self as rows, ControlRow, RegistrationRow};
use canvas_db::lti_rows::AccountRow;
use serde_json::{Value, json};

use super::Env;
use super::bookmark::{self, Bookmark};
use super::controls_json::{self, Templates};
use super::deployments::{int_id, param};
use super::gates::{self, Family};
use crate::AppState;
use crate::api::{self, ApiError, Fallback};

const CONTROLS_DEFAULT_LIST_PAGE_SIZE: i64 = 20;

macro_rules! handler {
    ($name:ident, $account_param:literal, |$e:ident, $acc:ident, $p:ident, $path:ident| $body:expr) => {
        pub async fn $name(State(app): State<AppState>, Path($p): Path<Vec<(String, String)>>, req: Request) -> Response {
            let raw = param(&$p, $account_param).to_string();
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

/// `Lti::Registration.active.find(params[:registration_id])`.
async fn registration(e: &Env<'_>, p: &[(String, String)]) -> Result<Option<RegistrationRow>, Fallback> {
    Ok(super::deployments::registration(e, param(p, "id")).await?.filter(|r| r.workflow_state != "deleted"))
}

/// `#control`: the registration's active control in this root account.
async fn control(e: &Env<'_>, acc: &AccountRow, p: &[(String, String)]) -> Result<Option<ControlRow>, Fallback> {
    let Some(reg) = registration(e, p).await? else {
        return Ok(None);
    };
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let Some(id) = int_id(e, param(p, "control_id"))? else {
        return Ok(None);
    };
    Ok(rows::registration_control(e.pool, reg.id, templates, id, acc.id).await?)
}

handler!(index, "account_id", |e, acc, p, path| {
    let Some(reg) = registration(&e, &p).await? else {
        return e.render(ApiError::NotFound);
    };
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let per_page = bookmark::per_page_for(&e.call.params, CONTROLS_DEFAULT_LIST_PAGE_SIZE);
    // `ContextControlsBookmarker.validate`: [0|1|2, Integer, String]
    let after: Option<(i32, i64, String)> = match bookmark::page(&e.call.params)? {
        Bookmark::First => None,
        Bookmark::After(b) => match b.as_slice() {
            [sort, id, Value::String(path)] => match (bookmark::int(sort), bookmark::int(id)) {
                (Some(s @ 0..=2), Some(id)) => Some((s as i32, id, path.clone())),
                _ => None,
            },
            _ => None,
        },
    };
    let mut controls = rows::registration_controls_page(
        e.pool,
        reg.id,
        templates,
        acc.id,
        after.as_ref().map(|(s, id, p)| (*s, *id, p.as_str())),
        per_page + 1,
    )
    .await?;
    let mut next = None;
    if controls.len() as i64 > per_page {
        controls.truncate(per_page as usize);
        let last = controls.last().expect("a full page");
        next = Some(json!([deployment_sort(&e, last).await?, last.deployment_id, last.path.replace('c', "0").replace('a', "1")]));
    }
    // `group_by(&:deployment)`: first-appearance order
    let mut groups: Vec<(i64, Vec<ControlRow>)> = Vec::new();
    for c in controls {
        match groups.iter_mut().find(|(d, _)| *d == c.deployment_id) {
            Some((_, list)) => list.push(c),
            None => groups.push((c.deployment_id, vec![c])),
        }
    }
    let dep_ids: Vec<i64> = groups.iter().map(|(d, _)| *d).collect();
    let deployments = rows::deployments_by_ids(e.pool, &dep_ids).await?;
    let mut tpl = Templates::new(&e);
    let mut out = Vec::with_capacity(groups.len());
    for (dep, list) in &groups {
        // `lti_context_controls.deployment_id` is a foreign key: the row exists
        let d = deployments.iter().find(|d| d.id == *dep).ok_or(canvas_db::Error::RowNotFound)?;
        let calc = controls_json::preload_calculated_attrs(&e, list).await?;
        out.push(controls_json::deployment_json(&e, &mut tpl, d, Some((list, &calc))).await?);
    }
    let current = after.map(|(s, id, p)| json!([s, id, p]));
    // `api_v1_lti_context_controls_index_url`: absolute
    let base = format!("{}{}", e.call.origin, path);
    let link = bookmark::link_header(&e.call.params, &base, per_page, current.as_ref(), next.as_ref());
    Ok(api::with_link(e.call.json(Value::Array(out)), &link))
});

/// `ContextControlsBookmarker.deployment_sort`.
async fn deployment_sort(e: &Env<'_>, c: &ControlRow) -> Result<i64, Fallback> {
    let d = rows::deployments_by_ids(e.pool, &[c.deployment_id]).await?;
    // `deployment_id` is a foreign key: the row exists
    let d = d.first().ok_or(canvas_db::Error::RowNotFound)?;
    Ok(match d.context_type.as_str() {
        "Account" if d.context_id == c.root_account_id => 0,
        "Account" => 1,
        _ => 2,
    })
}

handler!(show, "account_id", |e, acc, p, _path| {
    let Some(c) = control(&e, &acc, &p).await? else {
        return e.render(ApiError::NotFound);
    };
    let mut tpl = Templates::new(&e);
    Ok(e.call.json(controls_json::control_json(&e, &mut tpl, &c, None, true).await?))
});

/// `TRACKED_ATTRIBUTES` of a control, as `attributes.slice` gives them.
fn tracked(c: &ControlRow) -> Vec<(&'static str, Value)> {
    vec![
        ("id", json!(c.id)),
        ("account_id", json!(c.account_id)),
        ("course_id", json!(c.course_id)),
        ("deployment_id", json!(c.deployment_id)),
        ("available", json!(c.available)),
        ("workflow_state", json!(c.workflow_state)),
    ]
}

/// What a control write records, checked before the write. A Site Admin
/// registration (`sync_app_id` looks for a local copy) falls back.
pub(crate) struct HistoryTarget {
    registration_id: i64,
    comment: Option<String>,
}

pub(crate) async fn history_target(e: &Env<'_>, c: &ControlRow) -> Result<HistoryTarget, Fallback> {
    // `sync_app_id` on the control and the entry: `app_id` becomes the
    // registration's id; only a control that already has it is modeled
    if c.app_id != Some(c.registration_id) {
        return Err(Fallback("context control write that would sync app_id"));
    }
    let owner = rows::registration_owner_root(e.pool, c.registration_id).await?.ok_or(Fallback("context control registration missing"))?;
    if owner == e.site_admin && c.root_account_id != e.site_admin {
        return Err(Fallback("context control write for a Site Admin registration"));
    }
    let comment = comment_param(e);
    Ok(HistoryTarget { registration_id: c.registration_id, comment })
}

/// `comment: params[:comment]`, cast to the entry's string column.
pub(super) fn comment_param(e: &Env<'_>) -> Option<String> {
    e.call.params.value("comment").and_then(|v| super::reg_services::ar_string(&v.to_json()))
}

/// The entry's `validates :comment, if: present?, length: { maximum: 2000 }`.
pub(super) fn comment_too_long(comment: Option<&str>) -> bool {
    comment.is_some_and(|c| !c.chars().all(char::is_whitespace) && c.chars().count() > 2000)
}

pub(super) fn comment_invalid() -> super::reg_services::Invalid {
    super::reg_services::Invalid(vec![("comment", "is too long (maximum is 2,000 characters)".into(), "too_long".into())])
}

/// `track_control_changes`: one `control_edit` entry when the tracked
/// attributes changed. Its `create!` runs after the control's write, so a
/// comment over 2,000 characters is a `RecordInvalid` then.
pub(super) async fn record_control_edit(
    e: &Env<'_>,
    t: &HistoryTarget,
    old: &ControlRow,
    new: &ControlRow,
) -> Result<Option<super::reg_services::Invalid>, Fallback> {
    let (o, n) = (tracked(old), tracked(new));
    let diff: Vec<Value> = o
        .iter()
        .zip(&n)
        .filter(|((_, a), (_, b))| a != b)
        .map(|((k, a), (_, b))| json!(["~", [old.id, k], a, b]))
        .collect();
    if diff.is_empty() {
        return Ok(None);
    }
    if comment_too_long(t.comment.as_deref()) {
        return Ok(Some(comment_invalid()));
    }
    let obj = |v: &[(&str, Value)]| json!({ old.id.to_string(): v.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<serde_json::Map<_, _>>() });
    let diff = json!({ "context_controls": diff }).to_string();
    let (old_cc, new_cc) = (obj(&o).to_string(), obj(&n).to_string());
    let entry = rows::NewHistoryEntry {
        root_account_id: new.root_account_id,
        lti_registration_id: t.registration_id,
        app_id: Some(t.registration_id),
        created_by_id: e.user_id(),
        update_type: "control_edit",
        comment: t.comment.as_deref(),
        diff: &diff,
        old_context_controls: Some(&old_cc),
        new_context_controls: Some(&new_cc),
        old_configuration: None,
        new_configuration: None,
    };
    rows::insert_history_entry(e.pool, &entry, e.call.ctx.clock.now_naive()).await.map_err(Fallback::after_write)?;
    Ok(None)
}

/// `invalidate_navigation_cache_for_deployments`: deletes the `Rails.cache`
/// `Lti::NavigationCache` key in Redis (a no-op in `test_mode`).
pub(crate) async fn nav_cache_ok(e: &Env<'_>, deployment_ids: &[i64]) -> Result<(), Fallback> {
    invalidate_tool_cache(e.pool, e.call.ctx.app.test_mode, e.shard, deployment_ids).await
}

pub(super) async fn invalidate_tool_cache(
    pool: &canvas_db::PgPool, test_mode: bool, shard: i64, deployment_ids: &[i64],
) -> Result<(), Fallback> {
    if test_mode {
        return Ok(());
    }
    for id in deployment_ids {
        if rows::tool_uses_cached_placements(pool, *id).await? {
            if let Some(tool) = canvas_db::lti_rows::find_external_tool(pool, *id).await? {
                if let Some(ts) = canvas_db::lti_reg_rows::account_updated_at(pool, tool.root_account_id).await? {
                    super::reg_services::invalidate_navigation_cache(false, shard, tool.root_account_id, ts);
                }
            }
        }
    }
    Ok(())
}

/// `value_to_boolean(params.require(:available))`: returns `Err(Ok(400))` on
/// missing/blank (`ActionController::ParameterMissing`). A list, hash or
/// float is `nil`, which the `NOT NULL` column refuses on `update!`.
fn available_param(e: &Env<'_>) -> Result<Result<Option<bool>, Response>, Fallback> {
    let v = match e.call.params.require("available") {
        Ok(v) => v,
        Err(err) => return Ok(Err(e.render(err)?)),
    };
    let b = match v {
        api::Param::Bool(b) => Some(*b),
        api::Param::Num(n) if n.contains(['.', 'e', 'E']) => None,
        v => match v.text().map(str::to_ascii_lowercase).as_deref() {
            Some("true" | "1" | "t" | "yes" | "y" | "on") => Some(true),
            Some("false" | "0" | "f" | "no" | "n" | "off") => Some(false),
            Some(other) => Some(api::paginate::ruby_to_i(other) != 0),
            None => None,
        },
    };
    Ok(Ok(b))
}

handler!(update, "account_id", |e, acc, p, _path| {
    let available = match available_param(&e)? {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let Some(c) = control(&e, &acc, &p).await? else {
        return e.render(ApiError::NotFound);
    };
    let target = history_target(&e, &c).await?;
    nav_cache_ok(&e, &[c.deployment_id]).await?;
    let mut tpl = Templates::new(&e);
    if available == Some(c.available) {
        return Ok(e.call.json(controls_json::control_json(&e, &mut tpl, &c, None, true).await?));
    }
    rows::set_control_available(e.pool, c.id, available, e.call.ctx.clock.now_naive()).await.map_err(Fallback::after_write)?;
    let new = rows::controls_by_ids(e.pool, &[c.id]).await.map_err(Fallback::after_write)?.pop().ok_or(Fallback::AFTER_WRITE)?;
    if let Some(invalid) = record_control_edit(&e, &target, &c, &new).await? {
        return Ok(invalid.render(e.call));
    }
    let body = controls_json::control_json(&e, &mut tpl, &new, None, true).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
});

handler!(delete, "account_id", |e, acc, p, _path| {
    let Some(c) = control(&e, &acc, &p).await? else {
        return e.render(ApiError::NotFound);
    };
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let target = history_target(&e, &c).await?;
    // `prevent_primary_deletion`
    let dep = rows::deployments_by_ids(e.pool, &[c.deployment_id]).await?;
    // `deployment_id` is a foreign key: the row exists
    let dep = dep.first().ok_or(canvas_db::Error::RowNotFound)?;
    // `chk_require_context`: exactly one of the two is set
    let (ctx_id, ctx_type) = match c.account_id {
        Some(a) => (a, "Account"),
        None => (c.course_id.unwrap_or_default(), "Course"),
    };
    if dep.context_id == ctx_id && dep.context_type == ctx_type {
        return Ok(e.call.enc.render(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            json!({"errors": ["Cannot delete primary control for deployment"]}),
        ));
    }
    nav_cache_ok(&e, &[c.deployment_id]).await?;
    rows::delete_control(e.pool, &c, templates, e.call.ctx.clock.now_naive()).await?;
    let new = rows::controls_by_ids(e.pool, &[c.id]).await.map_err(Fallback::after_write)?.pop().ok_or(Fallback::AFTER_WRITE)?;
    let mut tpl = Templates::new(&e);
    let body = controls_json::control_json(&e, &mut tpl, &new, None, true).await.map_err(Fallback::after_write)?;
    // the action rendered inside the block: an invalid entry leaves it
    record_control_edit(&e, &target, &c, &new).await?;
    Ok(e.call.json(body))
});
