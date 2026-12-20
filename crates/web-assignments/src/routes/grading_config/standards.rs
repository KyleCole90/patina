//! `GradingStandard` (app/models/grading_standard.rb) and the reads of
//! `GradingStandardsController#index` (JSON), `GradingStandardsApiController`
//! and `GradingSchemesJsonController`.

use std::collections::HashMap;

use canvas_db::grading_config_rows::{self as rows, Scope, Standard, States};
use serde_json::{Map, Value, json};

use super::context::{
    Context, Kind, Meta, On, Outcome, Perms, finish, not_found, unauthorized, unauthorized_for,
    unauthorized_for_before_action, unknown_format_for,
};
use crate::api::{Call, Fallback};

/// A lower bound as YAML stored it: an Integer or a Float in Ruby.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Num {
    pub v: f64,
    pub int: bool,
}

impl Num {
    pub fn json(self) -> Value {
        if self.int { json!(self.v as i64) } else { json!(self.v) }
    }
}

/// `serialize :data` as Psych writes an array of `[name, lower_bound]`
/// pairs (including `BigDecimal` values from points-based schemes).
pub fn parse_data_res(yaml: &str) -> Result<Vec<(String, Num)>, Fallback> {
    if yaml.trim().is_empty() {
        return Ok(Vec::new());
    }
    let val = crate::api::raised::yaml(yaml)?;
    if matches!(val, canvas_core::yaml::Value::Nil) {
        return Ok(Vec::new());
    }
    let Some(rows) = val.as_array() else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'map' for grading standard data".into()));
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(pair) = row.as_array() else {
            return Err(Fallback::raised("NoMethodError", "undefined method '[]' for grading standard row".into()));
        };
        if pair.len() < 2 {
            return Err(Fallback::raised("NoMethodError", "undefined method 'round' for nil".into()));
        }
        let name = match &pair[0] {
            canvas_core::yaml::Value::Str(s) => s.clone(),
            canvas_core::yaml::Value::Int(n) => n.to_string(),
            canvas_core::yaml::Value::BigInt(n) => n.to_string(),
            canvas_core::yaml::Value::Float(f) => format!("{f:?}"),
            canvas_core::yaml::Value::Bool(b) => b.to_string(),
            canvas_core::yaml::Value::Nil => String::new(),
            other => format!("{other:?}"),
        };
        let num = match &pair[1] {
            canvas_core::yaml::Value::Int(n) => Num { v: *n as f64, int: true },
            canvas_core::yaml::Value::Float(v) => Num { v: *v, int: false },
            canvas_core::yaml::Value::BigDecimal(s) => {
                let v = canvas_core::yaml::parse_bigdecimal(s)
                    .map_err(|_| Fallback::raised("ArgumentError", format!("invalid value for BigDecimal(): \"{s}\"")))?;
                Num { v, int: false }
            }
            _ => return Err(Fallback::raised("NoMethodError", "undefined method 'round' for grading standard bound".into())),
        };
        out.push((name, num));
    }
    Ok(out)
}

pub fn parse_data(yaml: &str) -> Option<Vec<(String, Num)>> {
    parse_data_res(yaml).ok()
}

/// A grading standard with its data read.
pub struct Std {
    pub row: Standard,
    pub data: Vec<(String, Num)>,
}

impl Std {
    pub fn read(mut row: Standard) -> Result<Std, Fallback> {
        let mut data = parse_data_res(row.data.as_deref().unwrap_or(""))?;
        // `data` upgrades version 1 rows in memory (`GradingStandard.upgrade_data`)
        match row.version {
            Some(2) => {}
            Some(1) => {
                if data.is_empty() {
                    return Err(Fallback::raised("NoMethodError", "undefined method '[]=' for nil".into()));
                }
                for i in 0..data.len().saturating_sub(1) {
                    let next = data[i + 1].1.v;
                    data[i].1 = Num { v: ruby_round(next + 0.01, 4), int: false };
                }
                if let Some(last) = data.last_mut() {
                    last.1 = Num { v: 0.0, int: true };
                }
                row.version = Some(2);
            }
            other => {
                let v = other.map(|n| n.to_string()).unwrap_or_default();
                return Err(Fallback::raised(
                    "RuntimeError",
                    format!("Unknown GradingStandard data version: {v}"),
                ));
            }
        }
        Ok(Std { row, data })
    }

