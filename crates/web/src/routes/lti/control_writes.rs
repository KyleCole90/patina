//! `Lti::ContextControlsController#create_many` behind
//! `gates::account_checks(Controls)`: `validate_bulk_params`, the
//! controls and their anchors (`ContextControlService.build_anchor_controls`),
//! two `upsert_all`s and the `control_edit` history entry
//! (`track_bulk_control_changes`).

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_gates_rows as grows;
use canvas_db::lti_reg_rows::{self as rows, TrackedControl, UpsertControl};
use canvas_db::lti_rows::AccountRow;
use serde_json::{Map, Value, json};

use super::controls_json::{self, Templates};
use super::deployments::param;
use super::gates::{self, Family};
use super::{Env, Outcome};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};

const MAX_BULK_CREATE: usize = 100;

fn errors(e: &Env<'_>, errors: Value) -> Response {
    let errors = if errors.is_array() { errors } else { json!([errors]) };
    e.call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors }))
}

/// `value.blank?`.
fn blank(v: Option<&Param>) -> Result<bool, Fallback> {
    Ok(v.is_none_or(|v| v.blank() || *v == Param::Bool(false)))
}

/// A context id AR casts the same way as `to_i`: a plain integer.
fn int(v: &Param) -> Result<i64, Fallback> {
    let s = match v {
        Param::Num(s) | Param::Str(s) => s,
        _ => return Err(Fallback("context controls bulk id that isn't an integer")),
    };
    if s.is_empty() || s.len() > 18 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Fallback("context controls bulk id that isn't an integer"));
    }
    s.parse().map_err(|_| Fallback("context controls bulk id that isn't an integer"))
}

/// `value.to_i` of a permitted scalar.
fn to_i(v: &Param) -> Result<i64, Fallback> {
    match v {
        Param::Num(s) | Param::Str(s) => Ok(api::paginate::ruby_to_i(s)),
        _ => Err(Fallback("context controls bulk deployment_id that isn't a number or string")),
    }
}

/// `ActiveModel::Type::Boolean` for `available`; nil would break NOT NULL.
fn boolean(v: &Param) -> Result<bool, Fallback> {
    Ok(match v {
        Param::Bool(b) => *b,
        Param::Num(n) => n != "0",
        Param::Str(s) if s.is_empty() => return Err(Fallback("context controls bulk available blank")),
        Param::Str(s) => !matches!(s.as_str(), "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF"),
        _ => return Err(Fallback("context controls bulk available that isn't a scalar")),
    })
}

/// One element of `params[:_json]` after `permit`/`tap`.
#[derive(Clone)]
struct Ctl {
    account_id: Option<i64>,
    course_id: Option<i64>,
    deployment_id: Option<i64>,
    available: bool,
    root_account_id: Option<i64>,
    path: String,
}

fn tracked_json(t: &TrackedControl) -> Value {
    json!({
        "id": t.id, "account_id": t.account_id, "course_id": t.course_id,
        "deployment_id": t.deployment_id, "available": t.available, "workflow_state": t.workflow_state,
    })
}

