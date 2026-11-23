//! Grading standard writes: `GradingStandardsApiController#create`,
//! `#update`, `#destroy`; `GradingStandardsController#create`, `#update`,
//! `#destroy`; `GradingSchemesJsonController#archive` and `#update`. Each
//! runs `GradingStandard`'s attribute writers, validations and save
//! callbacks as Rails orders them.

use axum::http::StatusCode;
use canvas_db::grading_config_rows::{self as rows, Standard, StandardWrite};
use serde_json::{Map, Value, json};

use super::context::{Context, Kind, Meta, On, Outcome, Perms, finish, not_found, unauthorized};
use super::standards::{DEFAULT_SCHEME, Num, Render, Std, ruby_round};
use crate::api::{ApiError, Call, Fallback};

/// A grading standard as a save sees it.
struct Draft {
    old: Option<Standard>,
    title: Option<String>,
    data: Vec<(String, Num)>,
    /// `data=` ran in this request.
    data_assigned: bool,
    points_based: bool,
    scaling_factor: f64,
    workflow_state: String,
    user_id: Option<i64>,
}

impl Draft {
    fn new() -> Draft {
        Draft {
            old: None,
            title: None,
            data: vec![],
            data_assigned: false,
            points_based: false,
            scaling_factor: 1.0,
            workflow_state: "active".into(),
            user_id: None,
        }
    }

    fn from(s: Std) -> Draft {
        Draft {
            title: s.row.title.clone(),
            data: s.data,
            data_assigned: false,
            points_based: s.row.points_based,
            scaling_factor: s.row.scaling_factor,
            workflow_state: s.row.workflow_state.clone(),
            user_id: s.row.user_id,
            old: Some(s.row),
        }
    }

    /// `data=`: each lower bound `round(4)` (an Integer stays one).
    fn set_data(&mut self, data: Vec<(String, Num)>) {
        self.data = data
            .into_iter()
            .map(|(n, v)| (n, if v.int { v } else { Num { v: ruby_round(v.v, 4), int: false } }))
            .collect();
        self.data_assigned = true;
    }

    /// `standard_data=`: rows of `name`/`value`, values as percents.
    fn set_standard_data(&mut self, rows: Vec<(Option<String>, Option<String>)>) -> Result<(), Fallback> {
        if self.points_based {
            // `value.to_f / scaling_factor` is a BigDecimal, which Psych writes with a tag
            return Err(Fallback("points-based scheme data"));
        }
        let mut res: Vec<(String, f64)> = Vec::new();
        for (name, value) in rows {
            let (Some(name), Some(value)) = (name, value) else { continue };
            let v = ruby_to_f(&value)? / 100.0;
            match res.iter_mut().find(|(n, _)| *n == name) {
                Some(slot) => slot.1 = v,
                None => res.push((name, v)),
            }
        }
        // `sort_by { lower_bound }.reverse`; ties only come with duplicate
        // values, which fail validation
        res.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.set_data(res.into_iter().map(|(n, v)| (n, Num { v, int: false })).collect());
        Ok(())
    }

    /// `valid?`: `errors` as `[(attribute, message, type)]`, in add order.
    fn errors(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let mut e = Vec::new();
        if self.data.is_empty() {
            e.push(("data", "can't be blank", "blank"));
        } else {
            let mut seen: Vec<f64> = Vec::new();
            let dup = self.data.iter().any(|(_, v)| {
                let d = seen.contains(&v.v);
                seen.push(v.v);
                d
            });
            const NEG: &str = "grading scheme values cannot be negative";
            const DUP: &str = "grading scheme cannot contain duplicate values";
            const LONG: &str = "a grading scheme name is too long";
            const ZERO: &str = "grading schemes must have 0% for the lowest grade";
            if self.data.iter().any(|(_, v)| v.v < 0.0) {
                e.push(("data", NEG, NEG));
            }
            if dup {
                e.push(("data", DUP, DUP));
            }
            if self.data.iter().any(|(n, _)| n.chars().count() > 255) {
                e.push(("data", LONG, LONG));
            }
            if self.data.iter().all(|(_, v)| v.v.abs() >= f64::EPSILON) {
                e.push(("data", ZERO, ZERO));
            }
        }
        if !self.points_based && self.scaling_factor != 1.0 {
            const SCALE: &str = "must be 1 if scheme points_based is false";
            e.push(("scaling_factor", SCALE, SCALE));
        }
        e
    }

