//! Grading standard writes: `GradingStandardsApiController#create`,
//! `#update`, `#destroy`; `GradingStandardsController#create`, `#update`,
//! `#destroy`; `GradingSchemesJsonController#archive` and `#update`. Each
//! runs `GradingStandard`'s attribute writers, validations and save
//! callbacks as Rails orders them.

use axum::http::StatusCode;
use canvas_db::grading_config_rows::{self as rows, Standard, StandardWrite};
use serde_json::{Map, Value, json};

use super::context::{
    Context, Kind, Meta, On, Outcome, Perms, check_unknown_format_prewrite, finish, not_found,
    unauthorized, unauthorized_for, unknown_format_for,
};
use super::standards::{DEFAULT_SCHEME, Num, Render, Std, ruby_round, scheme_scope};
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
    points_based: Option<bool>,
    scaling_factor: Option<f64>,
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
            points_based: Some(false),
            scaling_factor: Some(1.0),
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
            points_based: Some(s.row.points_based),
            scaling_factor: Some(s.row.scaling_factor),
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
        let pb = self.points_based == Some(true);
        let divisor = if pb {
            let Some(sf) = self.scaling_factor else {
                return Err(Fallback::raised("TypeError", "nil can't be coerced into Float".into()));
            };
            sf
        } else {
            100.0
        };
        let mut res: Vec<(String, f64)> = Vec::new();
        for (name, value) in rows {
            let (Some(name), Some(value)) = (name, value) else { continue };
            let v = ruby_to_f(&value) / divisor;
            match res.iter_mut().find(|(n, _)| *n == name) {
                Some(slot) => slot.1 = v,
                None => res.push((name, v)),
            }
        }
        if res.len() > 1 && res.iter().any(|(_, v)| v.is_nan()) {
            return Err(Fallback::raised(
                "ArgumentError",
                if pb {
                    "comparison of BigDecimal with BigDecimal failed".into()
                } else {
                    "comparison of Float with Float failed".into()
                },
            ));
        }
        if let Some((_, v)) = res.iter().find(|(_, v)| !v.is_finite()) {
            return Err(Fallback::raised(
                "FloatDomainError",
                if v.is_nan() { "NaN" } else { "Infinity" }.into(),
            ));
        }
        // `sort_by { lower_bound }.reverse`; ties only come with duplicate
        // values, which fail validation
        res.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.set_data(res.into_iter().map(|(n, v)| (n, Num { v, int: false })).collect());
        self.data_bigdecimal = pb;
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
        if self.points_based != Some(true) && self.scaling_factor != Some(1.0) {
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
fn errors_json(call: &Call, locale: &str, errors: &[(&str, &str, &str)]) -> axum::response::Response {
    let mut by: Map<String, Value> = Map::new();
    for (attr, message, ty) in errors {
        let msg = if *ty == "blank" {
            crate::i18n::t(locale, "errors.messages.blank", message, &[])
        } else {
            crate::i18n::t_inferred(locale, message, &[])
        };
        let list = by.entry(attr.to_string()).or_insert_with(|| json!([]));
        list.as_array_mut()
            .expect("array")
            .push(json!({"attribute": attr, "message": msg, "type": ty}));
    }
    call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"errors": by})))
}

/// `String#to_f`, including Ruby's single underscore `_` between digits.
fn ruby_to_f(s: &str) -> f64 {
    let b = s.trim_start().as_bytes();
    let mut i = 0;
    let mut buf = String::with_capacity(b.len());
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        buf.push(b[i] as char);
        i += 1;
    }
    let read_digits = |i: &mut usize, buf: &mut String| -> bool {
        let mut any = false;
        let mut prev_digit = false;
        while *i < b.len() {
            if b[*i].is_ascii_digit() {
                buf.push(b[*i] as char);
                any = true;
                prev_digit = true;
                *i += 1;
            } else if b[*i] == b'_' && prev_digit && *i + 1 < b.len() && b[*i + 1].is_ascii_digit() {
                prev_digit = false;
                *i += 1;
            } else {
                break;
            }
        }
        any
    };
    let mut any = read_digits(&mut i, &mut buf);
    if i < b.len() && b[i] == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
        buf.push('.');
        i += 1;
        any |= read_digits(&mut i, &mut buf);
    }
    if !any {
        return 0.0;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        let mut exp_buf = String::from("e");
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            exp_buf.push(b[j] as char);
            j += 1;
        }
        if read_digits(&mut j, &mut exp_buf) {
            buf.push_str(&exp_buf);
        }
    }
    buf.parse::<f64>().unwrap_or(0.0)
}

