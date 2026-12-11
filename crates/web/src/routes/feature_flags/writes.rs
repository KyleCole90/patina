//! `FeatureFlagsController#update`, `#delete` and
//! `#accept_early_access_terms`, with what saving a `FeatureFlag` does:
//! its validations, the `Auditors::FeatureFlag` record, and the context
//! `touch` in `clear_cache`.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post, put};
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::auditors::{self, FeatureFlagRecord};
use canvas_db::feature_flag_writes as rows;
use canvas_db::feature_flags::{ContextRef, FlagRow};
use canvas_flags::{Definition, Kind, Lookup, Resolved};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope as FactScope, load};
use chrono::{NaiveDateTime, Timelike};
use serde_json::json;

use super::{Authorized, Outcome, Scope, authorize_right, flag_json, load_context};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    // no fallback on the flag paths: the route table's GET routes carry it
    Router::new()
        .route("/api/v1/features/environment", ported(get(super::environment)))
        .route("/api/v1/accounts/{account_id}/features/flags/{feature}", put(account_update).delete(account_delete))
        .route("/api/v1/courses/{course_id}/features/flags/{feature}", put(course_update).delete(course_delete))
        .route("/api/v1/users/{user_id}/features/flags/{feature}", put(user_update).delete(user_delete))
        .route("/api/v1/accounts/{account_id}/features/early_access_program", ported(post(early_access)))
}

macro_rules! write {
    ($name:ident, $scope:expr, $action:ident) => {
        async fn $name(State(app): State<AppState>, Path(params): Path<Vec<(String, String)>>, req: Request) -> Response {
            api::serve_json(app, req, move |call| $action(call, $scope, params)).await
        }
    };
}

write!(account_update, Scope::Account, update);
write!(course_update, Scope::Course, update);
write!(user_update, Scope::User, update);
write!(account_delete, Scope::Account, destroy);
write!(course_delete, Scope::Course, destroy);
write!(user_delete, Scope::User, destroy);
write!(early_access, Scope::Account, accept_early_access_terms);

fn message(status: StatusCode, text: &str) -> ApiError {
    ApiError::Json(status, json!({ "message": text }))
}

/// `get_context` plus `authorized_action(@context, @current_user, :manage_feature_flags)`.
async fn authorize<'a>(call: &'a Call, scope: Scope, params: &[(String, String)]) -> Result<Result<Authorized<'a>, ApiError>, Fallback> {
    authorize_right(call, scope, params, "manage_feature_flags").await
}

/// Whether `root_account.early_access_program[:value]` is true.
fn eap_accepted(settings_yaml: Option<&str>) -> bool {
    let Some(raw) = settings_yaml else {
        return false;
    };
    let Ok(YamlVal::Hash(pairs)) = yaml::decode(raw) else {
        return false;
    };
    let Some((_, val)) = pairs.into_iter().find(|(k, _)| {
        matches!(k, YamlVal::Symbol(s) | YamlVal::Str(s) if s == "early_access_program")
    }) else {
        return false;
    };
    match val {
        YamlVal::Hash(inner) => inner
            .into_iter()
            .find(|(k, _)| matches!(k, YamlVal::Symbol(s) | YamlVal::Str(s) if s == "value"))
            .and_then(|(_, v)| v.as_bool())
            .unwrap_or(false),
        _ => false,
    }
}

async fn can_bypass_eap(call: &Call, a: &Authorized<'_>, root_id: i64) -> Result<bool, Fallback> {
    let mut accounts = vec![AccountId(root_id)];
    accounts.extend(a.env.site_admin_id.map(AccountId));
    let facts = load(
        a.env.pool,
        &FactScope {
            users: vec![UserId(a.user)],
            accounts,
            courses: vec![],
        },
    )
    .await?;
    let now = call.ctx.clock.now_naive();
    let me = Some(UserId(a.user));
    let granted = PolicyFlags::new(a.env.registry)
        .settle(&a.env, |flags| {
            let p = Policy::new(&facts, flags, now);
            facts.accounts.get(&AccountId(root_id)).map(|acc| p.grants(acc, me, "manage_site_settings"))
        })
        .await?
        .unwrap_or(false);
    Ok(granted)
}

