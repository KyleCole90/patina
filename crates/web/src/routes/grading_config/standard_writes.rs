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
use crate::api::{ApiError, Call, Fallback, Param};

/// A grading standard as a save sees it.
struct Draft {
    old: Option<Standard>,
    title: Option<String>,
    data: Vec<(String, Num)>,
    /// `data=` ran in this request.
    data_assigned: bool,
    /// `standard_data=` divided by `BigDecimal` `scaling_factor` (Psych writes `!ruby/object:BigDecimal`).
    data_bigdecimal: bool,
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
            data_bigdecimal: false,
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
            data_bigdecimal: false,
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

    /// `standard_data=`: rows of `name`/`value`, divided by `scaling_factor` (points-based) or 100.0.
    fn set_standard_data(&mut self, rows: Vec<(Option<String>, Option<String>)>) -> Result<(), Fallback> {
        let divisor = if self.points_based {
            if !self.scaling_factor.is_finite() || self.scaling_factor <= 0.0 {
                return Err(Fallback("points-based scheme data"));
            }
            self.scaling_factor
        } else {
            100.0
        };
        let mut res: Vec<(String, f64)> = Vec::new();
        for (name, value) in rows {
            let (Some(name), Some(value)) = (name, value) else { continue };
            let v = ruby_to_f(&value)? / divisor;
            match res.iter_mut().find(|(n, _)| *n == name) {
                Some(slot) => slot.1 = v,
                None => res.push((name, v)),
            }
        }
        // `sort_by { lower_bound }.reverse`; ties only come with duplicate
        // values, which fail validation
        res.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.set_data(res.into_iter().map(|(n, v)| (n, Num { v, int: false })).collect());
        self.data_bigdecimal = self.points_based;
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
#[cfg(test)]
fn dump_data(data: &[(String, Num)]) -> Option<String> {
    dump_data_fmt(data, false)
}

fn dump_data_fmt(data: &[(String, Num)], bigdecimal: bool) -> Option<String> {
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
        let rendered = if bigdecimal {
            format!("!ruby/object:BigDecimal {}", ruby_bigdecimal(value.v)?)
        } else {
            ruby_number(*value)?
        };
        out.push_str(&format!("- - {name}\n  - {rendered}\n"));
    }
    Some(out)
}

/// Formats a 4-decimal-place rounded finite `f64` as Ruby's `BigDecimal#_dump`
/// (e.g. `0.9 -> "9:0.9e0"`, `0.0 -> "9:0.0"`, `1.25 -> "18:0.125e1"`).
fn ruby_bigdecimal(v: f64) -> Option<String> {
    if !v.is_finite() {
        return None;
    }
    let scaled = (v * 10_000.0).round() as i64;
    if scaled == 0 {
        return Some("9:0.0".to_string());
    }
    let neg = scaled < 0;
    let abs = scaled.unsigned_abs();
    let int_part = abs / 10_000;
    let frac_part = abs % 10_000;
    let prec = if int_part > 0 && frac_part > 0 { 18 } else { 9 };
    let full = format!("{int_part}{frac_part:04}");
    let trimmed_lead = full.trim_start_matches('0');
    let lead_zeros = full.len() - trimmed_lead.len();
    let exp = (full.len() as i32 - 4) - (lead_zeros as i32);
    let sig = trimmed_lead.trim_end_matches('0');
    let sign = if neg { "-" } else { "" };
    Some(format!("{prec}:{sign}0.{sig}e{exp}"))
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
        _ => dump_data_fmt(&d.data, d.data_bigdecimal).ok_or(Fallback("scheme name Psych would quote"))?,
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
    let row = rows::standard(pool, id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    Ok(Ok(row))
}

/// `standard_data=`'s rows: each `name` and `value` as `to_s`. A row that
/// isn't a hash, or a name that isn't a string, goes to Rails.
fn data_rows(v: &Param) -> Result<Vec<(Option<String>, Option<String>)>, Fallback> {
    let rows: Vec<&Param> = match v {
        Param::List(items) => items.iter().collect(),
        Param::Hash(h) => h.iter().map(|(_, r)| r).collect(),
        _ => return Err(Fallback("standard_data shape")),
    };
    rows.into_iter()
        .map(|row| {
            let Param::Hash(_) = row else { return Err(Fallback("standard_data shape")) };
            let name = match row.get("name") {
                None | Some(Param::Null) => None,
                Some(Param::Str(n)) => Some(n.clone()),
                Some(_) => return Err(Fallback("standard_data name type")),
            };
            let value = match row.get("value") {
                None | Some(Param::Null) => None,
                Some(Param::Str(v) | Param::Num(v)) => Some(v.clone()),
                Some(_) => return Err(Fallback("standard_data value type")),
            };
            Ok((name, value))
        })
        .collect()
}

/// `data=` from a JSON `[[name, lower_bound], ...]`. A form string can't
/// `round`, so Rails would raise; that goes to Rails too.
fn data_pairs(v: &Param) -> Result<Vec<(String, Num)>, Fallback> {
    let Param::List(rows) = v else { return Err(Fallback("data shape")) };
    rows.iter()
        .map(|row| match row {
            Param::List(pair) => match pair.as_slice() {
                [Param::Str(name), Param::Num(n)] => Ok((name.clone(), json_num(n)?)),
                _ => Err(Fallback("data row shape")),
            },
            _ => Err(Fallback("data row shape")),
        })
        .collect()
}

/// A JSON number as Ruby parses it: an Integer, or a Float.
fn json_num(text: &str) -> Result<Num, Fallback> {
    match text.parse::<i64>() {
        Ok(i) => Ok(Num { v: i as f64, int: true }),
        Err(_) => Ok(Num { v: text.parse().map_err(|_| Fallback("data value"))?, int: false }),
    }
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
    let rows = match call.params.value("grading_scheme_entry") {
        Some(entries @ Param::List(_)) => data_rows(entries)?,
        None => vec![],
        Some(_) => return Err(Fallback("nested param shape")),
    };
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
    Ok(call.json(r.api_json(&Std::read(row).map_err(Fallback::after_write)?)))
}

/// The standard `params[:grading_standard_id]` names in `@context.grading_standards`.
async fn context_standard(call: &Call, ctx: &Context, raw: &str) -> Result<Option<Std>, Fallback> {
    let all = rows::context_standards(call.ctx.app.db.default_pool(), ctx.type_name(), ctx.id()).await?;
    super::standards::find_by_param(all, crate::api::format::api_id(raw)?)?.map(Std::read).transpose()
}

/// `GradingStandardsApiController#update`
pub async fn api_update(call: &Call, ctx: &Context, raw: &str) -> Outcome {
    let Some(s) = context_standard(call, ctx, raw).await? else {
        return not_found(call, ctx);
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
    Ok(call.json(r.api_json(&Std::read(row).map_err(Fallback::after_write)?)))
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
    match save(call, ctx, d).await.map_err(Fallback::after_write)? {
        Ok(_) => Ok(None),
        Err(res) => Ok(Some(res)),
    }
}

/// `GradingStandardsApiController#destroy`
pub async fn api_destroy(call: &Call, ctx: &Context, raw: &str) -> Outcome {
    let Some(s) = context_standard(call, ctx, raw).await? else {
        return not_found(call, ctx);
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
        .ok_or_else(|| Fallback::after_write(Fallback("destroyed standard row")))?;
    Ok(call.json(r.api_json(&Std::read(row).map_err(Fallback::after_write)?)))
}

/// `grading_standard_params`: `params[:grading_standard].permit(:title,
/// standard_data:, data:)`, applied to the draft.
fn controller_params(call: &Call, d: &mut Draft) -> Result<(), Fallback> {
    let Some(g) = call.params.value("grading_standard") else { return Ok(()) };
    let Param::Hash(attrs) = g else { return Err(Fallback("grading_standard is not a hash")) };
    // `permit` keeps the request's key order, and assignment follows it
    for (k, v) in attrs {
        match (k.as_str(), v) {
            ("title", Param::Str(t)) => d.title = Some(t.clone()),
            ("title", Param::Null) => d.title = None,
            ("title", _) => return Err(Fallback("grading_standard[title] type")),
            ("data", v) => d.set_data(data_pairs(v)?),
            ("standard_data", v) => d.set_standard_data(data_rows(v)?)?,
            _ => {}
        }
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
        let body = r.controller_json(&Std::read(row).map_err(Fallback::after_write)?, &[]).await?;
        return Ok(finish(call, meta, call.json(body)));
    }
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let Some(s) = scoped_standard(&r, call, raw.unwrap_or_default()).await? else {
        return super::context::not_found_in_tab(call, ctx, Some("grading_standards"));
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
            if let Some(res) = destroy(call, ctx, &r, &mut d).await.map_err(Fallback::after_write)? {
                return Ok(finish(call, meta, res));
            }
        }
        ControllerWrite::Create => unreachable!("handled above"),
    }
    leading.extend(["usage_count", "context_code"]);
    let row = rows::standard(call.ctx.app.db.default_pool(), id).await?.ok_or_else(|| Fallback::after_write(Fallback("saved standard row")))?;
    let body = r.controller_json(&Std::read(row).map_err(Fallback::after_write)?, &leading).await?;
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
        return not_found(call, ctx);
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
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await?;
    Ok(finish(call, meta, call.json(body)))
}

async fn save_unvalidated(call: &Call, ctx: &Context, d: &mut Draft) -> Result<Standard, Fallback> {
    if !d.errors().is_empty() {
        return Err(Fallback("update_attribute on an invalid standard"));
    }
    match save(call, ctx, d).await? {
        Ok(row) => Ok(row),
        Err(_) => Err(Fallback::after_write(Fallback("validation on update_attribute"))),
    }
}

/// `GradingSchemesJsonController#update`, with its JSON body.
pub async fn scheme_update(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let p = &call.params;
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    if p.has("assignment_id") {
        return Err(Fallback("scheme update with assignment_id"));
    }
    let include_archived = matches!(p.value("include_archived"), Some(Param::Str(s)) if s == "true");
    let scope = r.scope_for_context(include_archived, false).await?;
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some(s) = super::standards::find_by_param(all, raw)?.map(Std::read).transpose()? else {
        return not_found(call, ctx);
    };
    if !r.manage(&s.row).await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    let mut d = Draft::from(s);
    d.user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    scheme_payload(p, &mut d)?;
    let row = match save(call, ctx, &mut d).await? {
        Ok(row) => row,
        Err(res) => return Ok(finish(call, meta, res)),
    };
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await?;
    Ok(finish(call, meta, call.json(body)))
}

/// `grading_scheme_payload`, assigned to the draft.
fn scheme_payload(p: &crate::api::Params, d: &mut Draft) -> Result<(), Fallback> {
    // `grading_scheme_payload`: every key assigned, missing ones as nil
    d.title = match p.value("title") {
        None | Some(Param::Null) => None,
        Some(Param::Str(t)) => Some(t.clone()),
        Some(_) => return Err(Fallback("non-string title")),
    };
    d.points_based = match p.value("points_based") {
        Some(Param::Bool(b)) => *b,
        _ => return Err(Fallback("points_based not a boolean")),
    };
    d.scaling_factor = match p.value("scaling_factor") {
        Some(Param::Num(n)) => cast_scale(n)?,
        _ => return Err(Fallback("scaling_factor not a number")),
    };
    // `to_grading_standard_data`: a hash, so a repeated name keeps its first place
    let Some(Param::List(rows_in)) = p.value("data") else {
        return Err(Fallback("data not an array"));
    };
    let mut data: Vec<(String, Num)> = Vec::new();
    for row in rows_in {
        let (Some(Param::Str(name)), Some(Param::Num(n))) = (row.get("name"), row.get("value")) else {
            return Err(Fallback("data row shape"));
        };
        let v = json_num(n)?;
        match data.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = v,
            None => data.push((name.clone(), v)),
        }
    }
    d.set_data(data);
    Ok(())
}

/// `GradingSchemesJsonController#create`
pub async fn scheme_create(call: &Call, meta: &Meta, ctx: &Context) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(on_context(ctx), "manage_grading_schemes").await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    let mut d = Draft::new();
    scheme_payload(&call.params, &mut d)?;
    let row = match save(call, ctx, &mut d).await? {
        Ok(row) => row,
        Err(res) => return Ok(finish(call, meta, res)),
    };
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await?;
    Ok(finish(call, meta, call.json(body)))
}

/// `GradingSchemesJsonController#destroy`
pub async fn scheme_destroy(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    if call.params.get("assignment_id").is_some() {
        return Err(Fallback("scheme destroy with assignment_id"));
    }
    let include_archived = call.params.get("include_archived") == Some("true");
    let scope = r.scope_for_context(include_archived, true).await?;
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some(s) = super::standards::find_by_param(all, raw)?.map(Std::read).transpose()? else {
        return not_found(call, ctx);
    };
    if !r.manage(&s.row).await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    let mut d = Draft::from(s);
    if let Some(res) = destroy(call, ctx, &r, &mut d).await? {
        return Ok(finish(call, meta, res));
    }
    Ok(finish(call, meta, call.json(json!({}))))
}

/// `GradingSchemesJsonController#unarchive`: `GradingStandard.archived.for_context(@context).find`.
pub async fn unarchive(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let scope = rows::Scope::Codes(rows::States::Archived, ctx.context_codes());
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some(s) = super::standards::find_by_param(all, raw)?.map(Std::read).transpose()? else {
        return not_found(call, ctx);
    };
    if !r.manage(&s.row).await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    let mut d = Draft::from(s);
    d.workflow_state = "active".into();
    let row = save_unvalidated(call, ctx, &mut d).await?;
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await?;
    Ok(finish(call, meta, call.json(body)))
}

/// `GradingSchemesJsonController#update_account_default_grading_scheme`:
/// updates `accounts.grading_standard_id` and recomputes affected assignments
/// (inline in test mode, via delayed job in production, matching `delay_if_production`).
pub async fn set_account_default(call: &Call, meta: &Meta, ctx: &Context) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.site_admin_flag("default_account_grading_scheme").await? {
        // the action returns without rendering
        return Ok(finish(call, meta, super::standards::no_content()));
    }
    let Kind::Account(ref acct) = ctx.kind else {
        return Ok(finish(call, meta, super::standards::no_content()));
    };
    if !perms.grants(on_context(ctx), "manage").await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }

    let pool = call.ctx.app.db.default_pool();
    let gs_opt: Option<Std> = match call.params.value("id") {
        None | Some(Param::Null) => None,
        Some(p) => {
            let Some(id_str) = p.text() else {
                return not_found(call, ctx);
            };
            if id_str.trim().is_empty() {
                None
            } else {
                let Ok(gs_id) = id_str.trim().parse::<i64>() else {
                    return not_found(call, ctx);
                };
                let Some(row) = rows::standard(pool, gs_id).await? else {
                    return not_found(call, ctx);
                };
                Some(Std::read(row)?)
            }
        }
    };

    // Rails builds `response` before `@context.save` and `recompute_assignments_using_account_default`.
    let body = match &gs_opt {
        None => Value::Null,
        Some(s) => {
            let mut r = Render::new(call, &mut perms, ctx).await?;
            r.scheme_json(s).await?
        }
    };

    let gs_id = gs_opt.as_ref().map(|s| s.row.id);
    let now = call.ctx.clock.now_naive();
    canvas_db::rubrics_upload_tail::update_account_grading_standard(pool, acct.id, gs_id, now)
        .await?;

    if call.ctx.app.test_mode {
        recompute_account_default_inline(pool, acct.id, gs_opt.as_ref(), now).await?;
    } else {
        use canvas_jobs::queue::{Strand, priority};
        use canvas_jobs::ruby::{
            PerformableMethod, RubyJob, RubyOptions, RubyValue,
            enqueue as enqueue_ruby_job, shard_id_from_default,
        };
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);
        let acct_gid = default_shard * 10_000_000_000_000 + acct.id;
        let arg = match gs_id {
            Some(id) => RubyValue::Int(id),
            None => RubyValue::Nil,
        };
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record(
                "Account",
                acct.id,
                "recompute_assignments_using_account_default",
            )
            .arg(arg),
        );
        let opts = RubyOptions {
            priority: priority::LOW,
            strand: Strand::One(format!("recompute_account_default/{acct_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        drop(conn);
    }

    Ok(finish(call, meta, call.json(body)))
}

async fn recompute_account_default_inline(
    pool: &canvas_db::PgPool,
    root_acct_id: i64,
    gs_opt: Option<&Std>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::{self, Value as Y};
    use canvas_db::rubrics_upload_tail as rdb;

    let (scheme, points_based, scaling_factor): (Vec<(String, f64)>, bool, f64) = match gs_opt {
        Some(s) => (
            s.data.iter().map(|(n, v)| (n.clone(), v.v)).collect(),
            s.row.points_based,
            s.row.scaling_factor,
        ),
        None => (
            DEFAULT_SCHEME.iter().map(|(n, v)| ((*n).to_string(), *v)).collect(),
            false,
            1.0,
        ),
    };

    let mut queue = vec![root_acct_id];
    let mut visited = std::collections::HashSet::new();
    while let Some(aid) = queue.pop() {
        if !visited.insert(aid) {
            continue;
        }
        let courses = rdb::courses_using_account_default_grading(pool, aid).await?;
        for cid in courses {
            let asg_ids = rdb::affected_assignment_ids_for_course(pool, cid).await?;
            if asg_ids.is_empty() {
                continue;
            }
            let subs = rdb::graded_submissions_for_assignments(pool, &asg_ids).await?;
            let mut sub_updates: Vec<(i64, String)> = Vec::new();
            for sub in &subs {
                let pp = sub.points_possible.unwrap_or(0.0);
                if pp <= 0.0 {
                    continue;
                }
                let pct = (sub.score.unwrap_or(0.0) / pp) * 100.0;
                let Some(new_grade) = rows::score_to_grade(&scheme, points_based, scaling_factor, pct) else {
                    continue;
                };
                if sub.grade.as_deref() != Some(new_grade.as_str())
                    || sub.published_grade.as_deref() != Some(new_grade.as_str())
                {
                    sub_updates.push((sub.id, new_grade));
                }
            }
            rdb::update_submission_grades_bulk(pool, &sub_updates, now).await?;

            let versions = rdb::latest_submission_versions_for_assignments(pool, &asg_ids).await?;
            for ver in &versions {
                let pp = ver.points_possible.unwrap_or(0.0);
                if pp <= 0.0 {
                    continue;
                }
                let Some(raw_yaml) = ver.yaml.as_deref() else {
                    continue;
                };
                // write-safety: yaml::decode, not conf_join's decode
                let Ok(mut doc) = yaml::decode(raw_yaml) else {
                    continue;
                };
                let Y::Hash(ref mut pairs) = doc else {
                    continue;
                };
                let get_str = |ps: &[(Y, Y)], key: &str| -> Option<String> {
                    ps.iter().find_map(|(k, v)| {
                        let km = matches!(k, Y::Str(s) | Y::Symbol(s) if s == key);
                        if !km {
                            return None;
                        }
                        match v {
                            Y::Str(s) => Some(s.clone()),
                            _ => None,
                        }
                    })
                };
                let get_f64 = |ps: &[(Y, Y)], key: &str| -> Option<f64> {
                    ps.iter().find_map(|(k, v)| {
                        let km = matches!(k, Y::Str(s) | Y::Symbol(s) if s == key);
                        if !km {
                            return None;
                        }
                        match v {
                            Y::Float(f) => Some(*f),
                            Y::Int(i) => Some(*i as f64),
                            Y::BigDecimal(s) => yaml::parse_bigdecimal(s).ok(),
                            Y::Str(s) => s.parse::<f64>().ok(),
                            _ => None,
                        }
                    })
                };
                let cur_grade = get_str(pairs, "grade");
                if cur_grade.as_deref().is_none_or(|s| s.is_empty()) {
                    continue;
                }
                let cur_pub = get_str(pairs, "published_grade");
                let sc = get_f64(pairs, "score").unwrap_or(0.0);
                let pct = (sc / pp) * 100.0;
                let Some(new_grade) = rows::score_to_grade(&scheme, points_based, scaling_factor, pct) else {
                    continue;
                };
                if cur_grade.as_deref() == Some(new_grade.as_str())
                    && cur_pub.as_deref() == Some(new_grade.as_str())
                {
                    continue;
                }
                for (k, v) in pairs.iter_mut() {
                    if matches!(k, Y::Str(s) | Y::Symbol(s) if s == "grade" || s == "published_grade") {
                        *v = Y::Str(new_grade.clone());
                    }
                }
                let updated_yaml = yaml::encode(&doc);
                rdb::update_version_yaml(pool, ver.id, &updated_yaml).await?;
            }
        }
        let subs = rdb::sub_accounts_without_grading_standard(pool, aid).await?;
        queue.extend(subs);
    }
    Ok(())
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