/// Psych's YAML for the data rows via `canvas_core::yaml::encode`.
#[cfg(test)]
fn dump_data(data: &[(String, Num)]) -> String {
    dump_data_fmt(data, false)
}

fn dump_data_fmt(data: &[(String, Num)], bigdecimal: bool) -> String {
    use canvas_core::yaml::{self, Value as Y};
    let rows: Vec<Y> = data
        .iter()
        .map(|(name, value)| {
            let num = if bigdecimal {
                match ruby_bigdecimal(value.v) {
                    Some(bd) => Y::BigDecimal(bd),
                    None => Y::Float(value.v),
                }
            } else if value.int {
                Y::Int(value.v as i64)
            } else {
                Y::Float(value.v)
            };
            Y::Array(vec![Y::Str(name.clone()), num])
        })
        .collect();
    yaml::encode(&Y::Array(rows))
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

/// The context a standard belongs to, for `standard.grants_right?(:manage)`.
fn manage_on(s: &Standard) -> Result<On, Fallback> {
    match s.context_type.as_str() {
        "Course" => Ok(On::Course(s.context_id)),
        "Account" => Ok(On::Account(s.context_id)),
        _ => Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'grants_right?' for nil".into(),
        )),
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
async fn save(
    call: &Call,
    ctx: &Context,
    d: &mut Draft,
    validate: bool,
) -> Result<Result<Standard, axum::response::Response>, Fallback> {
    if validate {
        let errors = d.errors();
        if !errors.is_empty() {
            let locale = ctx.locale(call).await?;
            return Ok(Err(errors_json(call, &locale, &errors)));
        }
    }
    let Some(points_based) = d.points_based else {
        return Err(Fallback::raised(
            "ActiveRecord::NotNullViolation",
            "PG::NotNullViolation: ERROR: null value in column \"points_based\" of relation \"grading_standards\" violates not-null constraint".into(),
        ));
    };
    let Some(scaling_factor) = d.scaling_factor else {
        return Err(Fallback::raised(
            "ActiveRecord::NotNullViolation",
            "PG::NotNullViolation: ERROR: null value in column \"scaling_factor\" of relation \"grading_standards\" violates not-null constraint".into(),
        ));
    };
    if !scaling_factor.is_finite() || scaling_factor.abs() >= 1000.0 {
        return Err(Fallback::raised(
            "ActiveRecord::RangeError",
            format!("PG::NumericValueOutOfRange: ERROR: numeric field overflow (scaling_factor={scaling_factor})"),
        ));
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
        _ => dump_data_fmt(&d.data, d.data_bigdecimal),
    };
    let (context_type, context_id) = match &d.old {
        Some(old) => match old.context_type.as_str() {
            "Course" => ("Course", old.context_id),
            "Account" => ("Account", old.context_id),
            _ => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'grants_right?' for nil".into(),
                ));
            }
        },
        None => (ctx.type_name(), ctx.id()),
    };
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
        points_based,
        scaling_factor,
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