/// `feature_def&.applies_to_object(@context)`.
fn applying<'r>(a: &Authorized<'r>, feature: &str) -> Option<&'r Definition> {
    a.env.registry.get(feature).filter(|d| a.target.applies(d.applies_to))
}

/// `FeatureFlag#valid_state`.
fn valid_state(a: &Authorized<'_>, state: &str) -> bool {
    matches!(state, "off" | "on") || (matches!(a.target.kind, Kind::Account { .. }) && matches!(state, "allowed" | "allowed_on"))
}

/// What `clear_cache` touches: a `touch_context` feature's context, or
/// any root account.
fn touches(a: &Authorized<'_>, def: &Definition) -> bool {
    def.touch_context || a.target.is_root_account()
}

/// `SecureRandom.uuid`.
fn uuid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Where a flag write's audit record goes. A user's flag has none
/// (`audit_log_update` skips them).
struct Audit {
    root_account_id: i64,
    at: NaiveDateTime,
}

async fn audit_for(a: &Authorized<'_>, conn: &mut canvas_db::PgConnection, now: NaiveDateTime) -> Result<Option<Audit>, Fallback> {
    if matches!(a.target.kind, Kind::User(_)) {
        return Ok(None);
    }
    let root = a.target.root_account.as_ref().ok_or(Fallback::NOT_FOUND)?;
    let at = now.with_nanosecond(0).expect("whole seconds");
    let table = auditors::partition(auditors::FEATURE_FLAG_TABLE, at);
    if !auditors::partition_exists(conn, &table).await? {
        return Err(Fallback("audit partition missing"));
    }
    Ok(Some(Audit { root_account_id: root.id, at }))
}

async fn record(
    conn: &mut canvas_db::PgConnection,
    audit: &Option<Audit>,
    a: &Authorized<'_>,
    flag: &FlagRow,
    before: &str,
    after: &str,
) -> Result<(), Fallback> {
    let Some(audit) = audit else { return Ok(()) };
    let (uuid, request_id) = (uuid(), uuid());
    let r = FeatureFlagRecord {
        uuid: &uuid,
        feature_flag_id: flag.id,
        root_account_id: audit.root_account_id,
        context_type: a.target.context.type_name(),
        context_id: a.target.context.id(),
        feature_name: &flag.feature,
        state_before: before,
        state_after: after,
        request_id: &request_id,
        user_id: Some(a.user),
        created_at: audit.at,
    };
    auditors::insert_feature_flag(conn, &r).await?;
    Ok(())
}