/// `Hashdiff.diff(old_by_id, new_by_id, array_path: true, preserve_key_order: true)`.
fn controls_diff(old: &[TrackedControl], new: &[TrackedControl]) -> Vec<Value> {
    let index = |l: &[TrackedControl]| {
        let mut keys: Vec<i64> = Vec::new();
        let mut by: HashMap<i64, Value> = HashMap::new();
        for t in l {
            if !by.contains_key(&t.id) {
                keys.push(t.id);
            }
            by.insert(t.id, tracked_json(t));
        }
        (keys, by)
    };
    let (ok, ob) = index(old);
    let (nk, nb) = index(new);
    let mut order = ok.clone();
    order.extend(nk.iter().filter(|k| !ob.contains_key(k)));
    let mut out = Vec::new();
    for k in order {
        match (ob.get(&k), nb.get(&k)) {
            (Some(a), None) => out.push(json!(["-", [k], a])),
            (None, Some(b)) => out.push(json!(["+", [k], b])),
            (Some(Value::Object(a)), Some(Value::Object(b))) => {
                for (field, av) in a {
                    let bv = &b[field];
                    if av != bv {
                        out.push(json!(["~", [k, field], av, bv]));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// `index_by(&:id)`, in pluck order.
fn by_id(l: &[TrackedControl]) -> Value {
    let mut m = Map::new();
    for t in l {
        m.insert(t.id.to_string(), tracked_json(t));
    }
    Value::Object(m)
}

/// `a{root}.a{..}.a{id}.` from a chain that starts at the account.
fn account_path(chain: &[i64]) -> String {
    chain.iter().rev().map(|id| format!("a{id}.")).collect()
}

pub async fn create_many(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = param(&p, "account_id").to_string();
    let reg_raw = param(&p, "id").to_string();
    let json = gates::api_json(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    api::serve_json_any(app, req, move |call| async move {
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Controls).await?);
        let double_render = DoubleRender { facts: &facts, activity: activity.as_ref(), account_raw: &raw, registration_raw: &reg_raw };
        bulk(&e, &acc, &reg_raw, &double_render).await
    })
    .await
}

/// What `validate_bulk_params` needs when two of its checks render: the
/// second raises `DoubleRenderError`, whose ErrorReport Rails captures while
/// keeping the first 422.
struct DoubleRender<'a> {
    facts: &'a crate::rescue::RequestFacts,
    activity: Option<&'a crate::activity::ActivitySlot>,
    account_raw: &'a str,
    registration_raw: &'a str,
}

impl DoubleRender<'_> {
    async fn report(&self, e: &Env<'_>, acc: &AccountRow) -> Result<(), Fallback> {
        let act = crate::rescue::Action {
            controller: "lti/context_controls",
            action: "create_many",
            path_params: &[("account_id", self.account_raw), ("registration_id", self.registration_raw)],
            format_json: true,
            context: Some(("Account", acc.id)),
        };
        let raised = crate::rescue::Raised { class: "AbstractController::DoubleRenderError", message: crate::rescue::DOUBLE_RENDER };
        crate::rescue::log_only(&e.call.ctx, self.facts, &act, &raised).await?;
        if let Some(slot) = self.activity {
            slot.clear();
        }
        Ok(())
    }
}

async fn bulk(e: &Env<'_>, acc: &AccountRow, reg_raw: &str, double_render: &DoubleRender<'_>) -> Outcome {
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    // `validate_bulk_params`
    // `deep_munge` drops nil elements first
    let list: Vec<&Param> = match e.call.params.value("_json") {
        Some(Param::List(l)) => l.iter().filter(|i| **i != Param::Null).collect(),
        _ => Vec::new(),
    };
    if list.is_empty() {
        return Ok(errors(e, json!("Invalid parameters. Expected an array of context control parameters.")));
    }
    if list.len() > MAX_BULK_CREATE {
        return Ok(errors(e, json!(format!("Cannot create more than {MAX_BULK_CREATE} context controls at once"))));
    }
    // `p[:account_id]` on an element that isn't a hash
    let mut items: Vec<&indexmap::IndexMap<String, Param>> = Vec::with_capacity(list.len());
    // the first `any?`: both ids blank renders, stopping before later elements
    let rb_blank = |v: Option<&Param>| v.is_none_or(|v| v.blank() || *v == Param::Bool(false));
    for i in list {
        match i {
            Param::Hash(h) => {
                if rb_blank(h.get("account_id")) && rb_blank(h.get("course_id")) {
                    return Ok(errors(e, json!("Either account_id or course_id must be present for each context control.")));
                }
                items.push(h)
            }
            Param::Str(_) | Param::List(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
            Param::Num(n) if !n.contains(['.', 'e', 'E']) => {
                return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
            }
            other => return Err(Fallback::no_method_on("[]", other)),
        }
    }
    let mut blanks = Vec::with_capacity(items.len());
    for h in &items {
        for k in h.keys() {
            if matches!(k.as_str(), "account_id" | "course_id" | "deployment_id" | "available") && matches!(h.get(k), Some(Param::Null)) {
                return Err(Fallback("context controls bulk key set to null"));
            }
        }
        blanks.push((blank(h.get("account_id"))?, blank(h.get("course_id"))?, blank(h.get("deployment_id"))?));
    }
    if blanks.iter().any(|(a, c, _)| *a && *c) {
        return Ok(errors(e, json!("Either account_id or course_id must be present for each context control.")));
    }
    if blanks.iter().any(|(a, c, _)| !*a && !*c) {
        return Ok(errors(e, json!("Either account_id or course_id must be present for each context control, but not both.")));
    }
    // `registration` raises 404; `root_account_deployment` only runs when
    // some deployment_id is blank
    let mut reg = None;
    let mut root_dep = None;
    if blanks.iter().any(|(_, _, d)| *d) {
        let Some(r) = super::deployments::registration(e, reg_raw).await?.filter(|r| r.workflow_state != "deleted") else {
            return e.render(ApiError::NotFound);
        };
        root_dep = rows::root_account_deployment(e.pool, r.id, templates, acc.id).await?;
        reg = Some(r);
    }
    let no_dep = blanks.iter().any(|(_, _, d)| *d) && root_dep.is_none();
    let raw_pairs: Vec<(Value, Value)> = items
        .iter()
        .map(|h| (h.get("account_id").map_or(Value::Null, Param::to_json), h.get("course_id").map_or(Value::Null, Param::to_json)))
        .collect();
    let mut seen = Vec::new();
    for pr in &raw_pairs {
        if !seen.contains(&pr) {
            seen.push(pr);
        }
    }
    let dup = seen.len() != items.len();
    match (no_dep, dup) {
        (true, true) => {
            double_render.report(e, acc).await?;
            return Ok(errors(e, json!("No active deployment found for the root account. Please specify a deployment_id for each control.")));
        }
        (true, false) => {
            return Ok(errors(e, json!("No active deployment found for the root account. Please specify a deployment_id for each control.")));
        }
        (false, true) => {
            return Ok(errors(
                e,
                json!("Cannot create multiple context controls for the same context. Please specify unique account_id or course_id for each context control."),
            ));
        }
        (false, false) => {}
    }
    // `Account.find(ids)` / `Course.find(ids)`: every id must exist
    let mut acct_ids: Vec<i64> = Vec::new();
    let mut course_ids: Vec<i64> = Vec::new();
    for h in &items {
        if let Some(v) = h.get("account_id") {
            let id = int(v)?;
            if !acct_ids.contains(&id) {
                acct_ids.push(id);
            }
        }
        if let Some(v) = h.get("course_id") {
            let id = int(v)?;
            if !course_ids.contains(&id) {
                course_ids.push(id);
            }
        }
    }
    let raw_uniq = |k: &str| {
        let mut v: Vec<Value> = Vec::new();
        for h in &items {
            if let Some(x) = h.get(k) {
                let j = x.to_json();
                if !v.contains(&j) {
                    v.push(j);
                }
            }
        }
        v.len()
    };
    if raw_uniq("account_id") != acct_ids.len() || raw_uniq("course_id") != course_ids.len() {
        return Err(Fallback("context controls bulk with one id written two ways"));
    }
    let accounts = rows::accounts_roots(e.pool, &acct_ids).await?;
    let courses = rows::courses_accounts(e.pool, &course_ids).await?;
    if accounts.len() != acct_ids.len() || courses.len() != course_ids.len() {
        return e.render(ApiError::NotFound);
    }
    let reg = match reg {
        Some(r) => r,
        None => match super::deployments::registration(e, reg_raw).await?.filter(|r| r.workflow_state != "deleted") {
            Some(r) => r,
            None => return e.render(ApiError::NotFound),
        },
    };
    // `registration.local_copy_for(@account)`
    if reg.account_id != acc.id {
        return Err(Fallback("context controls bulk for an inherited registration"));
    }
    let app_id = reg.id;
    let user = e.user_id().expect("require_login");
    let course_account: HashMap<i64, i64> = courses.iter().map(|(id, a, _)| (*id, *a)).collect();
    let mut chain_ids = acct_ids.clone();
    for (_, a, _) in &courses {
        if !chain_ids.contains(a) {
            chain_ids.push(*a);
        }
    }
    let mut chains: HashMap<i64, Vec<i64>> = HashMap::new();
    for (orig, id, _, _) in grows::account_chains(e.pool, &chain_ids).await? {
        chains.entry(orig).or_default().push(id);
    }
    let mut ctls = Vec::with_capacity(items.len());
    for h in &items {
        let account_id = h.get("account_id").map(int).transpose()?;
        let course_id = h.get("course_id").map(int).transpose()?;
        let deployment_id = match h.get("deployment_id") {
            Some(v) => Some(to_i(v)?),
            None => root_dep,
        };
        let available = h.get("available").map(boolean).transpose()?.unwrap_or(true);
        let (root_account_id, path) = match (account_id, course_id) {
            (Some(a), _) => {
                let root = accounts.iter().find(|x| x.0 == a).and_then(|x| x.1).filter(|r| *r != 0);
                (root, account_path(chains.get(&a).ok_or(Fallback("context controls bulk chain missing"))?))
            }
            (None, Some(c)) => {
                let (_, ca, root) = courses.iter().find(|x| x.0 == c).copied().ok_or(Fallback("context controls bulk course missing"))?;
                let chain = chains.get(&ca).ok_or(Fallback("context controls bulk chain missing"))?;
                (Some(root), format!("{}c{c}.", account_path(chain)))
            }
            _ => unreachable!("validated above"),
        };
        ctls.push(Ctl { account_id, course_id, deployment_id, available, root_account_id, path });
    }
    if ctls.iter().any(|c| c.deployment_id.is_none()) {
        return Err(Fallback("context controls bulk without a deployment"));
    }
    let mut keys = HashSet::new();
    if !ctls.iter().all(|c| keys.insert((c.account_id, c.course_id))) {
        return Err(Fallback("context controls bulk with one context written two ways"));
    }
    // the deployments' contexts
    let mut dep_ids: Vec<i64> = Vec::new();
    for c in &ctls {
        let d = c.deployment_id.expect("checked");
        if !dep_ids.contains(&d) {
            dep_ids.push(d);
        }
    }
    let deps = grows::deployments_by_ids(e.pool, &dep_ids).await?;
    let dep_course: HashMap<i64, i64> = deps.iter().filter(|d| d.context_type == "Course").map(|d| (d.id, d.context_id)).collect();
    let dep_account: HashMap<i64, i64> = deps.iter().filter(|d| d.context_type == "Account").map(|d| (d.id, d.context_id)).collect();
    let dep_acct_ids: Vec<i64> = dep_account.values().copied().collect();
    let mut subs: HashMap<i64, HashSet<i64>> = HashMap::new();
    if !dep_acct_ids.is_empty() {
        for (orig, id) in grows::sub_account_ids_by_parent(e.pool, &dep_acct_ids).await? {
            subs.entry(orig).or_default().insert(id);
        }
    }
    let invalid: Vec<Value> = ctls
        .iter()
        .filter(|c| {
            let d = c.deployment_id.expect("checked");
            let ok = if let Some(cid) = dep_course.get(&d) {
                Some(*cid) == c.course_id
            } else {
                let account = c.account_id.or_else(|| c.course_id.and_then(|cid| course_account.get(&cid).copied()));
                let da = dep_account.get(&d).copied();
                (da.is_some() && da == account) || da.and_then(|da| subs.get(&da)).is_some_and(|s| account.is_some_and(|a| s.contains(&a)))
            };
            !ok
        })
        .map(|c| {
            let mut m = Map::new();
            m.insert("message".into(), json!("Context must belong to the deployment's context"));
            if let Some(a) = c.account_id {
                m.insert("account_id".into(), json!(a));
            }
            if let Some(cid) = c.course_id {
                m.insert("course_id".into(), json!(cid));
            }
            m.insert("deployment_id".into(), json!(c.deployment_id));
            Value::Object(m)
        })
        .collect();
    if !invalid.is_empty() {
        return Ok(errors(e, Value::Array(invalid)));
    }
    // `build_anchor_controls`
    let mut avail: HashMap<i64, bool> = rows::primary_availabilities(e.pool, &dep_ids).await?.into_iter().collect();
    for c in &ctls {
        let d = c.deployment_id.expect("checked");
        if c.account_id.is_some() && dep_account.get(&d).copied() == c.account_id {
            avail.insert(d, c.available);
        }
    }
    let possible: HashSet<(i64, i64)> = ctls.iter().filter_map(|c| c.account_id.map(|a| (a, c.deployment_id.expect("checked")))).collect();
    let mut anchors: Vec<Ctl> = Vec::new();
    for c in &ctls {
        let d = c.deployment_id.expect("checked");
        if dep_course.contains_key(&d) {
            continue;
        }
        let da = dep_account.get(&d).copied();
        if da.is_some() && da == c.account_id {
            continue;
        }
        let ca = c.course_id.and_then(|cid| course_account.get(&cid).copied());
        if c.course_id.is_some() && da == ca {
            continue;
        }
        let Some(account) = c.account_id.or(ca) else { continue };
        let chain = chains.get(&account).ok_or(Fallback("context controls bulk chain missing"))?;
        let Some(i) = da.and_then(|da| chain.iter().position(|x| *x == da)) else { continue };
        if i == 0 {
            return Err(Fallback("context controls bulk anchor at the chain's end"));
        }
        let anchor = chain[i - 1];
        if c.account_id == Some(anchor) || possible.contains(&(anchor, d)) {
            continue;
        }
        if anchors.iter().any(|a| a.account_id == Some(anchor) && a.deployment_id == Some(d)) {
            continue;
        }
        anchors.push(Ctl {
            account_id: Some(anchor),
            course_id: None,
            deployment_id: Some(d),
            available: avail.get(&d).copied().unwrap_or(true),
            root_account_id: c.root_account_id,
            path: account_path(&chain[i - 1..]),
        });
    }
    if !anchors.is_empty() {
        let pairs: Vec<(i64, i64)> = anchors.iter().map(|a| (a.account_id.expect("anchor"), a.deployment_id.expect("anchor"))).collect();
        let existing: HashSet<(i64, i64)> = rows::active_account_controls(e.pool, &pairs).await?.into_iter().collect();
        anchors.retain(|a| !existing.contains(&(a.account_id.expect("anchor"), a.deployment_id.expect("anchor"))));
    }
    ctls.extend(anchors);
    if ctls.iter().any(|c| c.root_account_id.is_none()) {
        return Err(Fallback("context controls bulk for a root account"));
    }
    super::context_controls::nav_cache_ok(e, &dep_ids).await?;
    let comment = super::context_controls::comment_param(e);
    let account_pairs: Vec<(i64, i64)> = ctls.iter().filter_map(|c| c.account_id.map(|a| (a, c.deployment_id.expect("checked")))).collect();
    let course_pairs: Vec<(i64, i64)> = ctls.iter().filter_map(|c| c.course_id.map(|a| (a, c.deployment_id.expect("checked")))).collect();
    let upsert = |c: &Ctl| UpsertControl {
        account_id: c.account_id,
        course_id: c.course_id,
        deployment_id: c.deployment_id.expect("checked"),
        available: c.available,
        registration_id: reg.id,
        app_id: Some(app_id),
        created_by_id: user,
        updated_by_id: user,
        root_account_id: c.root_account_id.expect("checked"),
        path: c.path.clone(),
    };
    let course_rows: Vec<UpsertControl> = ctls.iter().filter(|c| c.course_id.is_some()).map(upsert).collect();
    let account_rows: Vec<UpsertControl> = ctls.iter().filter(|c| c.account_id.is_some()).map(upsert).collect();
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    let old = rows::tracked_controls(&mut *tx, &account_pairs, &course_pairs).await?;
    let mut ids = rows::upsert_controls(&mut *tx, "course", &course_rows).await?;
    ids.extend(rows::upsert_controls(&mut *tx, "account", &account_rows).await?);
    let new = rows::tracked_controls(&mut *tx, &account_pairs, &course_pairs).await?;
    let diff = controls_diff(&old, &new);
    if !diff.is_empty() && super::context_controls::comment_too_long(comment.as_deref()) {
        // the entry's `create!` raises inside the transaction: it rolls back
        drop(tx);
        return Ok(super::context_controls::comment_invalid().render(e.call));
    }
    if !diff.is_empty() {
        let diff = json!({ "context_controls": diff }).to_string();
        rows::insert_control_history(&mut *tx, acc.id, reg.id, app_id, user, comment.as_deref(), &diff, &by_id(&old).to_string(), &by_id(&new).to_string(), now)
            .await?;
    }
    tx.commit().await?;
    let controls = grows::controls_by_ids(e.pool, &ids).await.map_err(Fallback::after_write)?;
    let calc = controls_json::preload_calculated_attrs(e, &controls).await.map_err(Fallback::after_write)?;
    let mut tpl = Templates::new(e);
    let mut out = Vec::with_capacity(controls.len());
    for c in &controls {
        let attrs = calc.get(&c.id).cloned().unwrap_or_default();
        out.push(controls_json::control_json(e, &mut tpl, c, Some(&attrs), true).await.map_err(Fallback::after_write)?);
    }
    Ok(e.call.enc.render(StatusCode::CREATED, Value::Array(out)))
}

/// A permitted scalar id param as AR casts it for a `where`: a plain
/// integer (`Some`), absent or nil (`None`).
fn opt_id(v: Option<&Param>) -> Result<Option<i64>, Fallback> {
    match v {
        None | Some(Param::Null) => Ok(None),
        Some(v) => int(v).map(Some),
    }
}

/// `Lti::ContextControlsController#create`: `params_for_control`, then
/// `Lti::ContextControlService.create_or_update` (the control, its anchor
/// and the `control_edit` history entry).
pub async fn create(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = param(&p, "account_id").to_string();
    let reg_raw = param(&p, "id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Controls).await?);
        create_one(&e, &acc, &reg_raw).await
    })
    .await
}

async fn create_one(e: &Env<'_>, acc: &AccountRow, reg_raw: &str) -> Outcome {
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let p = &e.call.params;
    let account_id = opt_id(p.value("account_id"))?;
    let course_id = opt_id(p.value("course_id"))?;
    // `registration` raises 404 inside `params_for_control`
    let Some(reg) = super::deployments::registration(e, reg_raw).await?.filter(|r| r.workflow_state != "deleted") else {
        return e.render(ApiError::NotFound);
    };
    let deployment_id = match p.value("deployment_id") {
        None | Some(Param::Null) => rows::root_account_deployment(e.pool, reg.id, templates, acc.id).await?,
        Some(v) => Some(int(v)?),
    };
    let available = p.value("available").map(boolean).transpose()?.unwrap_or(true);
    let Some(deployment_id) = deployment_id else {
        return Ok(errors(e, json!("No active deployment found for the root account.")));
    };
    let (account_id, course_id) = match (account_id, course_id) {
        (None, None) => return Ok(errors(e, json!("Either account_id or course_id must be present."))),
        ids => ids,
    };
    if rows::active_control_exists(e.pool, templates, reg.id, account_id, course_id, deployment_id).await? {
        return Ok(errors(e, json!("A context control for this deployment and context already exists.")));
    }
    let user = e.user_id().expect("require_login");
    if reg.account_id == e.site_admin {
        return Err(Fallback("context control create for a Site Admin registration"));
    }
    let existing = rows::find_control(e.pool, account_id, course_id, deployment_id, reg.id).await?;
    // `build_anchor_control`: `ContextExternalTool.find` raises 404
    let Some(dep) = grows::deployments_by_ids(e.pool, &[deployment_id]).await?.pop() else {
        return e.render(ApiError::NotFound);
    };
    // when both `account_id` and `course_id` are given, `build_anchor_control`
    // still runs `Course.find(course_id)` (404 if missing), then `save!` always
    // fails `validate_context_presence` (plus `context_belongs_to_deployment`)
    if let (Some(a), Some(c)) = (account_id, course_id) {
        if rows::courses_accounts(e.pool, &[c]).await?.is_empty() {
            return e.render(ApiError::NotFound);
        }
        let mut errs = vec!["Exactly one context must be present"];
        if dep.context_type == "Course" {
            if c != dep.context_id {
                errs.push("Context must be the deployment's context");
            }
        } else {
            let subs: HashSet<i64> = grows::sub_account_ids_by_parent(e.pool, &[dep.context_id]).await?.into_iter().map(|r| r.1).collect();
            if a != dep.context_id && !subs.contains(&a) {
                errs.push("Context must belong to the deployment's context");
            }
        }
        return Ok(errors(e, json!(errs)));
    }
    // the context: `Course.find` raises 404 here too
    let (ctx_account, root_account_id) = match (account_id, course_id) {
        (Some(a), _) => match rows::accounts_roots(e.pool, &[a]).await?.pop() {
            Some((_, root)) => (a, root.filter(|r| *r != 0).unwrap_or(a)),
            None => return Err(Fallback("context control create for a missing account")),
        },
        (None, Some(c)) => match rows::courses_accounts(e.pool, &[c]).await?.pop() {
            Some((_, a, root)) => (a, root),
            None => return e.render(ApiError::NotFound),
        },
        _ => unreachable!(),
    };
    let chain: Vec<i64> = grows::account_chains(e.pool, &[ctx_account]).await?.into_iter().map(|r| r.1).collect();
    let da = (dep.context_type == "Account").then_some(dep.context_id);
    // the anchor (`build_anchor_controls` with one control)
    let mut anchor: Option<(i64, String, bool)> = None;
    // Ruby compares the raw params to integer ids: a string `deployment_id`
    // misses `deployment_account_ids` (no anchor), and a string `account_id`
    // never equals the anchor, so the anchor is the control itself
    let account_int = matches!(p.value("account_id"), Some(Param::Num(_)));
    let dep_int = !matches!(p.value("deployment_id"), Some(Param::Str(_)));
    let skip = !dep_int || dep.context_type == "Course" || (account_int && da == account_id) || (course_id.is_some() && da == Some(ctx_account));
    if !skip {
        if let Some(i) = da.and_then(|da| chain.iter().position(|x| *x == da)) {
            if i == 0 {
                return Err(Fallback("context control anchor at the chain's end"));
            }
            let a = chain[i - 1];
            if !(account_int && account_id == Some(a)) {
                let mut avail: HashMap<i64, bool> = rows::primary_availabilities(e.pool, &[deployment_id]).await?.into_iter().collect();
                if account_int && da == account_id {
                    avail.insert(deployment_id, available);
                }
                let active = rows::active_account_controls(e.pool, &[(a, deployment_id)]).await?;
                let any = rows::control_taken(e.pool, Some(a), None, deployment_id, None).await?;
                if active.is_empty() && !any {
                    anchor = Some((a, account_path(&chain[i - 1..]), avail.get(&deployment_id).copied().unwrap_or(true)));
                }
            }
        }
    }
    // validations: `uniqueness` of the deployment per context, then
    // `context_belongs_to_deployment`
    if rows::control_taken(e.pool, account_id, course_id, deployment_id, existing.as_ref().map(|x| x.0)).await? {
        return Err(Fallback("context control create that isn't unique"));
    }
    let belongs = if dep.context_type == "Course" {
        course_id == Some(dep.context_id)
    } else {
        let subs: HashSet<i64> = grows::sub_account_ids_by_parent(e.pool, &[dep.context_id]).await?.into_iter().map(|r| r.1).collect();
        ctx_account == dep.context_id || subs.contains(&ctx_account)
    };
    if !belongs {
        let msg = if dep.context_type == "Course" {
            "Context must be the deployment's context"
        } else {
            "Context must belong to the deployment's context"
        };
        return Ok(errors(e, json!([msg])));
    }
    // the anchor duplicating the control fails its uniqueness check after
    // the control saves: the transaction rolls back, and `control.errors`
    // is empty
    if anchor.as_ref().is_some_and(|(a, _, _)| account_id == Some(*a)) {
        return Ok(errors(e, json!([])));
    }
    let dep_reg = dep.lti_registration_id.ok_or(Fallback("context control anchor on a deployment without a registration"))?;
    if anchor.is_some() && dep_reg != reg.id {
        return Err(Fallback("context control anchor on another registration's deployment"));
    }
    super::context_controls::nav_cache_ok(e, &[deployment_id]).await?;
    let comment = super::context_controls::comment_param(e);
    let path = match course_id {
        Some(c) => format!("{}c{c}.", account_path(&chain)),
        None => account_path(&chain),
    };
    let mut account_pairs = Vec::new();
    let mut course_pairs = Vec::new();
    match (account_id, course_id) {
        (Some(a), _) => account_pairs.push((a, deployment_id)),
        (None, Some(c)) => course_pairs.push((c, deployment_id)),
        _ => {}
    }
    if let Some((a, _, _)) = &anchor {
        account_pairs.push((*a, deployment_id));
    }
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    let old = rows::tracked_controls(&mut *tx, &account_pairs, &course_pairs).await?;
    let id = match &existing {
        Some((id, _)) => {
            rows::restore_control(&mut *tx, *id, available, user, now).await?;
            *id
        }
        None => {
            let c = rows::NewControl {
                available,
                path,
                deployment_id,
                registration_id: reg.id,
                account_id,
                course_id,
                created_by_id: Some(user),
                updated_by_id: Some(user),
                root_account_id,
                app_id: reg.id,
            };
            rows::insert_control(&mut *tx, &c, now).await?
        }
    };
    if let Some((a, path, avail)) = anchor {
        let c = rows::NewControl {
            available: avail,
            path,
            deployment_id,
            registration_id: dep_reg,
            account_id: Some(a),
            course_id: None,
            created_by_id: None,
            updated_by_id: None,
            root_account_id,
            app_id: dep_reg,
        };
        rows::insert_control(&mut *tx, &c, now).await?;
    }
    let new = rows::tracked_controls(&mut *tx, &account_pairs, &course_pairs).await?;
    let diff = controls_diff(&old, &new);
    if !diff.is_empty() && super::context_controls::comment_too_long(comment.as_deref()) {
        // the entry's `create!` raises inside `create_or_update`'s
        // transaction: it rolls back, and `control.errors` is empty
        drop(tx);
        return Ok(errors(e, json!([])));
    }
    if !diff.is_empty() {
        let diff = json!({ "context_controls": diff }).to_string();
        rows::insert_control_history(&mut *tx, root_account_id, reg.id, reg.id, user, comment.as_deref(), &diff, &by_id(&old).to_string(), &by_id(&new).to_string(), now)
            .await?;
    }
    tx.commit().await?;
    let c = grows::controls_by_ids(e.pool, &[id]).await.map_err(Fallback::after_write)?.pop().ok_or(Fallback::AFTER_WRITE)?;
    let mut tpl = Templates::new(e);
    let body = controls_json::control_json(e, &mut tpl, &c, None, true).await.map_err(Fallback::after_write)?;
    Ok(e.call.enc.render(StatusCode::CREATED, body))
}