fn param_to_ruby_s(v: &Param) -> String {
    match v {
        Param::Str(s) => s.clone(),
        Param::Num(n) => n.clone(),
        Param::Bool(b) => b.to_string(),
        Param::Null => String::new(),
        Param::List(items) => {
            let parts: Vec<String> = items.iter().map(param_to_ruby_s).collect();
            format!("[{}]", parts.join(", "))
        }
        Param::Hash(h) => {
            let parts: Vec<String> = h.iter().map(|(k, v)| format!("\"{k}\" => {}", param_to_ruby_s(v))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn ar_string(v: &Param) -> Option<String> {
    match v {
        Param::Null => None,
        Param::Str(s) => Some(s.clone()),
        Param::Num(n) => Some(n.clone()),
        Param::Bool(b) => Some(if *b { "t" } else { "f" }.to_string()),
        other => Some(param_to_ruby_s(other)),
    }
}

/// `standard_data=`'s rows: each `name` and `value`.
/// `allow_list` is true for API `grading_scheme_entry` (array) and false for `standard_data=` (expects hash or nil).
fn data_rows(v: &Param, allow_list: bool) -> Result<Vec<(Option<String>, Option<String>)>, Fallback> {
    let rows: Vec<&Param> = match v {
        Param::Null => return Ok(vec![]),
        Param::List(items) if allow_list => items.iter().collect(),
        Param::Hash(h) => h.iter().map(|(_, r)| r).collect(),
        other => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'each_value' for {}", crate::api::raised::receiver(other)),
            ));
        }
    };
    rows.into_iter()
        .map(|row| {
            let Param::Hash(_) = row else {
                let (class, msg) = match row {
                    Param::Str(_) | Param::Num(_) | Param::List(_) => {
                        ("TypeError", "no implicit conversion of Symbol into Integer".to_string())
                    }
                    other => (
                        "NoMethodError",
                        format!("undefined method '[]' for {}", crate::api::raised::receiver(other)),
                    ),
                };
                return Err(Fallback::raised(class, msg));
            };
            let name = match row.get("name") {
                None | Some(Param::Null) | Some(Param::Bool(false)) => None,
                Some(Param::Str(n)) => Some(n.clone()),
                Some(Param::Num(n)) => Some(n.clone()),
                Some(other) => Some(param_to_ruby_s(other)),
            };
            let value = match row.get("value") {
                None | Some(Param::Null) | Some(Param::Bool(false)) => None,
                Some(Param::Str(v) | Param::Num(v)) => Some(v.clone()),
                Some(other) => {
                    if name.is_some() {
                        return Err(Fallback::raised(
                            "NoMethodError",
                            format!("undefined method 'to_f' for {}", crate::api::raised::receiver(other)),
                        ));
                    }
                    None
                }
            };
            Ok((name, value))
        })
        .collect()
}

/// `data=` from a JSON `[[name, lower_bound], ...]` or `{ name => lower_bound }`.
fn data_pairs(v: &Param) -> Result<Vec<(String, Num)>, Fallback> {
    match v {
        Param::Null => Ok(vec![]),
        Param::List(rows) => rows
            .iter()
            .map(|row| match row {
                Param::List(pair) => {
                    let name = match pair.first() {
                        Some(Param::Str(s)) => s.clone(),
                        Some(other) => param_to_ruby_s(other),
                        None => String::new(),
                    };
                    match pair.get(1) {
                        Some(Param::Num(n)) => Ok((name, json_num(n))),
                        None | Some(Param::Null) => Err(Fallback::raised(
                            "NoMethodError",
                            "undefined method 'round' for nil".into(),
                        )),
                        Some(other) => Err(Fallback::raised(
                            "NoMethodError",
                            format!("undefined method 'round' for {}", crate::api::raised::receiver(other)),
                        )),
                    }
                }
                _ => Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'round' for nil".into(),
                )),
            })
            .collect(),
        Param::Hash(h) => h
            .iter()
            .map(|(k, v)| match v {
                Param::Num(n) => Ok((k.clone(), json_num(n))),
                Param::Null => Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'round' for nil".into(),
                )),
                other => Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'round' for {}", crate::api::raised::receiver(other)),
                )),
            })
            .collect(),
        other => {
            if other.blank() {
                Ok(vec![])
            } else {
                Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'any?' for {}", crate::api::raised::receiver(other)),
                ))
            }
        }
    }
}

/// A JSON number as Ruby parses it: an Integer, or a Float.
fn json_num(text: &str) -> Num {
    match text.parse::<i64>() {
        Ok(i) => Num { v: i as f64, int: true },
        Err(_) => Num { v: text.parse().unwrap_or(0.0), int: false },
    }
}