async fn update(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let feature = params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default();
    let Some(def) = applying(&a, feature) else {
        return Ok(call.error(message(StatusCode::BAD_REQUEST, "invalid feature")));
    };
    let current = a.env.lookup(&a.target, feature, Lookup::default()).await?;
    let mut prior = None;
    if let Some(flag) = &current {
        if flag.locked(a.target.context) {
            return Ok(call.error(message(StatusCode::FORBIDDEN, "higher account disallows setting feature flag")));
        }
        prior = Some(flag.state().to_string());
    }
    let state = call.params.get("state").filter(|s| !s.is_empty());
    if def.early_access_program() && state != Some("off") && !matches!(a.target.kind, Kind::User(_)) {
        let root_id = a
            .target
            .root_account
            .as_ref()
            .ok_or(Fallback::NOT_FOUND)?
            .id;
        let settings = rows::account_settings(a.env.pool, root_id).await?;
        if !eap_accepted(settings.as_deref()) && !can_bypass_eap(&call, &a, root_id).await? {
            if matches!(scope, Scope::Account) {
                let acct_param = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
                let msg = format!(
                    "This feature requires acceptance of the terms of the Early Access Program. See {}/accounts/{acct_param}/settings#tab-features",
                    call.origin
                );
                return Ok(call.error(message(StatusCode::FORBIDDEN, &msg)));
            }
            return Err(Fallback("early access program check"));
        }
    }
    if current.is_none() && def.hidden() {
        if !a.site_admin_reader {
            return Ok(call.error(message(StatusCode::BAD_REQUEST, "invalid feature")));
        }
        prior = Some("hidden".into());
    }
    if let Some(state) = state {
        if prior.is_none() && def.custom_transition.is_some() {
            return Err(Fallback("custom transition from no state"));
        }
        let transitions = a.env.transitions(def, Some(a.user), &a.target, prior.as_deref().unwrap_or("")).await?;
        if transitions.get(state).and_then(|t| t.get("locked")).and_then(|l| l.as_bool()) == Some(true) {
            return Ok(call.error(message(StatusCode::FORBIDDEN, "state change not allowed")));
        }
    }
    // `create_or_update_feature_flag`: the context's own flag, or a new one
    let existing = match &current {
        Some(Resolved::Row(row)) if row.context() == Some(a.target.context) => Some(row.clone()),
        _ => None,
    };
    let new_state = state.or(existing.as_ref().map(|r| r.state.as_str())).unwrap_or("allowed").to_string();
    if !valid_state(&a, &new_state) {
        // `render json: new_flag.errors`, in Canvas's errors JSON
        const INVALID: &str = "is not valid in context";
        let error = json!({ "attribute": "state", "message": INVALID, "type": INVALID });
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": { "state": [error] } }))));
    }
    if prior.as_deref() != Some(new_state.as_str()) && !hook_is_noop(&a, def).await? {
        return Err(Fallback("after_state_change_proc"));
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = a.env.pool.begin().await?;
    let audit = audit_for(&a, &mut tx, now).await?;
    let saved = match existing {
        Some(mut row) => {
            let before = row.state.clone();
            record(&mut *tx, &audit, &a, &row, &before, &new_state).await?;
            if before != new_state {
                rows::update_state(&mut *tx, row.id, &new_state, now).await?;
                if touches(&a, def) {
                    rows::touch(&mut *tx, a.target.context, now).await?;
                }
                row.state = new_state;
            }
            row
        }
        None => {
            let roots = match a.target.context {
                ContextRef::User(id) => rows::user_root_account_ids(a.env.pool, id).await?,
                _ => vec![a.target.root_account.as_ref().ok_or(Fallback::NOT_FOUND)?.id],
            };
            let row = rows::insert(&mut *tx, a.target.context, feature, &new_state, &roots, now).await?;
            record(&mut *tx, &audit, &a, &row, def.state.as_str(), &new_state).await?;
            if touches(&a, def) {
                rows::touch(&mut *tx, a.target.context, now).await?;
            }
            row
        }
    };
    tx.commit().await?;
    Ok(call.json(
        flag_json(&a, def, &Resolved::Row(saved))
            .await
            .map_err(crate::api::Fallback::after_write)?,
    ))
}

async fn destroy(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let feature = params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default();
    let Some(def) = applying(&a, feature) else {
        return Ok(call.error(message(StatusCode::BAD_REQUEST, "invalid feature")));
    };
    if def.root_opt_in() && a.target.is_root_account() {
        return Ok(call.error(message(
            StatusCode::FORBIDDEN,
            "once a root account has opted in with root_opt_in: true, it cannot be deleted",
        )));
    }
    let own = canvas_db::feature_flags::for_contexts(a.env.pool, &[a.target.context], feature).await?;
    let Some(flag) = own.into_iter().next() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !hook_is_noop(&a, def).await? {
        return Err(Fallback("after_state_change_proc"));
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = a.env.pool.begin().await?;
    let audit = audit_for(&a, &mut tx, now).await?;
    record(&mut *tx, &audit, &a, &flag, &flag.state, def.state.as_str()).await?;
    if touches(&a, def) {
        rows::touch(&mut *tx, a.target.context, now).await?;
    }
    rows::delete(&mut *tx, flag.id).await?;
    tx.commit().await?;
    // the hook's `current_state`: `lookup_feature_flag(..).state`, nil for a
    // hidden feature with no flag left
    let nil_state = match def.after_state_change {
        // the target's flags were loaded before the delete
        Some(_) => match canvas_flags::Target::load(&a.env, a.target.context).await.map_err(Fallback::after_write)? {
            Some(t) => a.env.lookup(&t, feature, Lookup::default()).await.map_err(Fallback::after_write)?.is_none(),
            None => true,
        },
        None => false,
    };
    if nil_state {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'state' for nil".into(),
        }));
    }
    Ok(call.json(flag_json(&a, def, &Resolved::Row(flag)).await.map_err(Fallback::after_write)?))
}