    fn data_changed(&self) -> bool {
        match &self.old {
            None => true,
            Some(old) => {
                let old = super::standards::parse_data(old.data.as_deref().unwrap_or("")).unwrap_or_default();
                old != self.data
            }
        }
    }
}

/// `render json: record.errors, status: :bad_request`.
fn errors_json(call: &Call, errors: &[(&str, &str, &str)]) -> axum::response::Response {
    let mut by: Map<String, Value> = Map::new();
    for (attr, message, ty) in errors {
        let list = by.entry(attr.to_string()).or_insert_with(|| json!([]));
        list.as_array_mut()
            .expect("array")
            .push(json!({"attribute": attr, "message": message, "type": ty}));
    }
    call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"errors": by})))
}

/// `String#to_f` for the values a form sends.
fn ruby_to_f(s: &str) -> Result<f64, Fallback> {
    let t = s.trim_start();
    if t.contains('_') {
        return Err(Fallback("to_f on a value with underscores"));
    }
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    let mut any = digits(&mut i);
    if i < b.len() && b[i] == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
        i += 1;
        any |= digits(&mut i);
    }
    if !any {
        return Ok(0.0);
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        if digits(&mut j) {
            i = j;
        }
    }
    t[..i].parse::<f64>().map_err(|_| Fallback("to_f"))
}

/// Psych's YAML for the data rows, or `None` for a name this writer
/// doesn't know how Psych would quote.
fn dump_data(data: &[(String, Num)]) -> Option<String> {
    if data.is_empty() {
        return Some("--- []\n".into());
    }
    let mut out = String::from("---\n");
    for (name, value) in data {
        let name = match name.as_str() {
            // Psych double-quotes the one-letter booleans and single-quotes the rest
            "y" | "Y" | "n" | "N" => format!("\"{name}\""),
            "yes" | "Yes" | "YES" | "no" | "No" | "NO" | "true" | "True" | "TRUE" | "false" | "False"
            | "FALSE" | "on" | "On" | "ON" | "off" | "Off" | "OFF" | "null" | "Null" | "NULL" => format!("'{name}'"),
            plain if plain.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && plain.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | ' ' | '/' | '(' | ')' | '!'))
                && !plain.ends_with(' ')
                && !plain.contains("  ") =>
            {
                plain.to_string()
            }
            _ => return None,
        };
        out.push_str(&format!("- - {name}\n  - {}\n", ruby_number(*value)?));
    }
    Some(out)
}

/// `Float#to_s` / `Integer#to_s` in the range scheme values take.
fn ruby_number(n: Num) -> Option<String> {
    if n.int {
        return Some(format!("{}", n.v as i64));
    }
    if n.v != 0.0 && (n.v.abs() < 1e-4 || n.v.abs() >= 1e16) {
        return None;
    }
    let s = format!("{:?}", n.v);
    Some(s)
}

/// The context a standard belongs to, for `standard.grants_right?(:manage)`.
fn manage_on(ctx: &Context, s: &Standard) -> Result<On, Fallback> {
    match (s.context_type.as_str(), &ctx.kind) {
        ("Course", Kind::Course(c)) if c.id == s.context_id => Ok(On::Course(c.id)),
        ("Account", _) if ctx.chain.iter().any(|a| a.id == s.context_id) => Ok(On::Account(s.context_id)),
        _ => Err(Fallback("standard outside the context's chain")),
    }
}