/// ActiveRecord's boolean cast of a param value.
fn cast_bool_param(v: Option<&Param>) -> Option<bool> {
    match v {
        None | Some(Param::Null) => None,
        Some(Param::Bool(b)) => Some(*b),
        Some(Param::Num(n)) => Some(n != "0"),
        Some(Param::Str(s)) if s.is_empty() => None,
        Some(Param::Str(s)) => match s.as_str() {
            "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF" => Some(false),
            _ => Some(true),
        },
        Some(Param::List(_)) | Some(Param::Hash(_)) => Some(true),
    }
}

/// ActiveRecord's `decimal(5,2)` cast of a form/JSON value.
fn cast_scale_str(v: &str) -> Option<f64> {
    if v.trim().is_empty() {
        return None;
    }
    let n = ruby_to_f(v);
    Some((n * 100.0).round() / 100.0)
}

fn cast_scale_param(v: Option<&Param>) -> Option<f64> {
    match v {
        None | Some(Param::Null) => None,
        Some(Param::Num(n)) | Some(Param::Str(n)) => cast_scale_str(n),
        Some(Param::Bool(_)) | Some(Param::List(_)) | Some(Param::Hash(_)) => Some(0.0),
    }
}

/// `build_grading_scheme(params)`: title, points_based, scaling_factor,
/// then `standard_data` from `grading_scheme_entry[]`.
fn build_grading_scheme(call: &Call, d: &mut Draft) -> Result<(), Fallback> {
    if let Some(t) = call.params.get("title") {
        d.title = Some(t.to_string());
    }
    if let Some(p) = call.params.value("points_based") {
        d.points_based = cast_bool_param(Some(p));
    }
    if let Some(s) = call.params.value("scaling_factor") {
        d.scaling_factor = cast_scale_param(Some(s));
    }
    let rows = match call.params.value("grading_scheme_entry") {
        Some(entries @ Param::List(_)) => data_rows(entries, true)?,
        Some(Param::Hash(h)) => {
            // `Array` / `Hash#each_with_index`: passes `[k, v]` pair (not a hash) to `standard_data=`
            if h.is_empty() {
                vec![]
            } else {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into Integer".into(),
                ));
            }
        }
        None | Some(Param::Null) => vec![],
        Some(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'each_with_index' for {}", crate::api::raised::receiver(other)),
            ));
        }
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
    let row = match save(call, ctx, &mut d, true).await? {
        Ok(row) => row,
        Err(res) => return Ok(res),
    };
    let r = Render::new(call, &mut perms, ctx).await?;
    Ok(call.json(r.api_json(&Std::read(row).map_err(Fallback::after_write)?)))
}

/// The standard `params[:grading_standard_id]` names in `@context.grading_standards`.
async fn context_standard(call: &Call, ctx: &Context, raw: &str) -> Result<Option<Std>, Fallback> {
    let all = rows::context_standards(call.ctx.app.db.default_pool(), ctx.type_name(), ctx.id()).await?;
    super::standards::find_by_param(call, all, crate::api::format::api_id(raw)?)?
        .map(|(s, _)| Std::read(s))
        .transpose()
}

/// `GradingStandardsApiController#update`
pub async fn api_update(call: &Call, ctx: &Context, raw: &str) -> Outcome {
    let Some(s) = context_standard(call, ctx, raw).await? else {
        return not_found(call, ctx);
    };
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(manage_on(&s.row)?, "manage_grading_schemes").await? {
        return Ok(unauthorized(call));
    }
    let r = Render::new(call, &mut perms, ctx).await?;
    let scheme_keys = ["grading_scheme_entry", "points_based", "scaling_factor"].iter().any(|k| call.params.has(k));
    let assessed = r.assessed(&s.row).await?;
    let mut d = Draft::from(s);
    if assessed && scheme_keys {
        let locale = ctx.locale(call).await?;
        let msg = crate::i18n::t_inferred(
            &locale,
            "Cannot modify grading scheme data, points_based setting, or scaling_factor for a grading standard that has been used for grading. Only the title can be updated.",
            &[],
        );
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({"errors": {"base": [msg]}}))));
    }
    if scheme_keys {
        build_grading_scheme(call, &mut d)?;
    } else if let Some(t) = call.params.get("title") {
        d.title = Some(t.to_string());
    }
    let row = match save(call, ctx, &mut d, true).await? {
        Ok(row) => row,
        Err(res) => return Ok(res),
    };
    Ok(call.json(r.api_json(&Std::read(row).map_err(Fallback::after_write)?)))
}

