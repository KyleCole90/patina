//! `AuthenticationProvider#apply_federated_attributes` and `#provision_user`
//! for the logins that federate (OIDC, CAS): the provider's attributes
//! copied onto the login and its user, and a JIT-provisioned user.
//!
//! Rails runs these inside the login's error handling, so what Ruby
//! raises comes back as a [`RubyError`] for the caller to report.

use axum::http::request::Parts;
use canvas_db::auth_federated_rows::{self as fdb, FedUser};
use canvas_db::auth_rows::{AuthProviderRow, AuthPseudonymRow};
use serde_json::{Map, Value};

use crate::Ctx;
use crate::after_write::RubyError;
use crate::api::Fallback;

/// One `federated_attributes` entry.
pub(super) struct Attr {
    pub canvas: String,
    /// `config["attribute"]`
    pub provider: Option<Value>,
    pub provisioning_only: bool,
    pub autoconfirm: bool,
}

/// `config[key]` as Ruby reads it: a hash's value, or a String's substring.
fn dig(cfg: &Value, key: &str) -> Option<Value> {
    match cfg {
        Value::Object(o) => o.get(key).filter(|v| !v.is_null()).cloned(),
        Value::String(s) => s.contains(key).then(|| Value::String(key.into())),
        _ => None,
    }
}

fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null | Value::Bool(false)))
}

/// `federated_attributes.each { |(name, config)| config["attribute"] }`.
pub(super) fn attributes(settings: &Value) -> Result<Vec<Attr>, RubyError> {
    match settings.get("federated_attributes") {
        None | Some(Value::Null | Value::Bool(false)) => Ok(Vec::new()),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, d)| match d {
                Value::Object(_) | Value::String(_) => Ok(Attr {
                    canvas: k.clone(),
                    provider: dig(d, "attribute"),
                    provisioning_only: truthy(dig(d, "provisioning_only").as_ref()),
                    autoconfirm: truthy(dig(d, "autoconfirm").as_ref()),
                }),
                Value::Null => Err(RubyError { class: "NoMethodError", message: "undefined method '[]' for nil".into() }),
                Value::Bool(b) => Err(RubyError { class: "NoMethodError", message: format!("undefined method '[]' for {b}") }),
                _ => Err(RubyError { class: "TypeError", message: "no implicit conversion of String into Integer".into() }),
            })
            .collect(),
        Some(v) => Err(RubyError {
            class: "NoMethodError",
            message: format!("undefined method 'each' for an instance of {}", ruby_class(v)),
        }),
    }
}

fn ruby_class(v: &Value) -> &'static str {
    match v {
        Value::Null => "NilClass",
        Value::Bool(true) => "TrueClass",
        Value::Bool(false) => "FalseClass",
        Value::Number(n) if n.is_f64() => "Float",
        Value::Number(_) => "Integer",
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(_) => "Hash",
    }
}

/// `"#{v}"`
fn ruby_to_s(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => inspect(other),
    }
}

/// `v.inspect` (Ruby 3.4).
fn inspect(v: &Value) -> String {
    match v {
        Value::Null => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e16 => format!("{f:.1}"),
            _ => n.to_string(),
        },
        Value::String(s) => format!("{:?}", s),
        Value::Array(a) => format!("[{}]", a.iter().map(inspect).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => {
            if o.is_empty() {
                return "{}".into();
            }
            format!("{{{}}}", o.iter().map(|(k, v)| format!("{k:?} => {}", inspect(v))).collect::<Vec<_>>().join(", "))
        }
    }
}

/// A value assigned to a string column (`ActiveModel::Type::String`).
fn ar_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Bool(true) => Some("t".into()),
        Value::Bool(false) => Some("f".into()),
        other => Some(ruby_to_s(other)),
    }
}

/// `v.present?`
fn present(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.chars().all(char::is_whitespace),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => true,
    }
}

/// `v.empty?`, or what Ruby raises for a value without it.
fn empty(v: &Value) -> Result<bool, RubyError> {
    match v {
        Value::String(s) => Ok(s.is_empty()),
        Value::Array(a) => Ok(a.is_empty()),
        Value::Object(o) => Ok(o.is_empty()),
        other => Err(no_method("empty?", other)),
    }
}