fn on_context(ctx: &Context) -> On {
    match &ctx.kind {
        Kind::Course(c) => On::Course(c.id),
        Kind::Account(a) => On::Account(a.id),
    }
}

/// Runs the save callbacks and writes the row. `Ok(Err(response))` is a
/// failed validation.
async fn save(call: &Call, ctx: &Context, d: &mut Draft) -> Result<Result<Standard, axum::response::Response>, Fallback> {
    let errors = d.errors();
    if !errors.is_empty() {
        if !ctx.english(call).await? {
            return Err(Fallback("translated validation messages"));
        }
        return Ok(Err(errors_json(call, &errors)));
    }
    let pool = call.ctx.app.db.default_pool();
    // `trim_whitespace`, if: :will_save_change_to_data?
    if d.data_assigned && d.data_changed() {
        for (name, _) in d.data.iter_mut() {
            *name = name.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0').to_string();
        }
    }
    let data = match (&d.old, d.data_assigned) {
        (Some(old), false) => old.data.clone().unwrap_or_default(),
        _ => dump_data(&d.data).ok_or(Fallback("scheme name Psych would quote"))?,
    };
    let (context_type, context_id) = match &d.old {
        Some(old) => (if old.context_type == "Course" { "Course" } else { "Account" }, old.context_id),
        None => (ctx.type_name(), ctx.id()),
    };
    if d.old.as_ref().is_some_and(|o| o.context_type != "Course" && o.context_type != "Account") {
        return Err(Fallback("standard on another context type"));
    }
    let usage_count = match &d.old {
        Some(old) => rows::active_assignment_count(pool, old.id).await?,
        None => 0,
    };
    let root_account_id = match &d.old {
        Some(old) => old.root_account_id,
        None => Some(match &ctx.kind {
            Kind::Course(c) => c.root_account_id,
            Kind::Account(a) => a.root_id(),
        }),
    };
    let w = StandardWrite {
        title: d.title.clone(),
        data,
        context_id,
        context_type,
        user_id: d.user_id,
        usage_count,
        context_code: format!("{}_{context_id}", context_type.to_ascii_lowercase()),
        workflow_state: d.workflow_state.clone(),
        version: 2,
        root_account_id,
        points_based: d.points_based,
        scaling_factor: d.scaling_factor,
    };
    let now = call.ctx.clock.now_naive();
    let id = match &d.old {
        None => rows::insert_standard(pool, &w, now).await?,
        Some(old) => {
            let changed = old.title != w.title
                || old.data.as_deref() != Some(w.data.as_str())
                || old.user_id != w.user_id
                || old.usage_count.map(i64::from) != Some(w.usage_count)
                || old.context_code.as_deref() != Some(w.context_code.as_str())
                || old.workflow_state != w.workflow_state
                || old.version != Some(2)
                || old.points_based != w.points_based
                || old.scaling_factor != w.scaling_factor;
            if changed {
                rows::update_standard(pool, old.id, &w, now).await?;
            }
            old.id
        }
    };
    let row = rows::standard(pool, id).await?.ok_or(Fallback("saved standard row"))?;
    Ok(Ok(row))
}

/// Rack's nested params for `name[][key]` lists of hashes.
fn hash_list(call: &Call, name: &str) -> Result<Option<Vec<Map<String, Value>>>, Fallback> {
    let prefix = format!("{name}[]");
    let mut out: Option<Vec<Map<String, Value>>> = None;
    for (k, v) in call.params.pairs() {
        let Some(rest) = k.strip_prefix(name) else { continue };
        if !rest.starts_with('[') {
            continue;
        }
        let Some(key) = k.strip_prefix(&prefix).and_then(|r| r.strip_prefix('[')).and_then(|r| r.strip_suffix(']')) else {
            return Err(Fallback("nested param shape"));
        };
        if key.contains('[') {
            return Err(Fallback("nested param shape"));
        }
        let list = out.get_or_insert_with(Vec::new);
        match list.last_mut() {
            Some(last) if !last.contains_key(key) => {
                last.insert(key.to_string(), json!(v));
            }
            _ => {
                let mut h = Map::new();
                h.insert(key.to_string(), json!(v));
                list.push(h);
            }
        }
    }
    Ok(out)
}