/// `GradingStandard#destroy`: nullify the accounts using it, refuse a used
/// scheme, then save it as deleted. `Ok(None)` when it saved.
async fn destroy(call: &Call, ctx: &Context, r: &Render<'_, '_>, d: &mut Draft) -> Result<Option<axum::response::Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let old_id = d.old.as_ref().expect("persisted").id;
    let used = r.archived_flag && rows::graded_assignment(pool, old_id).await?;
    let had_accounts = rows::default_for_an_account(pool, old_id).await?;
    if used && !had_accounts {
        return Err(Fallback::raised("UncaughtThrowError", "uncaught throw :error".into()));
    }
    if had_accounts {
        rows::nullify_account_defaults(pool, old_id).await?;
    }
    if used {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "UncaughtThrowError",
            message: "uncaught throw :error".into(),
        }));
    }
    d.workflow_state = "deleted".into();
    match save(call, ctx, d, true).await.map_err(Fallback::after_write)? {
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
    if !perms.grants(manage_on(&s.row)?, "manage_grading_schemes").await? {
        return Ok(unauthorized(call));
    }
    let r = Render::new(call, &mut perms, ctx).await?;
    let mut d = Draft::from(s);
    if let Some(res) = destroy(call, ctx, &r, &mut d).await? {
        return Ok(res);
    }
    let row = rows::standard(call.ctx.app.db.default_pool(), d.old.as_ref().expect("persisted").id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    Ok(call.json(r.api_json(&Std::read(row).map_err(Fallback::after_write)?)))
}

/// `grading_standard_params`: `params[:grading_standard].permit(:title,
/// standard_data:, data:)`, applied to the draft.
fn controller_params(call: &Call, d: &mut Draft) -> Result<(), Fallback> {
    let Some(g) = call.params.value("grading_standard") else { return Ok(()) };
    if matches!(g, Param::Null | Param::Bool(false)) {
        return Ok(());
    }
    let Param::Hash(attrs) = g else {
        return Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'permit' for {}", crate::api::raised::receiver(g)),
        ));
    };
    // `permit` keeps the request's key order, and assignment follows it
    for (k, v) in attrs {
        match (k.as_str(), v) {
            ("title", Param::Str(t)) => d.title = Some(t.clone()),
            ("title", Param::Num(n)) => d.title = Some(n.clone()),
            ("title", Param::Bool(b)) => d.title = Some(if *b { "t" } else { "f" }.to_string()),
            ("title", Param::Null) => d.title = None,
            ("title", Param::List(_) | Param::Hash(_)) => {}
            ("data", v) => d.set_data(data_pairs(v)?),
            ("standard_data", v) => d.set_standard_data(data_rows(v, false)?)?,
            _ => {}
        }
    }
    Ok(())
}