    /// `data_with_calculated_value`
    fn data_with_calculated_value(&self) -> Value {
        let points = self.row.points_based;
        Value::Array(
            self.data
                .iter()
                .map(|(name, value)| {
                    let calculated = if points {
                        decimal_round2(value.v * self.row.scaling_factor)
                    } else {
                        ruby_round(value.v * 100.0, 2)
                    };
                    json!({"name": name, "value": value.json(), "calculated_value": calculated})
                })
                .collect(),
        )
    }

    /// `data` as `as_json` writes it: `[[name, value], ...]`.
    fn data_pairs(&self) -> Value {
        Value::Array(self.data.iter().map(|(n, v)| json!([n, v.json()])).collect())
    }

    /// `formatted_data`
    fn data_named(&self) -> Value {
        Value::Array(self.data.iter().map(|(n, v)| json!({"name": n, "value": v.json()})).collect())
    }
}

/// `Float#round(digits)` for small digits (`rb_float_round`, `round_half_up`).
pub fn ruby_round(x: f64, digits: i32) -> f64 {
    let s = 10f64.powi(digits);
    let xs = x * s;
    let mut f = xs.round();
    if x > 0.0 {
        if (f + 0.5) / s <= x {
            f += 1.0;
        }
    } else if (f - 0.5) / s >= x {
        f -= 1.0;
    }
    f / s
}

/// `(float * BigDecimal).round(2)`: the float's shortest decimal times an
/// exact two-place factor, rounded half up, as a float.
fn decimal_round2(product_of_float_and_cents: f64) -> f64 {
    // both factors carry at most 4 + 2 decimal places, so the product is
    // exact at 6 places once rounded there
    let micro = (product_of_float_and_cents * 1e6).round() as i128;
    let cents = (micro + if micro >= 0 { 5000 } else { -5000 }) / 10000;
    cents as f64 / 100.0
}

/// What one request knows about the standards it renders.
pub struct Render<'p, 'a> {
    pub call: &'a Call,
    pub perms: &'p mut Perms<'a>,
    pub ctx: &'a Context,
    /// `Account.site_admin.feature_enabled?(:archived_grading_schemes)`
    pub archived_flag: bool,
    names: HashMap<(String, i64), Option<String>>,
}

impl<'p, 'a> Render<'p, 'a> {
    pub async fn new(call: &'a Call, perms: &'p mut Perms<'a>, ctx: &'a Context) -> Result<Render<'p, 'a>, Fallback> {
        let archived_flag = perms.site_admin_flag("archived_grading_schemes").await?;
        Ok(Render { call, perms, ctx, archived_flag, names: HashMap::new() })
    }

    fn pool(&self) -> &canvas_db::PgPool {
        self.call.ctx.app.db.default_pool()
    }

    async fn name(&mut self, ty: &str, id: i64) -> Result<Option<String>, Fallback> {
        let key = (ty.to_string(), id);
        if !self.names.contains_key(&key) {
            let Some(name) = rows::name_of(self.pool(), ty, id).await? else {
                return Err(Fallback::raised("NoMethodError", "undefined method 'name' for nil".into()));
            };
            self.names.insert(key.clone(), name);
        }
        Ok(self.names[&key].clone())
    }