/// `grading_standard[standard_data][<row>][key]` rows, in first-seen order.
fn standard_data_rows(call: &Call) -> Result<Option<Vec<(Option<String>, Option<String>)>>, Fallback> {
    let prefix = "grading_standard[standard_data][";
    let mut rows: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    let mut any = false;
    for (k, v) in call.params.pairs() {
        let Some(rest) = k.strip_prefix(prefix) else { continue };
        any = true;
        let Some((row, key)) = rest.split_once("][") else {
            return Err(Fallback("standard_data shape"));
        };
        let key = key.strip_suffix(']').ok_or(Fallback("standard_data shape"))?;
        let slot = match rows.iter().position(|(r, _, _)| r == row) {
            Some(i) => &mut rows[i],
            None => {
                rows.push((row.to_string(), None, None));
                rows.last_mut().expect("pushed")
            }
        };
        match key {
            "name" => slot.1 = Some(v.clone()),
            "value" => slot.2 = Some(v.clone()),
            _ => {}
        }
    }
    Ok(any.then(|| rows.into_iter().map(|(_, n, v)| (n, v)).collect()))
}

/// ActiveRecord's boolean cast of a form value.
fn cast_bool(v: &str) -> Result<bool, Fallback> {
    match v {
        "" => Err(Fallback("blank boolean")),
        "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF" => Ok(false),
        _ => Ok(true),
    }
}

/// ActiveRecord's `decimal(5,2)` cast of a form value.
fn cast_scale(v: &str) -> Result<f64, Fallback> {
    let n: f64 = v.trim().parse().map_err(|_| Fallback("non-numeric scaling factor"))?;
    if !(0.0..1000.0).contains(&n) {
        return Err(Fallback("scaling factor out of range"));
    }
    Ok((n * 100.0).round() / 100.0)
}

/// `build_grading_scheme(params)`: title, points_based, scaling_factor,
/// then `standard_data` from `grading_scheme_entry[]`.
fn build_grading_scheme(call: &Call, d: &mut Draft) -> Result<(), Fallback> {
    if let Some(t) = call.params.get("title") {
        d.title = Some(t.to_string());
    }
    if let Some(p) = call.params.get("points_based") {
        d.points_based = cast_bool(p)?;
    }
    if let Some(s) = call.params.get("scaling_factor") {
        d.scaling_factor = cast_scale(s)?;
    }
    let entries = hash_list(call, "grading_scheme_entry")?.unwrap_or_default();
    let rows = entries
        .iter()
        .map(|h| (h.get("name").and_then(Value::as_str).map(str::to_string), h.get("value").and_then(Value::as_str).map(str::to_string)))
        .collect();
    d.set_standard_data(rows)
}

/// `GradingStandardsApiController#create`
pub async fn api_create(call: &Call, ctx: &Context) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(on_context(ctx), "manage_grading_schemes").await? {
        return Ok(unauthorized(call));
    }
    let mut d = Draft::new();
    build_grading_scheme(call, &mut d)?;
    d.user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let row = match save(call, ctx, &mut d).await? {
        Ok(row) => row,
        Err(res) => return Ok(res),
    };
    let r = Render::new(call, &mut perms, ctx).await?;
    Ok(call.json(r.api_json(&Std::read(row)?)))
}

/// The standard `params[:grading_standard_id]` names in `@context.grading_standards`.
async fn context_standard(call: &Call, ctx: &Context, raw: &str) -> Result<Option<Std>, Fallback> {
    let all = rows::context_standards(call.ctx.app.db.default_pool(), ctx.type_name(), ctx.id()).await?;
    super::standards::find_by_param(all, raw)?.map(Std::read).transpose()
}