/// The standard `params[:id]` names in `GradingStandard.for(@context)`.
async fn scoped_standard(r: &Render<'_, '_>, call: &Call, raw: &str) -> Result<Option<(Std, bool)>, Fallback> {
    let scope = r.scope_for_context(false, true).await?;
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    match super::standards::find_by_param(call, all, raw)? {
        Some((s, ext)) => Ok(Some((Std::read(s)?, ext))),
        None => Ok(None),
    }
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
    const TAB: Option<&'static str> = Some("grading_standards");
    if let ControllerWrite::Create = action {
        if !perms.grants(on_context(ctx), "manage_grading_schemes").await? {
            return unauthorized_for(call, meta, ctx, TAB);
        }
        check_unknown_format_prewrite(call, meta, ctx).await?;
        let mut d = Draft::new();
        controller_params(call, &mut d)?;
        if d.data.is_empty() {
            d.set_data(DEFAULT_SCHEME.iter().map(|(n, v)| (n.to_string(), Num { v: *v, int: false })).collect());
        }
        d.user_id = user;
        let row = match save(call, ctx, &mut d, true).await? {
            Ok(row) => row,
            Err(res) => {
                if !meta.wants_json {
                    // write-safety: validation failed before any write; check_unknown_format_prewrite verified 406 renders in Rust
                    return Err(unknown_format_for(ctx, TAB));
                }
                return Ok(finish(call, meta, res));
            }
        };
        if !meta.wants_json {
            // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
            return Err(unknown_format_for(ctx, TAB));
        }
        let mut r = Render::new(call, &mut perms, ctx).await?;
        let body = r.controller_json(&Std::read(row).map_err(Fallback::after_write)?, &[]).await.map_err(Fallback::after_write)?;
        return Ok(finish(call, meta, call.json(body)));
    }
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let Some((s, non_json_ext)) = scoped_standard(&r, call, raw.unwrap_or_default()).await? else {
        return super::context::not_found_in_tab(call, ctx, TAB);
    };
    if !r.manage(&s.row).await? {
        return unauthorized_for(call, meta, ctx, TAB);
    }
    check_unknown_format_prewrite(call, meta, ctx).await?;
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
            if let Err(res) = save(call, ctx, &mut d, true).await? {
                if !meta.wants_json || non_json_ext {
                    // write-safety: validation failed before any write; check_unknown_format_prewrite verified 406 renders in Rust
                    return Err(unknown_format_for(ctx, TAB));
                }
                return Ok(finish(call, meta, res));
            }
        }
        ControllerWrite::Destroy => {
            leading.extend(["workflow_state", "data"]);
            if let Some(res) = destroy(call, ctx, &r, &mut d).await.map_err(Fallback::after_write)? {
                if !meta.wants_json || non_json_ext {
                    // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
                    return Err(unknown_format_for(ctx, TAB));
                }
                return Ok(finish(call, meta, res));
            }
        }
        ControllerWrite::Create => unreachable!("handled above"),
    }
    if !meta.wants_json || non_json_ext {
        // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
        return Err(unknown_format_for(ctx, TAB));
    }
    leading.extend(["usage_count", "context_code"]);
    let row = rows::standard(call.ctx.app.db.default_pool(), id).await?.ok_or(Fallback::AFTER_WRITE)?;
    let body = r.controller_json(&Std::read(row).map_err(Fallback::after_write)?, &leading).await.map_err(Fallback::after_write)?;
    Ok(finish(call, meta, call.json(body)))
}

/// `GradingSchemesJsonController#archive`
pub async fn archive(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let include_archived = call.params.get("include_archived") == Some("true");
    let Some(scope) = scheme_scope(&r, call, ctx, include_archived, true).await? else {
        return not_found(call, ctx);
    };
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some((row, non_json_ext)) = super::standards::find_by_param(call, all, raw)? else {
        return not_found(call, ctx);
    };
    let s = Std::read(row)?;
    if !r.manage(&s.row).await? {
        return unauthorized_for(call, meta, ctx, None);
    }
    check_unknown_format_prewrite(call, meta, ctx).await?;
    if s.row.workflow_state != "active" {
        if !meta.wants_json || non_json_ext {
            return Err(unknown_format_for(ctx, None));
        }
        let msg = format!("There is no event archive! defined for the {} state", s.row.workflow_state);
        return Ok(finish(
            call,
            meta,
            call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "workflow_state": [{ "attribute": "workflow_state", "message": msg, "type": msg }] } }),
            )),
        ));
    }
    let mut d = Draft::from(s);
    // `update_attribute`: callbacks, no validations
    d.workflow_state = "archived".into();
    let row = save_unvalidated(call, ctx, &mut d).await?;
    if !meta.wants_json || non_json_ext {
        // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
        return Err(unknown_format_for(ctx, None));
    }
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await.map_err(Fallback::after_write)?;
    Ok(finish(call, meta, call.json(body)))
}