    /// `standard.grants_right?(user, :manage)`: its context's `manage_grading_schemes`.
    pub async fn manage(&mut self, s: &Standard) -> Result<bool, Fallback> {
        let on = match s.context_type.as_str() {
            "Course" => On::Course(s.context_id),
            "Account" => On::Account(s.context_id),
            _ => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'grants_right?' for nil".into(),
                ));
            }
        };
        self.perms.grants(on, "manage_grading_schemes").await
    }

    /// `assessed_assignment?`
    pub async fn assessed(&self, s: &Standard) -> Result<bool, Fallback> {
        if self.archived_flag && rows::default_for_an_account(self.pool(), s.id).await? {
            return Ok(true);
        }
        Ok(rows::graded_assignment(self.pool(), s.id).await?)
    }

    /// `used_as_default?`
    async fn used_as_default(&self, s: &Standard) -> Result<bool, Fallback> {
        let now = self.call.ctx.clock.now_naive();
        Ok(rows::default_for_a_live_course(self.pool(), s.id, now).await?
            || rows::default_for_an_account(self.pool(), s.id).await?)
    }

    /// `GradingStandard.for(context, include_archived:, include_parent_accounts:)`
    pub async fn scope_for_context(&self, include_archived: bool, include_parents: bool) -> Result<Scope, Fallback> {
        let codes = self.ctx.context_codes();
        if !self.archived_flag {
            return Ok(Scope::Codes(States::Active, codes));
        }
        Ok(match &self.ctx.kind {
            Kind::Account(a) if include_parents => Scope::Codes(States::NonDeleted, codes),
            Kind::Account(a) => Scope::Context(States::NonDeleted, "Account", a.id),
            Kind::Course(c) => {
                let states = if include_archived { States::NonDeleted } else { States::Active };
                let scope = Scope::Codes(states, codes);
                match self.archived_default(c.grading_standard_id).await? {
                    None => scope,
                    Some(id) => {
                        let mut ids = self.ids(&scope).await?;
                        ids.push(id);
                        Scope::Ids(ids)
                    }
                }
            }
        })
    }

    /// `GradingStandard.for(assignment, include_archived:)`
    pub async fn scope_for_assignment(&self, assignment: &rows::Assignment, include_archived: bool) -> Result<Scope, Fallback> {
        if !self.archived_flag {
            return Ok(Scope::Codes(States::Active, vec![format!("assignment_{}", assignment.id)]));
        }
        let states = if include_archived { States::NonDeleted } else { States::Active };
        let mut ids = self.ids(&Scope::Codes(states, self.ctx.context_codes())).await?;
        ids.extend(self.archived_default(self.ctx.grading_standard_id()).await?);
        ids.extend(self.archived_default(assignment.grading_standard_id).await?);
        Ok(Scope::Ids(ids))
    }

    async fn ids(&self, scope: &Scope) -> Result<Vec<i64>, Fallback> {
        Ok(rows::standards(self.pool(), scope).await?.into_iter().map(|s| s.id).collect())
    }

    /// The standard `id` names, when it is archived.
    async fn archived_default(&self, id: Option<i64>) -> Result<Option<i64>, Fallback> {
        let Some(id) = id else { return Ok(None) };
        let row = rows::standard(self.pool(), id).await?;
        Ok(row.filter(|s| s.workflow_state == "archived").map(|s| s.id))
    }

    /// `grading_standard_json` (`Api::V1::GradingStandard`).
    pub fn api_json(&self, s: &Std) -> Value {
        let r = &s.row;
        json!({
            "id": r.id,
            "title": r.title,
            "context_type": r.context_type,
            "context_id": r.context_id,
            "scaling_factor": r.scaling_factor,
            "points_based": r.points_based,
            "grading_scheme": s.data_with_calculated_value(),
        })
    }

    /// `standard.as_json(methods: JSON_METHODS, permissions: { user: })`
    /// in `GradingStandardsController`.
    /// `leading` names the attributes this request wrote, which ActiveRecord's
    /// lazy attribute set lists first.
    pub async fn controller_json(&mut self, s: &Std, leading: &[&str]) -> Result<Value, Fallback> {
        let r = &s.row;
        let context_name = self.name(&r.context_type, r.context_id).await?;
        let mut display_name = String::new();
        if let Some(u) = r.user_id {
            let un = self.name("User", u).await?.ok_or_else(|| {
                Fallback::raised("NoMethodError", "undefined method '+' for nil".into())
            })?;
            display_name.push_str(&un);
            display_name.push_str(", ");
        }
        let cn = context_name.as_deref().ok_or_else(|| {
            Fallback::raised("TypeError", "no implicit conversion of nil into String".into())
        })?;
        display_name.push_str(cn);
        if display_name.is_empty() {
            let locale = self.ctx.locale(self.call).await?;
            display_name = crate::i18n::t(&locale, "unknown_grading_details", "Unknown Details", &[]);
        }
        let assessed = self.assessed(r).await?;
        let manage = self.manage(r).await?;
        let mut h = Map::new();
        h.insert("id".into(), json!(r.id));
        h.insert("title".into(), json!(r.title));
        h.insert("data".into(), s.data_pairs());
        h.insert("context_id".into(), json!(r.context_id));
        h.insert("context_type".into(), json!(r.context_type));
        h.insert("created_at".into(), json!(time(r.created_at)));
        h.insert("updated_at".into(), json!(time(r.updated_at)));
        h.insert("user_id".into(), json!(r.user_id));
        h.insert("usage_count".into(), json!(r.usage_count));
        h.insert("context_code".into(), json!(r.context_code));
        h.insert("workflow_state".into(), json!(r.workflow_state));
        h.insert("migration_id".into(), json!(r.migration_id));
        h.insert("version".into(), json!(r.version));
        h.insert("root_account_id".into(), json!(r.root_account_id));
        h.insert("points_based".into(), json!(r.points_based));
        h.insert("scaling_factor".into(), json!(r.scaling_factor));
        let mut h: Map<String, Value> = leading
            .iter()
            .filter_map(|k| h.get(*k).map(|v| (k.to_string(), v.clone())))
            .chain(h.iter().filter(|(k, _)| !leading.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())))
            .collect();
        h.insert("display_name".into(), json!(display_name));
        h.insert("assessed_assignment?".into(), json!(assessed));
        h.insert("context_name".into(), json!(context_name));
        h.insert("permissions".into(), json!({"manage": manage}));
        Ok(json!({"grading_standard": h}))
    }

    /// `base_grading_scheme_json`
    async fn base_scheme_json(&mut self, s: &Std) -> Result<Map<String, Value>, Fallback> {
        let r = &s.row;
        let context_name = self.name(&r.context_type, r.context_id).await?;
        let manage = self.manage(r).await?;
        let mut h = Map::new();
        h.insert("id".into(), json!(r.id.to_string()));
        h.insert("title".into(), json!(r.title));
        h.insert("scaling_factor".into(), json!(r.scaling_factor));
        h.insert("points_based".into(), json!(r.points_based));
        h.insert("context_type".into(), json!(r.context_type));
        h.insert("context_id".into(), json!(r.context_id));
        h.insert("workflow_state".into(), json!(r.workflow_state));
        h.insert("context_name".into(), json!(context_name));
        h.insert("permissions".into(), json!({"manage": manage}));
        h.insert("data".into(), s.data_named());
        Ok(h)
    }

    /// `to_grading_scheme_json`
    pub async fn scheme_json(&mut self, s: &Std) -> Result<Value, Fallback> {
        let mut h = self.base_scheme_json(s).await?;
        h.insert("assessed_assignment".into(), json!(self.assessed(&s.row).await?));
        h.insert("used_as_default".into(), json!(self.used_as_default(&s.row).await?));
        Ok(Value::Object(h))
    }

    /// `default_to_json`: an unsaved default standard built on the context.
    async fn default_json(&mut self) -> Result<Value, Fallback> {
        let manage = match &self.ctx.kind {
            Kind::Course(c) => On::Course(c.id),
            Kind::Account(a) => On::Account(a.id),
        };
        let manage = self.perms.grants(manage, "manage_grading_schemes").await?;
        let context_name = self.ctx.name().map(str::to_string);
        let locale = self.ctx.locale(self.call).await?;
        let title = crate::i18n::t_inferred(&locale, "Default Canvas Grading Scheme", &[]);
        let data: Vec<Value> = DEFAULT_SCHEME.iter().map(|(n, v)| json!({"name": n, "value": v})).collect();
        Ok(json!({
            "id": "",
            "title": title,
            "scaling_factor": 1.0,
            "points_based": false,
            "context_type": self.ctx.type_name(),
            "context_id": self.ctx.id(),
            "workflow_state": null,
            "context_name": context_name,
            "permissions": {"manage": manage},
            "data": data,
        }))
    }

    async fn load_sorted(&self, scope: &Scope) -> Result<Vec<Std>, Fallback> {
        rows::standards_sorted(self.pool(), scope).await?.into_iter().map(Std::read).collect()
    }
}