/// `GradingStandardsApiController#update`
pub async fn api_update(call: &Call, ctx: &Context, raw: &str) -> Outcome {
    let Some(s) = context_standard(call, ctx, raw).await? else {
        return not_found(call);
    };
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(manage_on(ctx, &s.row)?, "manage_grading_schemes").await? {
        return Ok(unauthorized(call));
    }
    let r = Render::new(call, &mut perms, ctx).await?;
    let scheme_keys = ["grading_scheme_entry", "points_based", "scaling_factor"].iter().any(|k| call.params.has(k));
    let assessed = r.assessed(&s.row).await?;
    let mut d = Draft::from(s);
    if assessed && scheme_keys {
        if !ctx.english(call).await? {
            return Err(Fallback("translated error message"));
        }
        let msg = "Cannot modify grading scheme data, points_based setting, or scaling_factor for a grading standard that has been used for grading. Only the title can be updated.";
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"errors": {"base": [msg]}}))));
    }
    if scheme_keys {
        build_grading_scheme(call, &mut d)?;
    } else if let Some(t) = call.params.get("title") {
        d.title = Some(t.to_string());
    }
    let row = match save(call, ctx, &mut d).await? {
        Ok(row) => row,
        Err(res) => return Ok(res),
    };
    Ok(call.json(r.api_json(&Std::read(row)?)))
}

/// `GradingStandard#destroy`: nullify the accounts using it, refuse a used
/// scheme, then save it as deleted. `Ok(None)` when it saved.
async fn destroy(call: &Call, ctx: &Context, r: &Render<'_, '_>, d: &mut Draft) -> Result<Option<axum::response::Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let old = d.old.as_ref().expect("persisted");
    // `prevent_deletion_of_used_schemes` raises past the controller (a 500)
    if r.archived_flag && rows::graded_assignment(pool, old.id).await? {
        return Err(Fallback("deleting a used scheme raises"));
    }
    if !d.errors().is_empty() {
        return Err(Fallback("destroying an invalid standard"));
    }
    rows::nullify_account_defaults(pool, old.id).await?;
    d.workflow_state = "deleted".into();
    match save(call, ctx, d).await? {
        Ok(_) => Ok(None),
        Err(res) => Ok(Some(res)),
    }
}

/// `GradingStandardsApiController#destroy`
pub async fn api_destroy(call: &Call, ctx: &Context, raw: &str) -> Outcome {
    let Some(s) = context_standard(call, ctx, raw).await? else {
        return not_found(call);
    };
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(manage_on(ctx, &s.row)?, "manage_grading_schemes").await? {
        return Ok(unauthorized(call));
    }
    let r = Render::new(call, &mut perms, ctx).await?;
    let mut d = Draft::from(s);
    if let Some(res) = destroy(call, ctx, &r, &mut d).await? {
        return Ok(res);
    }
    let row = rows::standard(call.ctx.app.db.default_pool(), d.old.as_ref().expect("persisted").id)
        .await?
        .ok_or(Fallback("destroyed standard row"))?;
    Ok(call.json(r.api_json(&Std::read(row)?)))
}

/// `grading_standard_params`: `params[:grading_standard].permit(:title,
/// standard_data:, data:)`, applied to the draft.
fn controller_params(call: &Call, d: &mut Draft) -> Result<(), Fallback> {
    if call.params.has("grading_standard[data]") {
        return Err(Fallback("grading_standard[data] param"));
    }
    if let Some(t) = call.params.get("grading_standard[title]") {
        d.title = Some(t.to_string());
    }
    if let Some(rows) = standard_data_rows(call)? {
        d.set_standard_data(rows)?;
    }
    Ok(())
}

