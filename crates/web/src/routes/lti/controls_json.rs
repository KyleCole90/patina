//! `Api::V1::Lti::Deployment#lti_deployment_json`,
//! `Api::V1::Lti::ContextControl#lti_context_control_json`, and
//! `Lti::ContextControlService.preload_calculated_attrs`.

use std::collections::{HashMap, HashSet};

use canvas_db::lti_gates_rows::{self as rows, ControlRow, DeploymentRow};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::Env;
use crate::api::{self, Fallback};

/// The attributes `preload_calculated_attrs` computes for one control.
#[derive(Clone, Debug, Default)]
pub(crate) struct Calc {
    pub subaccount_count: i64,
    pub course_count: i64,
    pub child_control_count: i64,
    pub display_path: Vec<String>,
    pub depth: i64,
    pub context_name: Option<String>,
}

fn t(d: NaiveDateTime) -> Value {
    Value::String(api::json::time(d.and_utc()))
}

/// `lti_registrations_templates` on each root account, memoized.
pub(crate) struct Templates<'a, 'e> {
    e: &'a Env<'e>,
    seen: HashMap<i64, bool>,
}

impl<'a, 'e> Templates<'a, 'e> {
    pub fn new(e: &'a Env<'e>) -> Self {
        Templates { e, seen: HashMap::new() }
    }

    pub async fn on(&mut self, root_account_id: i64) -> Result<bool, Fallback> {
        if let Some(v) = self.seen.get(&root_account_id) {
            return Ok(*v);
        }
        let v = self.e.account_flag(root_account_id, "lti_registrations_templates").await?;
        self.seen.insert(root_account_id, v);
        Ok(v)
    }
}

/// `lti_deployment_json(deployment, ..., context_controls:, calculated)`.
pub(crate) async fn deployment_json(
    e: &Env<'_>,
    tpl: &mut Templates<'_, '_>,
    d: &DeploymentRow,
    controls: Option<(&[ControlRow], &HashMap<i64, Calc>)>,
) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(d.id));
    m.insert("context_id".into(), json!(d.context_id));
    m.insert("context_type".into(), json!(d.context_type));
    // `lti_registration_id`: `app_id` under `lti_registrations_templates`
    let reg = if tpl.on(d.root_account_id).await? { d.app_id } else { d.lti_registration_id };
    m.insert("registration_id".into(), json!(reg));
    let opaque = e.opaque_id_for_context(&d.context_type, d.context_id).await?;
    let mut dep = format!("{}:{opaque}", d.id);
    dep.truncate(255);
    m.insert("deployment_id".into(), json!(dep));
    m.insert("context_name".into(), json!(d.context_name));
    let state = if matches!(d.workflow_state.as_str(), "deleted" | "disabled") { d.workflow_state.as_str() } else { "active" };
    m.insert("workflow_state".into(), json!(state));
    m.insert("root_account_deployment".into(), json!(d.context_is_root));
    if let Some((controls, calc)) = controls {
        let mut list = Vec::with_capacity(controls.len());
        for c in controls {
            let attrs = calc.get(&c.id).cloned().unwrap_or_default();
            list.push(control_json(e, tpl, c, Some(&attrs), false).await?);
        }
        m.insert("context_controls".into(), Value::Array(list));
    }
    Ok(Value::Object(m))
}