fn no_method(method: &str, v: &Value) -> RubyError {
    let target = match v {
        Value::Null => "nil".to_string(),
        Value::Bool(b) => b.to_string(),
        other => format!("an instance of {}", ruby_class(other)),
    };
    RubyError { class: "NoMethodError", message: format!("undefined method '{method}' for {target}") }
}

/// `Array.wrap(value).uniq`
fn wrap_uniq(v: &Value) -> Vec<&Value> {
    let all: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        other => vec![other],
    };
    let mut out: Vec<&Value> = Vec::new();
    for x in all {
        if !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

/// `translate_provider_attributes`, minus what this purpose skips.
fn canvas_attributes(attrs: &[Attr], provider: &Map<String, Value>, provisioning: bool) -> Vec<(String, Value)> {
    attrs
        .iter()
        .filter(|a| provisioning || !a.provisioning_only)
        .filter_map(|a| match &a.provider {
            Some(Value::String(name)) => provider.get(name).map(|v| (a.canvas.clone(), v.clone())),
            _ => None,
        })
        .collect()
}

/// What `apply_federated_attributes` does to the database, in Rails' order,
/// once the user and login exist.
enum Op {
    AddRole(i64),
    DeleteAccountUser(i64),
    ActivateRole(i64),
    /// a new channel; `true` when it saves active (autoconfirm)
    NewEmail(String, bool),
    ActivateEmail(i64),
}

/// The login and user as the attributes leave them.
struct Target<'a> {
    account_id: i64,
    unique_id: &'a str,
    user_id: Option<i64>,
    before: FedUser,
    user: FedUser,
    /// `User.new(default_name:)`
    default_name: Option<&'a str>,
    sis_user_id: Option<String>,
    integration_id: Option<String>,
    /// an account user's save marked `preferences` (read as `{}`) changed
    preferences_read: bool,
    ops: Vec<Op>,
}

impl Target<'_> {
    /// A save of a new user in the middle (an account user's or a channel's
    /// save saves it first): `infer_defaults` names it.
    fn saved_new_user(&mut self) {
        if self.user_id.is_none() && self.default_name.is_some() {
            infer_defaults(&mut self.user, &self.before, self.default_name, true);
            self.before = self.user.clone();
            self.default_name = None;
        }
    }
}

/// `User#infer_defaults` (before_save), with the sortable-name reader's
/// fill-in for a new user.
fn infer_defaults(u: &mut FedUser, was: &FedUser, default_name: Option<&str>, new: bool) {
    if u.name.as_deref() == Some("User") {
        u.name = None;
    }
    if u.name.is_none() {
        u.name = Some(u.short_name.clone().or(default_name.map(str::to_string)).unwrap_or_else(|| "User".into()));
    }
    if u.short_name.as_deref() == Some("") {
        u.short_name = None;
    }
    if u.sortable_name.as_deref() == Some("") {
        u.sortable_name = None;
    }
    use canvas_serializers::user::{last_name_first, name_parts};
    if new {
        if u.sortable_name.is_none() {
            u.sortable_name = Some(last_name_first(u.name.as_deref(), None, false));
        }
        return;
    }
    if u.sortable_name == was.sortable_name && u.name != was.name {
        let (g, s, x) = name_parts(u.sortable_name.as_deref(), true);
        let joined = [g, s, x].into_iter().flatten().collect::<Vec<_>>().join(" ");
        if Some(joined) == was.name {
            u.sortable_name = None;
        }
    }
    if u.sortable_name.is_none() {
        u.sortable_name = Some(last_name_first(u.name.as_deref(), was.sortable_name.as_deref(), true));
    }
}