/// The standard `params[:id]` names in `GradingStandard.for(@context)`.
async fn scoped_standard(r: &Render<'_, '_>, call: &Call, raw: &str) -> Result<Option<Std>, Fallback> {
    let scope = r.scope_for_context(false, true).await?;
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    super::standards::find_by_param(all, raw)?.map(Std::read).transpose()
}

#[derive(Clone, Copy, Debug)]
pub enum ControllerWrite {
    Create,
    Update,
    Destroy,
}

/// `GradingStandardsController#create`, `#update`, `#destroy`.
pub async fn controller_write(call: &Call, meta: &Meta, ctx: &Context, action: ControllerWrite, raw: Option<&str>) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let user = call.ctx.login.as_ref().map(|l| l.user.id);
    if let ControllerWrite::Create = action {
        if !perms.grants(on_context(ctx), "manage_grading_schemes").await? {
            return Ok(finish(call, meta, unauthorized(call)));
        }
        let mut d = Draft::new();
        controller_params(call, &mut d)?;
        if d.data.is_empty() {
            d.set_data(DEFAULT_SCHEME.iter().map(|(n, v)| (n.to_string(), Num { v: *v, int: false })).collect());
        }
        d.user_id = user;
        let row = match save(call, ctx, &mut d).await? {
            Ok(row) => row,
            Err(res) => return Ok(finish(call, meta, res)),
        };
        let mut r = Render::new(call, &mut perms, ctx).await?;
        let body = r.controller_json(&Std::read(row)?, &[]).await?;
        return Ok(finish(call, meta, call.json(body)));
    }
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let Some(s) = scoped_standard(&r, call, raw.unwrap_or_default()).await? else {
        return not_found(call);
    };
    if !r.manage(&s.row).await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    let id = s.row.id;
    let mut d = Draft::from(s);
    // attributes written in this request lead `as_json`'s keys
    let mut leading: Vec<&'static str> = Vec::new();
    match action {
        ControllerWrite::Update => {
            d.user_id = user;
            leading.push("user_id");
            if call.params.has("grading_standard[title]") {
                leading.push("title");
            }
            controller_params(call, &mut d)?;
            if d.data_assigned {
                leading.extend(["version", "data", "workflow_state"]);
            } else {
                leading.extend(["workflow_state", "data"]);
            }
            if let Err(res) = save(call, ctx, &mut d).await? {
                return Ok(finish(call, meta, res));
            }
        }
        ControllerWrite::Destroy => {
            leading.extend(["workflow_state", "data"]);
            if let Some(res) = destroy(call, ctx, &r, &mut d).await? {
                return Ok(finish(call, meta, res));
            }
        }
        ControllerWrite::Create => unreachable!("handled above"),
    }
    leading.extend(["usage_count", "context_code"]);
    let row = rows::standard(call.ctx.app.db.default_pool(), id).await?.ok_or(Fallback("saved standard row"))?;
    let body = r.controller_json(&Std::read(row)?, &leading).await?;
    Ok(finish(call, meta, call.json(body)))
}

/// `GradingSchemesJsonController#archive`
pub async fn archive(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    if call.params.get("assignment_id").is_some() {
        return Err(Fallback("archive with assignment_id"));
    }
    let include_archived = call.params.get("include_archived") == Some("true");
    let scope = r.scope_for_context(include_archived, true).await?;
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some(s) = super::standards::find_by_param(all, raw)?.map(Std::read).transpose()? else {
        return not_found(call);
    };
    if !r.manage(&s.row).await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    if s.row.workflow_state != "active" {
        return Err(Fallback("archive! from another state"));
    }
    let mut d = Draft::from(s);
    // `update_attribute`: callbacks, no validations
    d.workflow_state = "archived".into();
    let row = save_unvalidated(call, ctx, &mut d).await?;
    let body = r.scheme_json(&Std::read(row)?).await?;
    Ok(finish(call, meta, call.json(body)))
}