/// Whether the definition's `after_state_change_proc` (`FeatureFlags::Hooks`)
/// does nothing here: none, a statsd counter, `sync_with_salesforce` (no
/// context defines it), or an outcomes service hook with no account
/// provisioned for it.
async fn hook_is_noop(a: &Authorized<'_>, def: &Definition) -> Result<bool, Fallback> {
    let pool = a.env.pool;
    Ok(match def.after_state_change.as_deref() {
        None | Some("log_modernized_speedgrader_metrics" | "sync_with_salesforce") => true,
        Some("mastery_scales_after_change_hook") => match (&a.target.kind, &a.target.root_account) {
            (Kind::Account { .. }, Some(root)) => !root.settings.as_deref().is_some_and(|s| s.contains("provision")),
            _ => !matches!(a.target.kind, Kind::Account { .. }),
        },
        Some("archive_outcomes_after_change_hook") => {
            !rows::other_roots_provisioned(pool, a.target.context.id()).await?
        }
        Some(_) => false,
    })
}

/// What `settings[:early_access_program] = { value: true }` serializes to
/// when the account had no settings.
const EARLY_ACCESS_SETTINGS: &str = "---\n:early_access_program:\n  :value: true\n";

async fn accept_early_access_terms(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let loaded = match load_context(&call, scope, &params).await? {
        Ok(l) => l,
        Err(e) => return Ok(call.error(e)),
    };
    // `raise ActiveRecord::RecordNotFound unless @context.is_a?(Account) && @context.root_account?`
    if !loaded.target.is_root_account() {
        return Ok(call.error(ApiError::NotFound));
    }
    drop(loaded);
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let id = a.target.context.id();
    let existing = rows::account_settings(a.env.pool, id).await?;
    let updated_yaml = match existing.as_deref() {
        None => Some(EARLY_ACCESS_SETTINGS.to_string()),
        Some(EARLY_ACCESS_SETTINGS) => None,
        Some(raw) => {
            let (mut pairs, indifferent) = match crate::api::raised::yaml(raw)? {
                YamlVal::Hash(p) => (p, false),
                YamlVal::HashWithIndifferentAccess(p) => (p, true),
                YamlVal::Nil => (Vec::new(), false),
                // `serialize :settings, type: Hash`
                _ => {
                    return Err(Fallback::raised(
                        "ActiveRecord::SerializationTypeMismatch",
                        "Attribute was supposed to be a Hash".into(),
                    ));
                }
            };
            let wrap = |p: Vec<(YamlVal, YamlVal)>| {
                if indifferent { YamlVal::HashWithIndifferentAccess(p) } else { YamlVal::Hash(p) }
            };
            // `HashWithIndifferentAccess#[]=` stores string keys and converts
            // a hash value too
            let key = |k: &str| if indifferent { YamlVal::Str(k.into()) } else { YamlVal::Symbol(k.into()) };
            let target_val = wrap(vec![(key("value"), YamlVal::Bool(true))]);
            if let Some((_, v)) = pairs.iter_mut().find(|(k, _)| {
                matches!(k, YamlVal::Symbol(s) | YamlVal::Str(s) if s == "early_access_program")
            }) {
                if *v == target_val {
                    None
                } else {
                    *v = target_val;
                    Some(yaml::encode(&wrap(pairs)))
                }
            } else {
                pairs.push((key("early_access_program"), target_val));
                Some(yaml::encode(&wrap(pairs)))
            }
        }
    };
    if let Some(yaml_str) = updated_yaml {
        let now = call.ctx.clock.now_naive();
        rows::set_account_settings(a.env.pool, id, &yaml_str, now).await?;
        crate::routes::accounts::invalidate_inherited_setting(a.env.pool, id, "early_access_program", now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(call.json(json!({ "early_access_program": true })))
}