/// `GradingStandard.default_grading_scheme`, highest first.
pub const DEFAULT_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94), ("A-", 0.9), ("B+", 0.87), ("B", 0.84), ("B-", 0.8), ("C+", 0.77), ("C", 0.74),
    ("C-", 0.7), ("D+", 0.67), ("D", 0.64), ("D-", 0.61), ("F", 0.0),
];

fn time(t: chrono::NaiveDateTime) -> String {
    crate::api::json::time(t.and_utc())
}

fn on_context(ctx: &Context) -> On {
    match &ctx.kind {
        Kind::Course(c) => On::Course(c.id),
        Kind::Account(a) => On::Account(a.id),
    }
}

/// `GradingStandardsController#index` as JSON: `authorized_action(@context,
/// :manage_grading_schemes)`, then `GradingStandard.for(@context).sorted.limit(100)`.
pub async fn controller_index(call: &Call, meta: &Meta, ctx: &Context) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(on_context(ctx), "manage_grading_schemes").await? {
        return Ok(unauthorized(call));
    }
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let scope = r.scope_for_context(false, true).await?;
    let mut out = Vec::new();
    for s in r.load_sorted(&scope).await? {
        out.push(r.controller_json(&s, &[]).await?);
    }
    Ok(finish(call, meta, call.json(Value::Array(out))))
}