async fn save_unvalidated(call: &Call, ctx: &Context, d: &mut Draft) -> Result<Standard, Fallback> {
    match save(call, ctx, d, false).await? {
        Ok(row) => Ok(row),
        Err(_) => unreachable!("validate=false"),
    }
}

/// `GradingSchemesJsonController#update`, with its JSON body.
pub async fn scheme_update(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let p = &call.params;
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let include_archived = matches!(p.value("include_archived"), Some(Param::Str(s)) if s == "true");
    let Some(scope) = scheme_scope(&r, call, ctx, include_archived, false).await? else {
        return not_found(call, ctx);
    };
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some((row, non_json_ext)) = super::standards::find_by_param(call, all, raw)? else {
        return not_found(call, ctx);
    };
    let s = Std::read(row)?;
    if !r.manage(&s.row).await? {
        return unauthorized_for(call, meta, ctx, None);
    }
    check_unknown_format_prewrite(call, meta, ctx).await?;
    let mut d = Draft::from(s);
    d.user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    scheme_payload(p, &mut d)?;
    let row = match save(call, ctx, &mut d, true).await? {
        Ok(row) => row,
        Err(res) => {
            if !meta.wants_json || non_json_ext {
                // write-safety: validation failed before any write; check_unknown_format_prewrite verified 406 renders in Rust
                return Err(unknown_format_for(ctx, None));
            }
            return Ok(finish(call, meta, res));
        }
    };
    if !meta.wants_json || non_json_ext {
        // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
        return Err(unknown_format_for(ctx, None));
    }
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await.map_err(Fallback::after_write)?;
    Ok(finish(call, meta, call.json(body)))
}

/// `grading_scheme_payload`, assigned to the draft.
fn scheme_payload(p: &crate::api::Params, d: &mut Draft) -> Result<(), Fallback> {
    // `grading_scheme_payload`: every key assigned, missing ones as nil
    d.title = p.value("title").and_then(ar_string);
    d.points_based = cast_bool_param(p.value("points_based"));
    d.scaling_factor = cast_scale_param(p.value("scaling_factor"));
    // `to_grading_standard_data`: a hash, so a repeated name keeps its first place
    let rows_in = match p.value("data") {
        Some(Param::List(rows)) => rows,
        None | Some(Param::Null) => {
            return Err(Fallback::raised("NoMethodError", "undefined method 'map' for nil".into()));
        }
        Some(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'map' for {}", crate::api::raised::receiver(other)),
            ));
        }
    };
    let mut data: Vec<(String, Num)> = Vec::new();
    for row in rows_in {
        let Param::Hash(_) = row else {
            let (class, msg) = match row {
                Param::Str(_) | Param::Num(_) | Param::List(_) => {
                    ("TypeError", "no implicit conversion of String into Integer".to_string())
                }
                other => (
                    "NoMethodError",
                    format!("undefined method '[]' for {}", crate::api::raised::receiver(other)),
                ),
            };
            return Err(Fallback::raised(class, msg));
        };
        let name = match row.get("name") {
            Some(Param::Str(s)) => s.clone(),
            Some(other) => param_to_ruby_s(other),
            None => String::new(),
        };
        let v = match row.get("value") {
            Some(Param::Num(n)) => json_num(n),
            None | Some(Param::Null) => {
                return Err(Fallback::raised("NoMethodError", "undefined method 'round' for nil".into()));
            }
            Some(other) => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'round' for {}", crate::api::raised::receiver(other)),
                ));
            }
        };
        match data.iter_mut().find(|(k, _)| *k == name) {
            Some(slot) => slot.1 = v,
            None => data.push((name, v)),
        }
    }
    d.set_data(data);
    Ok(())
}

/// `GradingSchemesJsonController#create`
pub async fn scheme_create(call: &Call, meta: &Meta, ctx: &Context) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(on_context(ctx), "manage_grading_schemes").await? {
        return unauthorized_for(call, meta, ctx, None);
    }
    check_unknown_format_prewrite(call, meta, ctx).await?;
    let mut d = Draft::new();
    scheme_payload(&call.params, &mut d)?;
    let row = match save(call, ctx, &mut d, true).await? {
        Ok(row) => row,
        Err(res) => {
            if !meta.wants_json {
                // write-safety: validation failed before any write; check_unknown_format_prewrite verified 406 renders in Rust
                return Err(unknown_format_for(ctx, None));
            }
            return Ok(finish(call, meta, res));
        }
    };
    if !meta.wants_json {
        // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
        return Err(unknown_format_for(ctx, None));
    }
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await.map_err(Fallback::after_write)?;
    Ok(finish(call, meta, call.json(body)))
}