/// `StickySisFields`: the changed sticky columns join the stuck ones, sorted.
fn stick(u: &mut FedUser, was: &FedUser) {
    let mut stuck: Vec<String> =
        was.stuck_sis_fields.as_deref().unwrap_or("").split(',').filter(|f| !f.is_empty()).map(str::to_string).collect();
    for (field, changed) in
        [("name", u.name != was.name), ("short_name", u.short_name != was.short_name), ("sortable_name", u.sortable_name != was.sortable_name)]
    {
        if changed && !stuck.iter().any(|s| s == field) {
            stuck.push(field.into());
        }
    }
    stuck.sort();
    u.stuck_sis_fields = (!stuck.is_empty()).then(|| stuck.join(","));
}

/// `locale` federation: the first of the values (`_` as `-`, losing
/// subtags until one matches) that names an available locale.
fn federated_locale(values: &[&Value]) -> Result<Option<&'static str>, RubyError> {
    let available: Vec<&'static str> = crate::api::locale::with_aliases().filter(|(a, b)| a == b).map(|(a, _)| a).collect();
    let find = |l: &str| available.iter().position(|a| a.eq_ignore_ascii_case(l));
    for v in values {
        let Value::String(raw) = v else { return Err(no_method("tr", v)) };
        let mut locale = raw.replace('_', "-");
        while locale.contains('-') {
            if find(&locale).is_some() {
                break;
            }
            // `sub(/(?:x-)?-[^-]*$/, "")`
            let pos = locale.rfind('-').expect("contains -");
            let start = if locale[..pos].ends_with("x-") { pos - 2 } else { pos };
            locale.truncate(start);
        }
        if let Some(i) = find(&locale) {
            return Ok(Some(available[i]));
        }
    }
    Ok(None)
}