/// `lti_context_control_json(control, ..., calculated_attrs:, include_users:)`.
/// `calc` `None` is the default `{}`: the model computes its own counts and
/// `depth` is 0.
pub(crate) async fn control_json(
    e: &Env<'_>,
    tpl: &mut Templates<'_, '_>,
    c: &ControlRow,
    calc: Option<&Calc>,
    include_users: bool,
) -> Result<Value, Fallback> {
    let own;
    let (attrs, depth) = match calc {
        Some(a) => (a, a.depth),
        None => {
            own = preload_calculated_attrs(e, std::slice::from_ref(c)).await?.remove(&c.id).unwrap_or_default();
            (&own, 0)
        }
    };
    // `registration_id`: `app_id` when the deployment's root account has templates
    let dep_root = rows::deployments_by_ids(e.pool, &[c.deployment_id]).await?.first().map(|d| d.root_account_id);
    let templates = match dep_root {
        Some(root) => tpl.on(root).await?,
        None => false,
    };
    let mut m = Map::new();
    // `api_json(only: JSON_ATTRS)`: in `JSON_ATTRS` order
    m.insert("id".into(), json!(c.id));
    m.insert("account_id".into(), json!(c.account_id));
    m.insert("course_id".into(), json!(c.course_id));
    m.insert("registration_id".into(), json!(if templates { c.app_id } else { Some(c.registration_id) }));
    m.insert("deployment_id".into(), json!(c.deployment_id));
    m.insert("workflow_state".into(), json!(c.workflow_state));
    m.insert("created_at".into(), t(c.created_at));
    m.insert("updated_at".into(), t(c.updated_at));
    m.insert("available".into(), json!(c.available));
    m.insert("path".into(), json!(c.path));
    let name = match &attrs.context_name {
        Some(n) => Some(n.clone()),
        None => context_name(e, c).await?,
    };
    m.insert("context_name".into(), json!(name));
    m.insert("child_control_count".into(), json!(attrs.child_control_count));
    m.insert("subaccount_count".into(), json!(attrs.subaccount_count));
    m.insert("course_count".into(), json!(attrs.course_count));
    m.insert("display_path".into(), json!(attrs.display_path));
    m.insert("depth".into(), json!(depth));
    let user = |id: Option<i64>| async move {
        match id.filter(|_| include_users) {
            Some(uid) => user_json(e, uid).await,
            None => Ok(Value::Null),
        }
    };
    m.insert("created_by".into(), user(c.created_by_id).await?);
    m.insert("updated_by".into(), user(c.updated_by_id).await?);
    Ok(Value::Object(m))
}

/// `context_name`: `account&.name || course.name`.
async fn context_name(e: &Env<'_>, c: &ControlRow) -> Result<Option<String>, Fallback> {
    if let Some(a) = c.account_id {
        if let Some(Some(name)) = rows::account_name(e.pool, a).await? {
            return Ok(Some(name));
        }
    }
    match c.course_id {
        Some(id) => Ok(rows::course_accounts_names(e.pool, &[id]).await?.first().and_then(|r| r.2.clone())),
        // an account without a name: `course.name` on nil (rendered after
        // the action's writes, so the after-write 500)
        None => Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'name' for nil".into(),
        })),
    }
}

/// `user_json(user, @current_user, session, [], @account, nil, ["pseudonym"])`;
/// a missing user (`created_by.present?`) renders `nil`.
async fn user_json(e: &Env<'_>, uid: i64) -> Result<Value, Fallback> {
    if !rows::user_exists(e.pool, uid).await? {
        return Ok(Value::Null);
    }
    let excludes = ["pseudonym".to_string()];
    crate::routes::outcomes_rubrics::common::serialize_user_json_in_account(e.call, uid, None, e.call.ctx.domain_root_account.id, &[], &excludes).await
}

/// `self_and_all_parent_paths`: `a1.`, `a1.a2.`, ...
fn parent_paths(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for seg in path.split('.').filter(|s| !s.is_empty()) {
        cur.push_str(seg);
        cur.push('.');
        out.push(cur.clone());
    }
    out
}