/// `GradingSchemesJsonController#destroy`
pub async fn scheme_destroy(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let include_archived = call.params.get("include_archived") == Some("true");
    let Some(scope) = scheme_scope(&r, call, ctx, include_archived, true).await? else {
        return not_found(call, ctx);
    };
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some((row, non_json_ext)) = super::standards::find_by_param(call, all, raw)? else {
        return not_found(call, ctx);
    };
    let s = Std::read(row)?;
    if !r.manage(&s.row).await? {
        return unauthorized_for(call, meta, ctx, None);
    }
    check_unknown_format_prewrite(call, meta, ctx).await?;
    let mut d = Draft::from(s);
    if let Some(res) = destroy(call, ctx, &r, &mut d).await? {
        if !meta.wants_json || non_json_ext {
            // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
            return Err(unknown_format_for(ctx, None));
        }
        return Ok(finish(call, meta, res));
    }
    if !meta.wants_json || non_json_ext {
        // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
        return Err(unknown_format_for(ctx, None));
    }
    Ok(finish(call, meta, call.json(json!({}))))
}

/// `GradingSchemesJsonController#unarchive`: `GradingStandard.archived.for_context(@context).find`.
pub async fn unarchive(call: &Call, meta: &Meta, ctx: &Context, raw: &str) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    let scope = rows::Scope::Codes(rows::States::Archived, ctx.context_codes());
    let all = rows::standards(call.ctx.app.db.default_pool(), &scope).await?;
    let Some((row, non_json_ext)) = super::standards::find_by_param(call, all, raw)? else {
        return not_found(call, ctx);
    };
    let s = Std::read(row)?;
    if !r.manage(&s.row).await? {
        return unauthorized_for(call, meta, ctx, None);
    }
    check_unknown_format_prewrite(call, meta, ctx).await?;
    let mut d = Draft::from(s);
    d.workflow_state = "active".into();
    let row = save_unvalidated(call, ctx, &mut d).await?;
    if !meta.wants_json || non_json_ext {
        // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
        return Err(unknown_format_for(ctx, None));
    }
    let body = r.scheme_json(&Std::read(row).map_err(Fallback::after_write)?).await.map_err(Fallback::after_write)?;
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
        return unauthorized_for(call, meta, ctx, None);
    }
    check_unknown_format_prewrite(call, meta, ctx).await?;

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

    if !meta.wants_json {
        // write-safety: check_unknown_format_prewrite verified 406 renders in Rust
        return Err(unknown_format_for(ctx, None));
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
        assert_eq!(ruby_to_f("90"), 90.0);
        assert_eq!(ruby_to_f(" 50.5%"), 50.5);
        assert_eq!(ruby_to_f("abc"), 0.0);
        assert_eq!(ruby_to_f("1e2x"), 100.0);
        assert_eq!(ruby_to_f("1_00"), 100.0);
        assert_eq!(ruby_to_f("1__0"), 1.0);
        let d = vec![("A".to_string(), Num { v: 0.9, int: false }), ("F".to_string(), Num { v: 0.0, int: true })];
        assert_eq!(dump_data(&d), "---\n- - A\n  - 0.9\n- - F\n  - 0\n");
        assert_eq!(dump_data(&[("yes".into(), Num { v: 0.0, int: false })]), "---\n- - 'yes'\n  - 0.0\n");
        assert_eq!(dump_data(&[("Y".into(), Num { v: 0.0, int: false })]), "---\n- - \"Y\"\n  - 0.0\n");
        assert_eq!(dump_data(&[("1.5".into(), Num { v: 0.0, int: false })]), "---\n- - '1.5'\n  - 0.0\n");
    }
}
