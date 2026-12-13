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
    auditors::ensure_flag_audit_partition(conn, at).await?;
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
            // account_settings_url reuses the request's route keys.
            // A course has no :account_id for the account settings route.
            let course = params.first().map(|(_, id)| id.as_str()).unwrap_or_default();
            return Err(Fallback::raised(
                "ActionController::UrlGenerationError",
                format!(
                    r#"No route matches {{action: "settings", controller: "accounts", course_id: {course:?}, feature: {feature:?}, format: "json"}}, missing required keys: [:account_id]"#,
                ),
            ));
        }
    }
    if current.is_none() && def.hidden() {
        if !a.site_admin_reader {
            return Ok(call.error(message(StatusCode::BAD_REQUEST, "invalid feature")));
        }
        prior = Some("hidden".into());
    }
    if let Some(state) = state {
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
    if prior.as_deref() != Some(saved.state.as_str()) {
        after_change(&a, def, &saved.state, now).await.map_err(Fallback::after_write)?;
    }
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
    if def.after_state_change.is_some() {
        let target = canvas_flags::Target::load(&a.env, a.target.context).await.map_err(Fallback::after_write)?;
        let flag = match target {
            Some(t) => a.env.lookup(&t, feature, Lookup::default()).await.map_err(Fallback::after_write)?,
            None => None,
        };
        let current = flag.ok_or_else(|| Fallback::after_write(Fallback::nil_method("state")))?;
        after_change(&a, def, current.state(), now).await.map_err(Fallback::after_write)?;
    }
    Ok(call.json(flag_json(&a, def, &Resolved::Row(flag)).await.map_err(Fallback::after_write)?))
}

/// OutcomesService::Service.delay_if_production. Use the provisioned
/// root even when a feature was changed in a subaccount.
async fn toggle_outcomes(
    a: &Authorized<'_>, root: i64, flag: &str, enabled: bool, now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::RubyValue;
    use canvas_jobs::queue::{priority, Strand};
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
    let pool = a.env.pool;
    let Some(settings) = crate::routes::assignments::outcomes_service_settings(pool, root).await? else {
        return Ok(());
    };
    if !a.env.local {
        let shard = canvas_db::default_shard_id(pool).await?;
        let gid = shard * canvas_core::id::IDS_PER_SHARD + root;
        let job = PerformableMethod::on_class("OutcomesService::Service", "toggle_feature_flag")
            .arg(RubyValue::ActiveRecord { class: "Account".into(), id: root })
            .arg(RubyValue::Str(flag.into()))
            .arg(RubyValue::Bool(enabled));
        let options = RubyOptions {
            priority: priority::LOW,
            strand: Strand::N(format!("outcomes_service_toggle_{flag}_feature_flag"), Some(gid.to_string())),
            shard_id: ruby::shard_id_from_default(shard),
            ..Default::default()
        };
        let mut conn = pool.acquire().await?;
        ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &options, now).await.map_err(Fallback::after_write)?;
    } else {
        let field = |key: &str| settings.get(key).and_then(|s| s.as_str()).unwrap_or_default();
        let domain = field("domain");
        let claims = json!({
            "host": domain, "consumer_key": field("consumer_key"), "scope": "features.manage",
            "exp": now.and_utc().timestamp() + 86400,
        });
        let token = crate::routes::files::hs512(&claims, field("jwt_secret"));
        let protocol = std::env::var("OUTCOMES_SERVICE_PROTOCOL").unwrap_or_else(|_| "http".into());
        let action = if enabled { "enable" } else { "disable" };
        let url = format!("{protocol}://{domain}/api/features/{action}");
        let body = format!("feature_flag={flag}");
        let response = crate::canvas_http::request_authorized("POST", &url, 3, true, Some(&token), Some(&body))
            .await.map_err(Fallback::after_write)?;
        if response.status != 204 {
            tracing::warn!(status = response.status, "Unexpected response from Outcomes Service toggling feature flag");
        }
    }
    Ok(())
}

/// The analytics hook invalidates Rails' LTI navigation cache. Rust
/// reads navigation from the database, so there is no cache to evict.
async fn after_change(a: &Authorized<'_>, def: &Definition, state: &str, now: NaiveDateTime) -> Result<(), Fallback> {
    let id = a.target.context.id();
    let pool = a.env.pool;
    match def.after_state_change.as_deref() {
        Some("mastery_scales_after_change_hook") if matches!(a.target.kind, Kind::Account { .. }) => {
            let root = a.target.root_account.as_ref().map_or(id, |r| r.id);
            toggle_outcomes(a, root, "context_proficiencies", state == "on", now).await.map_err(Fallback::after_write)?;
        }
        Some("archive_outcomes_after_change_hook") => {
            for root in rows::other_roots_provisioned(pool, id).await? {
                toggle_outcomes(a, root, "archive_outcomes", state == "on", now).await.map_err(Fallback::after_write)?;
            }
        }
        Some("rollback_assignments_state") if state == "off" => rows::rollback_assignments(pool, id).await?,
        Some("provision_ai_experience_after_change_hook") => {
            use canvas_core::yaml::RubyValue;
            use canvas_jobs::queue::OnConflict;
            use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
            let uuid = canvas_db::accounts::uuid(pool, id).await?.unwrap_or_default();
            let shard = canvas_db::default_shard_id(pool).await?;
            let job = PerformableMethod::on_class(
                "AiExperiences::Jobs::AiExperienceProvisionJob",
                "provision_account_for_ai_experiences",
            )
            .arg(RubyValue::ActiveRecord { class: "Account".into(), id })
            .sender(ruby::Sender::Other);
            let options = RubyOptions {
                run_at: Some(now + chrono::Duration::seconds(10)),
                singleton: Some(format!("ai_experience_provision:{uuid}")),
                on_conflict: Some(OnConflict::Overwrite),
                max_attempts: 3,
                shard_id: ruby::shard_id_from_default(shard),
                ..Default::default()
            };
            let mut conn = pool.acquire().await?;
            ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &options, now)
                .await.map_err(Fallback::after_write)?;
        }
        _ => {}
    }
    Ok(())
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
