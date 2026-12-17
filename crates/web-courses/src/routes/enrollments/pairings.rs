//! `TemporaryEnrollmentPairingsApiController` (`#show`, `#create`).

use axum::http::StatusCode;
use canvas_db::enrollments_store::{self as store, AccountRow, PairingRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{
    api_find_account, check_english, format_iso8601_opt, is_root_account, local_id,
    unauthorized_with_no_cache,
};
use crate::api::{ApiError, Call, Fallback};
use crate::routes::courses::{Outcome, Perm, require_user};

const MANAGE_TEMP_PERMS: &[&str] = &[
    "temporary_enrollments_add",
    "temporary_enrollments_edit",
    "temporary_enrollments_delete",
];

fn pairing_json(p: &PairingRow) -> Value {
    // ActiveRecord `TemporaryEnrollmentPairing#as_json` (include_root_in_json = false)
    let mut m = Map::new();
    m.insert("id".into(), p.id.into());
    m.insert("root_account_id".into(), p.root_account_id.into());
    m.insert("workflow_state".into(), p.workflow_state.clone().into());
    m.insert("created_at".into(), format_iso8601_opt(Some(p.created_at)));
    m.insert("updated_at".into(), format_iso8601_opt(Some(p.updated_at)));
    m.insert("created_by_id".into(), p.created_by_id.map_or(Value::Null, Into::into));
    m.insert("deleted_by_id".into(), p.deleted_by_id.map_or(Value::Null, Into::into));
    m.insert(
        "ending_enrollment_state".into(),
        p.ending_enrollment_state.clone().map_or(Value::Null, Into::into),
    );
    json!({"temporary_enrollment_pairing": Value::Object(m)})
}

async fn check_flag_and_auth(
    call: &Call,
    raw_account: &str,
    perms: &[&str],
    lang: Option<&str>,
) -> Result<Result<AccountRow, Response>, Fallback> {
    check_english(call, lang).await?;
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let domain_root = call.ctx.domain_root_account.id;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    // Check feature flag first (`before_action :require_feature_flag` runs before `:authorize_action`).
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(domain_root)],
        ..Default::default()
    };
    let enabled = Perm::load(call, &scope)
        .await?
        .ask(|p| p.feature_enabled(AccountId(domain_root), "temporary_enrollments"))
        .await?;
    if !enabled {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    let account = match api_find_account(call, raw_account, true).await? {
        Ok(a) => a,
        Err(res) => return Ok(Err(res)),
    };
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(account.id), AccountId(domain_root)],
        ..Default::default()
    };
    let allowed = Perm::load(call, &scope)
        .await?
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            perms.iter().any(|r| p.grants(a, me.map(UserId), r))
        })
        .await?;
    if !allowed {
        return Ok(Err(unauthorized_with_no_cache(call)));
    }
    Ok(Ok(account))
}

use axum::response::Response;

pub async fn show(call: Call, raw_account: String, raw_id: String, lang: Option<String>) -> Outcome {
    let _account = match check_flag_and_auth(&call, &raw_account, MANAGE_TEMP_PERMS, lang.as_deref()).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let id = local_id(&call, crate::api::format::api_id(&raw_id)?).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(p) = store::find_pairing(pool, call.ctx.domain_root_account.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let _ = is_root_account;
    Ok(call.json(pairing_json(&p)))
}

pub async fn create(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    let _account = match check_flag_and_auth(&call, &raw_account, &["temporary_enrollments_add"], lang.as_deref()).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let workflow_state = match call.params.get("workflow_state") {
        Some(s) if !s.is_empty() => s,
        Some(_) => {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({"success": false, "errors": ["Workflow state can't be blank"]}),
            )));
        }
        None => "active",
    };
    let ending = match call.params.get("ending_enrollment_state") {
        Some("completed") => "completed",
        Some("inactive") => "inactive",
        _ => "deleted",
    };
    let now = call.ctx.clock.now_naive();
    let mut scope = canvas_db::shards::WriteScope::for_parent(call.ctx.app.db.login_pool(), call.ctx.domain_root_account.id).await?;
    let local_root = scope.stored(call.ctx.domain_root_account.id)?;
    let local_me = scope.stored(me)?;
    let mut pairing = store::insert_pairing(
        &mut *scope.tx,
        local_root,
        workflow_state,
        local_me,
        ending,
        now,
    )
    .await?;
    pairing.id = scope.returned(pairing.id)?;
    pairing.root_account_id = scope.returned(pairing.root_account_id)?;
    pairing.created_by_id = pairing.created_by_id.map(|id| scope.returned(id)).transpose()?;
    pairing.deleted_by_id = pairing.deleted_by_id.map(|id| scope.returned(id)).transpose()?;
    scope.tx.commit().await?;
    Ok(call.enc.render(StatusCode::CREATED, pairing_json(&pairing)))
}

/// `#index` renders `@temporary_enrollment_pairing`, which it never sets:
/// `null` after the flag and permission checks.
pub async fn index(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    if let Err(res) = check_flag_and_auth(&call, &raw_account, MANAGE_TEMP_PERMS, lang.as_deref()).await? {
        return Ok(res);
    }
    Ok(call.json(Value::Null))
}

/// `GET .../temporary_enrollment_pairings/new`: Rails routes it to `#show`
/// first, so after the checks `find("new")` is a 404.
pub async fn new(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    if let Err(res) = check_flag_and_auth(&call, &raw_account, MANAGE_TEMP_PERMS, lang.as_deref()).await? {
        return Ok(res);
    }
    Ok(call.error(ApiError::NotFound))
}

/// `#destroy`: soft-deletes the pairing, records who did it, 204.
pub async fn destroy(call: Call, raw_account: String, raw_id: String, lang: Option<String>) -> Outcome {
    if let Err(res) = check_flag_and_auth(&call, &raw_account, &["temporary_enrollments_delete"], lang.as_deref()).await? {
        return Ok(res);
    }
    let id = local_id(&call, crate::api::format::api_id(&raw_id)?).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(p) = store::find_pairing(pool, call.ctx.domain_root_account.id, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if p.created_by_id.is_some() {
        let me = call.ctx.login.as_ref().expect("require_user").user.id;
        store::soft_delete_pairing(call.ctx.app.db.login_pool(), p.id, me, call.ctx.clock.now_naive()).await?;
    }
    Ok(Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(axum::body::Body::empty())
        .map_err(|_| Fallback::AFTER_WRITE)?)
}