/// The attribute loop of `apply_federated_attributes`, on the in-memory
/// user and login; database work is queued as [`Op`]s.
async fn assign(
    ctx: &Ctx,
    t: &mut Target<'_>,
    attrs: &[Attr],
    canvas: Vec<(String, Value)>,
    autoconfirm_supported: bool,
) -> Result<Result<(), RubyError>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let mut canvas = canvas;
    let given = canvas.iter().position(|(k, _)| k == "given_name").map(|i| canvas.remove(i).1);
    let surname = canvas.iter().position(|(k, _)| k == "surname").map(|i| canvas.remove(i).1);
    if truthy(given.as_ref()) || truthy(surname.as_ref()) {
        let g = given.as_ref().map(ruby_to_s).unwrap_or_default();
        let s = surname.as_ref().map(ruby_to_s).unwrap_or_default();
        t.user.name = Some(format!("{g} {s}"));
        let both = given.as_ref().is_some_and(present) && surname.as_ref().is_some_and(present);
        t.user.sortable_name = Some(if both { format!("{s}, {g}") } else { format!("{g}{s}") });
    }
    for (attribute, value) in canvas {
        if !truthy(Some(&value)) {
            continue;
        }
        match attribute.as_str() {
            "admin_roles" => {
                let names: Vec<String> = match &value {
                    Value::String(s) => {
                        let mut parts: Vec<String> = s.split(',').map(|p| p.trim().to_string()).collect();
                        while parts.last().is_some_and(String::is_empty) && s.ends_with(',') {
                            parts.pop();
                        }
                        parts
                    }
                    Value::Array(a) => a
                        .iter()
                        .filter_map(|v| match v {
                            Value::String(s) => Some(s.clone()),
                            Value::Number(n) => Some(n.to_string()),
                            _ => None,
                        })
                        .collect(),
                    other => return Ok(Err(no_method("filter_map", other))),
                };
                let mut roles = Vec::new();
                for name in names {
                    if let Some((id, base)) = fdb::role_by_name(pool, t.account_id, &[t.account_id], &name).await? {
                        if matches!(base.as_str(), "AccountAdmin" | "AccountMembership") {
                            roles.push(id);
                        }
                    }
                }
                let existing = match t.user_id {
                    Some(u) => fdb::account_users(pool, t.account_id, u).await?,
                    None => Vec::new(),
                };
                let mut added = false;
                for role in roles.iter().filter(|r| !existing.iter().any(|(_, er, _)| er == *r)) {
                    t.ops.push(Op::AddRole(*role));
                    added = true;
                }
                for (id, role, state) in &existing {
                    if state == "active" && !roles.contains(role) {
                        t.ops.push(Op::DeleteAccountUser(*id));
                    } else if state == "deleted" && roles.contains(role) {
                        t.ops.push(Op::ActivateRole(*role));
                    }
                }
                if added {
                    t.saved_new_user();
                    t.preferences_read = true;
                }
            }
            "sis_user_id" | "integration_id" => {
                match empty(&value) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(e) => return Ok(Err(e)),
                }
                let v = ruby_to_s(&value);
                if fdb::login_id_taken(pool, t.account_id, &attribute, &v).await? {
                    continue;
                }
                if attribute == "sis_user_id" {
                    t.sis_user_id = Some(v);
                } else {
                    t.integration_id = Some(v);
                }
            }
            "display_name" => {
                t.user.short_name = ar_string(&value);
                if t.user.name.as_deref() == Some(t.unique_id) {
                    t.user.name = t.user.short_name.clone();
                }
            }
            "email" => {
                match empty(&value) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(e) => return Ok(Err(e)),
                }
                let autoconfirm =
                    autoconfirm_supported && attrs.iter().any(|a| a.canvas == "email" && a.autoconfirm);
                for email in wrap_uniq(&value) {
                    let Value::String(email) = email else { continue };
                    let existing = match t.user_id {
                        Some(u) => fdb::email_channel(pool, u, email).await?,
                        None => None,
                    };
                    match existing {
                        Some((id, state)) if autoconfirm && state != "active" => t.ops.push(Op::ActivateEmail(id)),
                        Some(_) => {}
                        None => {
                            if !crate::routes::users::email_address_valid(email)
                                || t.ops.iter().any(|o| matches!(o, Op::NewEmail(p, _) if p.eq_ignore_ascii_case(email)))
                            {
                                continue;
                            }
                            t.saved_new_user();
                            t.ops.push(Op::NewEmail(email.clone(), autoconfirm));
                        }
                    }
                }
            }
            "locale" => match federated_locale(&wrap_uniq(&value)) {
                Ok(Some(l)) => t.user.locale = Some(l.into()),
                Ok(None) => {}
                Err(e) => return Ok(Err(e)),
            },
            "name" => t.user.name = ar_string(&value),
            "sortable_name" => t.user.sortable_name = ar_string(&value),
            "time_zone" => {
                t.user.time_zone = match &value {
                    Value::String(s) if crate::time_parse::rails_zone_exists(s) => Some(s.clone()),
                    _ => None,
                }
            }
            other => return Ok(Err(RubyError { class: "NoMethodError", message: format!("undefined method '{other}=' for an instance of User") })),
        }
    }
    Ok(Ok(()))
}