/// `GradingStandardsApiController#context_index` and `#context_show`.
pub async fn api_read(call: &Call, ctx: &Context, id: Option<&str>) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(on_context(ctx), "read").await? {
        return Ok(unauthorized(call));
    }
    let r = Render::new(call, &mut perms, ctx).await?;
    let pool = call.ctx.app.db.default_pool();
    let all = rows::context_standards(pool, ctx.type_name(), ctx.id()).await?;
    match id {
        None => {
            let list = all.into_iter().map(|s| Std::read(s).map(|s| r.api_json(&s))).collect::<Result<Vec<_>, _>>()?;
            Ok(call.json(Value::Array(list)))
        }
        Some(raw) => {
            let Some((s, _)) = find_by_param(call, all, crate::api::format::api_id(raw)?)? else {
                return not_found(call, ctx);
            };
            Ok(call.json(r.api_json(&Std::read(s)?)))
        }
    }
}

/// `relation.find(params[:id])` over already-loaded rows, returning the row and
/// whether a non-API path suffix asks for a non-JSON format.
pub fn find_by_param(call: &Call, rows: Vec<Standard>, raw: &str) -> Result<Option<(Standard, bool)>, Fallback> {
    let (id_str, non_json_ext) = if call.ctx.api {
        (raw, false)
    } else {
        match crate::api::format::split(raw)? {
            (id, crate::api::format::Format::None) => (id, false),
            (id, crate::api::format::Format::Other("json")) => (id, false),
            (id, _) => (id, true),
        }
    };
    let Some(id) = crate::api::find::find_id(id_str)? else {
        return Ok(None);
    };
    Ok(rows.into_iter().find(|s| s.id == id).map(|s| (s, non_json_ext)))
}

/// Which `GradingSchemesJsonController` read.
#[derive(Clone, Copy, Debug)]
pub enum SchemeRead {
    DetailList,
    SummaryList,
    Show,
    Default,
    AccountDefault,
    Grouped,
}