/// `Lti::ContextControlService.preload_calculated_attrs(controls)`.
pub(crate) async fn preload_calculated_attrs(e: &Env<'_>, controls: &[ControlRow]) -> Result<HashMap<i64, Calc>, Fallback> {
    let pool = e.pool;
    let (account_controls, course_controls): (Vec<&ControlRow>, Vec<&ControlRow>) = controls.iter().partition(|c| c.account_id.is_some());
    let mut account_ids: Vec<i64> = Vec::new();
    for c in &account_controls {
        let a = c.account_id.expect("partitioned");
        if !account_ids.contains(&a) {
            account_ids.push(a);
        }
    }
    let mut subs: HashMap<i64, Vec<i64>> = account_ids.iter().map(|a| (*a, Vec::new())).collect();
    if !account_ids.is_empty() {
        for (parent, id) in rows::sub_account_ids_by_parent(pool, &account_ids).await? {
            subs.entry(parent).or_default().push(id);
        }
    }
    let mut all: Vec<i64> = account_ids.clone();
    all.extend(subs.values().flatten().copied());
    let counts: HashMap<i64, i64> = if all.is_empty() { HashMap::new() } else { rows::active_course_counts(pool, &all).await?.into_iter().collect() };
    let course_count = |id: i64| -> i64 {
        let sub = subs.get(&id).map(Vec::as_slice).unwrap_or(&[]);
        let mut seen = HashSet::new();
        std::iter::once(&id).chain(sub).filter(|a| seen.insert(**a)).map(|a| counts.get(a).copied().unwrap_or(0)).sum()
    };
    let dep_ids: Vec<i64> = {
        let mut v: Vec<i64> = controls.iter().map(|c| c.deployment_id).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let paths = if dep_ids.is_empty() { vec![] } else { rows::active_control_paths(pool, &dep_ids).await? };
    let by_dep = |dep: i64| paths.iter().filter(move |(d, _)| *d == dep).map(|(_, p)| p.as_str());
    let course_ids: Vec<i64> = course_controls.iter().filter_map(|c| c.course_id).collect();
    let courses = if course_ids.is_empty() { vec![] } else { rows::course_accounts_names(pool, &course_ids).await? };
    let mut chain_from: Vec<i64> = courses.iter().map(|c| c.1).collect();
    chain_from.extend(account_controls.iter().filter_map(|c| c.account_id));
    chain_from.sort_unstable();
    chain_from.dedup();
    let names: HashMap<i64, Option<String>> =
        if chain_from.is_empty() { HashMap::new() } else { rows::account_chain_names(pool, &chain_from).await?.into_iter().collect() };
    let course_names: HashMap<i64, Option<String>> = courses.iter().map(|c| (c.0, c.2.clone())).collect();
    let mut out = HashMap::new();
    for c in controls {
        // `path LIKE ANY ('path%')` then `start_with?`: the same prefix test
        let child = if c.account_id.is_some() {
            by_dep(c.deployment_id).filter(|p| p.starts_with(&c.path) && *p != c.path).count() as i64
        } else {
            0
        };
        let parents = parent_paths(&c.path);
        let depth = by_dep(c.deployment_id).filter(|p| parents.iter().any(|q| q == p) && c.path.starts_with(p) && *p != c.path).count() as i64;
        // Ruby's `split` drops trailing empty fields
        let mut segs: Vec<&str> = c.path.split('.').collect();
        while segs.last() == Some(&"") {
            segs.pop();
        }
        let display: Vec<String> = if segs.len() > 2 {
            segs[1..segs.len() - 1]
                .iter()
                .filter_map(|s| {
                    let id = crate::api::paginate::ruby_to_i(s.get(1..).unwrap_or(""));
                    names.get(&id).cloned().flatten()
                })
                .collect()
        } else {
            vec![]
        };
        let context_name = match (c.course_id.and_then(|id| course_names.get(&id).cloned().flatten()), c.account_id) {
            (Some(n), _) => Some(n),
            (None, Some(a)) => names.get(&a).cloned().flatten(),
            (None, None) => None,
        };
        let calc = match c.account_id {
            Some(a) => Calc {
                subaccount_count: subs.get(&a).map_or(0, |v| v.len() as i64),
                course_count: course_count(a),
                child_control_count: child,
                display_path: display,
                depth,
                context_name,
            },
            None => Calc { display_path: display, depth, context_name, ..Calc::default() },
        };
        out.insert(c.id, calc);
    }
    Ok(out)
}
