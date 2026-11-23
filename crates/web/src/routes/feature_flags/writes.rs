//! `FeatureFlagsController#update`, `#delete` and
//! `#accept_early_access_terms`, with what saving a `FeatureFlag` does:
//! its validations, the `Auditors::FeatureFlag` record, and the context
//! `touch` in `clear_cache`.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{post, put};
use canvas_db::auditors::{self, FeatureFlagRecord};
use canvas_db::feature_flag_writes as rows;
use canvas_db::feature_flags::{ContextRef, FlagRow};
use canvas_flags::{Definition, Kind, Lookup, Resolved};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope as FactScope, load};
use chrono::{NaiveDateTime, Timelike};
use serde_json::json;

use super::{Authorized, Loaded, Outcome, Scope, flag_json, load_context};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    // no fallback on the flag paths: the route table's GET routes carry it
    Router::new()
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
    let Loaded { env, target, user } = match load_context(call, scope, params).await? {
        Ok(l) => l,
        Err(e) => return Ok(Err(e)),
    };
    let mut accounts: Vec<AccountId> = target.chain.iter().map(|a| AccountId(a.id)).collect();
    accounts.extend(env.site_admin_id.map(AccountId));
    accounts.push(AccountId(call.ctx.domain_root_account.id));
    let mut users = vec![UserId(user)];
    let mut courses = vec![];
    match target.context {
        ContextRef::User(id) => users.push(UserId(id)),
        ContextRef::Course(id) => courses.push(CourseId(id)),
        ContextRef::Account(_) => {}
    }
    let facts = load(env.pool, &FactScope { users, accounts, courses }).await?;
    let now = call.ctx.clock.now_naive();
    let me = Some(UserId(user));
    let granted = PolicyFlags::new(env.registry)
        .settle(&env, |flags| {
            let p = Policy::new(&facts, flags, now);
            const RIGHT: &str = "manage_feature_flags";
            match target.context {
                ContextRef::Account(id) => facts.accounts.get(&AccountId(id)).map(|a| p.grants(a, me, RIGHT)),
                ContextRef::Course(id) => facts.courses.get(&CourseId(id)).map(|c| p.grants(c, me, RIGHT)),
                ContextRef::User(id) => facts.users.get(&UserId(id)).map(|u| p.grants(u, me, RIGHT)),
            }
        })
        .await?
        .ok_or(Fallback("context outside the loaded facts"))?;
    if !granted {
        return Ok(Err(ApiError::Unauthorized));
    }
    let site_admin_reader = env.site_admin_reader(Some(user)).await?;
    Ok(Ok(Authorized { env, target, user, site_admin_reader }))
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
    let root = a.target.root_account.as_ref().ok_or(Fallback("flag context without a root account"))?;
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
        // root_account.early_access_program and the message's account_settings_url
        return Err(Fallback("early access program check"));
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
    if def.after_state_change.is_some() && prior.as_deref() != Some(new_state.as_str()) {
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
                _ => vec![a.target.root_account.as_ref().ok_or(Fallback("flag context without a root account"))?.id],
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
    Ok(call.json(flag_json(&a, def, &Resolved::Row(saved)).await?))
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
    if def.after_state_change.is_some() {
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
    Ok(call.json(flag_json(&a, def, &Resolved::Row(flag)).await?))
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
    match rows::account_settings(a.env.pool, id).await?.as_deref() {
        None => rows::set_account_settings(a.env.pool, id, EARLY_ACCESS_SETTINGS, call.ctx.clock.now_naive()).await?,
        // already accepted: `save` changes nothing
        Some(EARLY_ACCESS_SETTINGS) => {}
        Some(_) => return Err(Fallback("account settings YAML")),
    }
    Ok(call.json(json!({ "early_access_program": true })))
}