pub async fn scheme_read(call: &Call, meta: &Meta, ctx: &Context, action: SchemeRead, id: Option<&str>) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let read_right = match ctx.kind {
        Kind::Course(_) => "read_as_admin",
        Kind::Account(_) => "read",
    };
    // `validate_read_permission`
    if matches!(action, SchemeRead::DetailList | SchemeRead::SummaryList | SchemeRead::Show | SchemeRead::Grouped)
        && !perms.grants(on_context(ctx), read_right).await?
    {
        return unauthorized_for_before_action(call, meta, ctx, None);
    }
    let include_archived = call.params.get("include_archived") == Some("true");
    let pool = call.ctx.app.db.default_pool();
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let body = match action {
        SchemeRead::SummaryList => {
            let Some(s) = scheme_scope(&r, call, ctx, include_archived, true).await? else {
                return not_found(call, ctx);
            };
            if !meta.wants_json {
                return Err(unknown_format_for(ctx, None));
            }
            let list = r.load_sorted(&s).await?;
            Value::Array(
                list.iter()
                    .map(|s| json!({"title": s.row.title, "id": s.row.id.to_string(), "context_type": s.row.context_type}))
                    .collect(),
            )
        }
        SchemeRead::Grouped => {
            let Some(s) = scheme_scope(&r, call, ctx, include_archived, true).await? else {
                return not_found(call, ctx);
            };
            let (mut archived, mut active) = (Vec::new(), Vec::new());
            let list = r.load_sorted(&s).await?;
            for s in list.iter().filter(|s| s.row.workflow_state == "archived") {
                archived.push(r.scheme_json(s).await?);
            }
            for s in list.iter().filter(|s| s.row.workflow_state == "active") {
                active.push(r.scheme_json(s).await?);
            }
            json!({"archived": archived, "active": active})
        }
        SchemeRead::DetailList => {
            let Some(s) = scheme_scope(&r, call, ctx, include_archived, false).await? else {
                return not_found(call, ctx);
            };
            if !meta.wants_json {
                return Err(unknown_format_for(ctx, None));
            }
            let mut out = Vec::new();
            for s in r.load_sorted(&s).await? {
                out.push(r.scheme_json(&s).await?);
            }
            Value::Array(out)
        }
        SchemeRead::Show => {
            let Some(s) = scheme_scope(&r, call, ctx, include_archived, true).await? else {
                return not_found(call, ctx);
            };
            let found = find_by_param(call, rows::standards(pool, &s).await?, id.unwrap_or_default())?;
            let Some((row, non_json_ext)) = found else {
                return not_found(call, ctx);
            };
            if !meta.wants_json || non_json_ext {
                return Err(unknown_format_for(ctx, None));
            }
            r.scheme_json(&Std::read(row)?).await?
        }
        SchemeRead::Default => {
            if !meta.wants_json {
                return Err(unknown_format_for(ctx, None));
            }
            r.default_json().await?
        }
        SchemeRead::AccountDefault => {
            if !r.perms.site_admin_flag("default_account_grading_scheme").await? {
                // the action returns without rendering
                return Ok(finish(call, meta, no_content()));
            }
            if !r.perms.grants(on_context(ctx), "read").await? {
                return unauthorized_for(call, meta, ctx, None);
            }
            if !meta.wants_json {
                return Err(unknown_format_for(ctx, None));
            }
            match ctx.grading_standard_id() {
                None => Value::Null,
                Some(id) => match rows::standard(pool, id).await? {
                    None => Value::Null,
                    Some(row) => r.scheme_json(&Std::read(row)?).await?,
                },
            }
        }
    };
    Ok(finish(call, meta, call.json(body)))
}

/// `grading_standards_for_context(include_parent_accounts:)`
pub(super) async fn scheme_scope(
    r: &Render<'_, '_>,
    call: &Call,
    ctx: &Context,
    include_archived: bool,
    include_parents: bool,
) -> Result<Option<Scope>, Fallback> {
    let Some(raw) = call.params.get("assignment_id") else {
        return Ok(Some(r.scope_for_context(include_archived, include_parents).await?));
    };
    let Kind::Course(c) = &ctx.kind else {
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'assignments' for an instance of Account".into(),
        ));
    };
    // `@context.assignments.find(params[:assignment_id])`
    let found = match crate::api::find::find_id(raw)? {
        Some(id) => rows::course_assignment(call.ctx.app.db.default_pool(), c.id, id).await?,
        None => None,
    };
    match found {
        Some(a) => Ok(Some(r.scope_for_assignment(&a, include_archived).await?)),
        None => Ok(None),
    }
}

pub fn no_content() -> axum::response::Response {
    use axum::response::IntoResponse;
    axum::http::StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_psych_scheme_data() {
        let yaml = "---\n- - A\n  - 0.94\n- - B+\n  - 0.5\n- - 'yes'\n  - 0\n";
        let data = parse_data(yaml).unwrap();
        assert_eq!(data[0], ("A".into(), Num { v: 0.94, int: false }));
        assert_eq!(data[2], ("yes".into(), Num { v: 0.0, int: true }));
        assert_eq!(
            parse_data("---\n- - \"A\\u00e9\"\n  - 0.9\n").unwrap(),
            vec![("Aé".into(), Num { v: 0.9, int: false })]
        );
        assert_eq!(parse_data("---\n- - \"Y\"\n  - 0.9\n").unwrap()[0].0, "Y");
        assert_eq!(
            parse_data("---\n- - A\n  - !ruby/object:BigDecimal 18:0.9e0\n").unwrap(),
            vec![("A".into(), Num { v: 0.9, int: false })]
        );
        assert_eq!(parse_data("--- []\n").unwrap(), vec![]);
    }

    #[test]
    fn rounds_like_ruby() {
        assert_eq!(ruby_round(0.945 * 100.0, 2), 94.5);
        assert_eq!(ruby_round(0.94 * 100.0, 2), 94.0);
        assert_eq!(decimal_round2(0.9 * 4.0), 3.6);
        assert_eq!(decimal_round2(0.7525 * 3.33), 2.51);
    }
}