async fn save_unvalidated(call: &Call, ctx: &Context, d: &mut Draft) -> Result<Standard, Fallback> {
    if !d.errors().is_empty() {
        return Err(Fallback("update_attribute on an invalid standard"));
    }
    match save(call, ctx, d).await? {
        Ok(row) => Ok(row),
        Err(_) => Err(Fallback("validation on update_attribute")),
    }
}

/// `GradingSchemesJsonController#update`, with its JSON body.
pub async fn scheme_update(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let body = call.json.as_ref().ok_or(Fallback("scheme update without a JSON body"))?;
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    if call.params.get("assignment_id").is_some() || body.contains_key("assignment_id") {
        return Err(Fallback("scheme update with assignment_id"));
    }
    let include_archived = call.params.get("include_archived") == Some("true")
        || body.get("include_archived").and_then(Value::as_str) == Some("true");
    let scope = r.scope_for_context(include_archived, false).await?;
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some(s) = super::standards::find_by_param(all, raw)?.map(Std::read).transpose()? else {
        return not_found(call);
    };
    if !r.manage(&s.row).await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    let mut d = Draft::from(s);
    d.user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    // `grading_scheme_payload`: every key assigned, missing ones as nil
    d.title = match body.get("title") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) => Some(t.clone()),
        Some(_) => return Err(Fallback("non-string title")),
    };
    d.points_based = match body.get("points_based") {
        Some(Value::Bool(b)) => *b,
        _ => return Err(Fallback("points_based not a boolean")),
    };
    d.scaling_factor = match body.get("scaling_factor") {
        Some(Value::Number(n)) => cast_scale(&n.to_string())?,
        _ => return Err(Fallback("scaling_factor not a number")),
    };
    // `to_grading_standard_data`: a hash, so a repeated name keeps its first place
    let Some(Value::Array(rows_in)) = body.get("data") else {
        return Err(Fallback("data not an array"));
    };
    let mut data: Vec<(String, Num)> = Vec::new();
    for row in rows_in {
        let (Some(Value::String(name)), Some(Value::Number(n))) = (row.get("name"), row.get("value")) else {
            return Err(Fallback("data row shape"));
        };
        let v = if let Some(i) = n.as_i64() {
            Num { v: i as f64, int: true }
        } else {
            Num { v: n.as_f64().ok_or(Fallback("data value"))?, int: false }
        };
        match data.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = v,
            None => data.push((name.clone(), v)),
        }
    }
    d.set_data(data);
    let row = match save(call, ctx, &mut d).await? {
        Ok(row) => row,
        Err(res) => return Ok(finish(call, meta, res)),
    };
    let body = r.scheme_json(&Std::read(row)?).await?;
    Ok(finish(call, meta, call.json(body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_like_ruby() {
        assert_eq!(ruby_to_f("90").unwrap(), 90.0);
        assert_eq!(ruby_to_f(" 50.5%").unwrap(), 50.5);
        assert_eq!(ruby_to_f("abc").unwrap(), 0.0);
        assert_eq!(ruby_to_f("1e2x").unwrap(), 100.0);
        let d = vec![("A".to_string(), Num { v: 0.9, int: false }), ("F".to_string(), Num { v: 0.0, int: true })];
        assert_eq!(dump_data(&d).unwrap(), "---\n- - A\n  - 0.9\n- - F\n  - 0\n");
        assert_eq!(dump_data(&[("yes".into(), Num { v: 0.0, int: false })]).unwrap(), "---\n- - 'yes'\n  - 0.0\n");
        assert_eq!(dump_data(&[("Y".into(), Num { v: 0.0, int: false })]).unwrap(), "---\n- - \"Y\"\n  - 0.0\n");
        assert!(dump_data(&[("1.5".into(), Num { v: 0.0, int: false })]).is_none());
        assert_eq!(ruby_number(Num { v: 0.0, int: false }).unwrap(), "0.0");
    }
}