/// Runs the queued database work once the user exists.
async fn run_ops(ctx: &Ctx, t: &Target<'_>, user_id: i64, user_state: &str) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    for op in &t.ops {
        match op {
            Op::AddRole(role) | Op::ActivateRole(role) => {
                let (_, associated) = canvas_db::accounts_roles_rows::create_or_reactivate_account_user(
                    pool,
                    t.account_id,
                    user_id,
                    *role,
                    t.account_id,
                    &[t.account_id],
                    user_state,
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
                if associated {
                    update_root_account_ids_later(ctx, user_id).await?;
                }
            }
            Op::DeleteAccountUser(id) => {
                let uuid = canvas_db::submissions_grading::generate_uuid_v4();
                canvas_db::users_destroy_rows::soft_delete_account_user_unattributed(pool, *id, user_id, t.account_id, &uuid, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            Op::ActivateEmail(id) => fdb::activate_channel(pool, *id, now).await.map_err(Fallback::after_write)?,
            Op::NewEmail(path, active) => new_email(ctx, user_id, path, *active).await?,
        }
    }
    Ok(())
}

/// A new email channel's save, then `send_confirmation!` unless it saved active.
async fn new_email(ctx: &Ctx, user_id: i64, path: &str, active: bool) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    if canvas_db::auth_rows::count_comm_channels_for_user(pool, user_id).await.map_err(Fallback::after_write)?
        > super::communication_channels::MAX_CCS_PER_USER
    {
        return Ok(());
    }
    let roots = canvas_db::feature_flag_writes::user_root_account_ids(pool, user_id).await.map_err(Fallback::after_write)?;
    let code = super::crypto::canvas_slug(None, 25);
    let state = if active { "active" } else { "unconfirmed" };
    let cc = canvas_db::auth_rows::insert_comm_channel(pool, user_id, path, "email", state, &code, false, &roots, now)
        .await
        .map_err(Fallback::after_write)?;
    canvas_db::auth_login_rows::clear_build_pseudonym_on_confirm(pool, cc.id).await.map_err(Fallback::after_write)?;
    if active {
        return Ok(());
    }
    canvas_db::auth_rows::increment_cc_confirmation_sent_count(pool, cc.id, now).await.map_err(Fallback::after_write)?;
    let store = canvas_db::confirmations_store::user(pool, user_id).await.map_err(Fallback::after_write)?;
    let channel = canvas_db::confirmations_store::channel(pool, user_id, cc.id).await.map_err(Fallback::after_write)?;
    if let (Some(user), Some(channel)) = (store, channel)
        && let Some(msg) = crate::routes::users::confirmations::message(ctx, &user, &channel).await.map_err(Fallback::after_write)?
    {
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        msg.stage(&mut conn, user_id, &channel, None, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `apply_federated_attributes(pseudonym, provider_attributes)` at login.
pub(super) async fn apply(
    ctx: &Ctx,
    settings: &Value,
    autoconfirm_supported: bool,
    ps: &AuthPseudonymRow,
    provider: &Map<String, Value>,
) -> Result<Result<(), RubyError>, Fallback> {
    let attrs = match attributes(settings) {
        Ok(a) => a,
        Err(e) => return Ok(Err(e)),
    };
    let canvas = canvas_attributes(&attrs, provider, false);
    if canvas.is_empty() {
        return Ok(Ok(()));
    }
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let before = fdb::user(pool, ps.user_id).await.map_err(Fallback::after_write)?.unwrap_or_default();
    let mut t = Target {
        account_id: ps.account_id,
        unique_id: &ps.unique_id,
        user_id: Some(ps.user_id),
        user: before.clone(),
        before,
        default_name: None,
        sis_user_id: ps.sis_user_id.clone(),
        integration_id: ps.integration_id.clone(),
        preferences_read: false,
        ops: Vec::new(),
    };
    if let Err(e) = assign(ctx, &mut t, &attrs, canvas, autoconfirm_supported).await? {
        return Ok(Err(e));
    }
    let state = canvas_db::auth_rows::find_user(pool, ps.user_id)
        .await
        .map_err(Fallback::after_write)?
        .map(|u| u.workflow_state)
        .unwrap_or_default();
    run_ops(ctx, &t, ps.user_id, &state).await?;
    if t.sis_user_id != ps.sis_user_id || t.integration_id != ps.integration_id {
        fdb::update_login_ids(pool, ps.id, t.sis_user_id.as_deref(), t.integration_id.as_deref(), now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let mut user = t.user.clone();
    if t.preferences_read && user.preferences.is_none() {
        user.preferences = Some("--- {}\n".into());
    }
    if user != t.before {
        infer_defaults(&mut user, &t.before, None, false);
        stick(&mut user, &t.before);
        fdb::update_user(pool, ps.user_id, &user, now).await.map_err(Fallback::after_write)?;
    }
    Ok(Ok(()))
}

/// `provision_user(unique_id, provider_attributes)`: a registered user and
/// its login, with the attributes (provisioning-only ones too) applied.
/// Returns the new login.
pub(super) async fn provision(
    ctx: &Ctx,
    parts: &Parts,
    aac: &AuthProviderRow,
    settings: &Value,
    autoconfirm_supported: bool,
    unique_id: &str,
    provider: &Map<String, Value>,
) -> Result<Result<AuthPseudonymRow, RubyError>, Fallback> {
    let attrs = match attributes(settings) {
        Ok(a) => a,
        Err(e) => return Ok(Err(e)),
    };
    let normalized = match super::crypto::normalize_unique_id(unique_id) {
        Ok(n) => n,
        Err(e) => return Ok(Err(RubyError { class: "Net::IMAP::StringPrep::ProhibitedCodepoint", message: e.0.into() })),
    };
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let canvas = canvas_attributes(&attrs, provider, true);
    let mut t = Target {
        account_id: aac.account_id,
        unique_id,
        user_id: None,
        before: FedUser::default(),
        user: FedUser::default(),
        default_name: Some(unique_id),
        sis_user_id: None,
        integration_id: None,
        preferences_read: false,
        ops: Vec::new(),
    };
    if let Err(e) = assign(ctx, &mut t, &attrs, canvas, autoconfirm_supported).await? {
        return Ok(Err(e));
    }
    let mut user = t.user.clone();
    if t.preferences_read && user.preferences.is_none() {
        user.preferences = Some("--- {}\n".into());
    }
    // a save in the middle named it; this save recalculates from there
    infer_defaults(&mut user, &t.before, t.default_name, t.default_name.is_some());
    stick(&mut user, &FedUser::default());
    let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
    let remote_ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
    let salt = super::crypto::friendly_token(20);
    // OAuthBaseController takes the first element before provision_user
    // assigns the entire login hash to the new pseudonym.
    let unique_ids = provider.get(aac.login_attribute.as_deref().filter(|a| !a.is_empty()).unwrap_or("sub"))
        .and_then(|v| match v {
            Value::Array(items) => items.first(),
            _ => Some(v),
        })
        .filter(|v| v.is_object() && aac.auth_type.as_deref() == Some("openid_connect"))
        .map(Value::to_string);
    let login = fdb::NewLogin {
        unique_ids: unique_ids.as_deref(),
        account_id: aac.account_id,
        provider_id: aac.id,
        unique_id,
        unique_id_normalized: &normalized,
        sis_user_id: t.sis_user_id.as_deref(),
        integration_id: t.integration_id.as_deref(),
        crypted_password: &super::crypto::scrypt_encrypt(&super::crypto::random_hex(64), &salt),
        password_salt: &salt,
        persistence_token: &super::crypto::random_hex(64),
        single_access_token: &super::crypto::friendly_token(20),
        perishable_token: &super::crypto::friendly_token(20),
        remote_ip: remote_ip.as_deref(),
    };
    let uuid = super::crypto::canvas_slug(None, 40);
    let lti_id = canvas_db::submissions_grading::generate_uuid_v4();
    let (user_id, login_id) =
        fdb::insert_user_and_login(pool, &user, &uuid, &lti_id, &login, now).await.map_err(Fallback::after_write)?;
    run_ops(ctx, &t, user_id, "registered").await?;
    // the login's root account association, and its
    // `update_root_account_ids_later`
    let created = canvas_db::auth_rows::ensure_user_account_association(pool, aac.account_id, user_id, now)
        .await
        .map_err(Fallback::after_write)?;
    if created {
        update_root_account_ids_later(ctx, user_id).await?;
    }
    let ps = canvas_db::auth_login_rows::provider_pseudonym(pool, aac.account_id, aac.id, false, &normalized)
        .await
        .map_err(Fallback::after_write)?
        .filter(|p| p.id == login_id)
        .ok_or(Fallback::AFTER_WRITE)?;
    Ok(Ok(ps))
}

/// `UserAccountAssociation`'s after-create `update_root_account_ids_later`.
async fn update_root_account_ids_later(ctx: &Ctx, user_id: i64) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let sync = canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records").await.map_err(Fallback::after_write)?;
    if sync.is_some_and(|v| v != "true") {
        return Ok(());
    }
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("User", user_id, "update_root_account_ids")
            .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let default_shard_id = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
    let opts = canvas_jobs::ruby::RubyOptions {
        max_attempts: 5,
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, ctx.clock.now_naive()).await.map_err(Fallback::after_write)?;
    Ok(())
}
