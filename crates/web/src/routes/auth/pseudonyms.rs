//! `PseudonymsController` (`app/controllers/pseudonyms_controller.rb`, `lib/api/v1/pseudonym.rb`):
//! - `GET    /api/v1/accounts/:account_id/logins` (`index`)
//! - `GET    /api/v1/users/:user_id/logins` (`index`)
//! - `POST   /api/v1/accounts/:account_id/logins` (`create`)
//! - `PUT    /api/v1/accounts/:account_id/logins/:id` (`update`)
//! - `DELETE /api/v1/users/:user_id/logins/:id` (`destroy`)
//! - `POST   /api/v1/users/reset_password` (`forgot_password`, API)
//! - `POST   /forgot_password` (`forgot_password`, web JSON/JS/HTML)

use std::collections::HashSet;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthPseudonymRow, NewPseudonym};
use canvas_policy::ids::{AccountId, UserId};
use chrono::Duration;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::redirect;
use crate::routes::auth::crypto::{
    authlogic_hex_token, friendly_token, normalize_unique_id, random_hex, random_uuid,
    scrypt_encrypt, verify_pseudonym_password,
};
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::{
    Outcome, account_setting_bool, eval_policy, fmt_time, parse_local_id, resolve_account,
    resolve_user_id,
};

const VALID_DECLARED_USER_TYPES: &[&str] = &[
    "administrative",
    "observer",
    "staff",
    "student",
    "student_other",
    "teacher",
];

const RECOGNIZED_LOGIN_KEYS: &[&str] = &[
    "unique_id",
    "password",
    "sis_user_id",
    "authentication_provider_id",
    "integration_id",
    "workflow_state",
    "declared_user_type",
];

pub(crate) const LEGACY_AUTH_TYPES: &[&str] = &["canvas", "cas", "ldap", "saml"];

const DEFAULT_COMMON_PASSWORDS: &[&str] = &[
    "123456", "password", "12345678", "qwerty", "123456789", "12345", "1234", "111111", "1234567",
    "dragon", "123123", "baseball", "abc123", "football", "monkey", "letmein", "696969", "shadow",
    "master", "666666", "qwertyuiop", "123321", "mustang", "1234567890", "michael", "654321",
    "superman", "1qaz2wsx", "7777777", "121212", "000000", "qazwsx", "123qwe", "killer",
    "trustno1", "jordan", "jennifer", "zxcvbnm", "asdfgh", "hunter", "buster", "soccer", "harley",
    "batman", "andrew", "tigger", "sunshine", "iloveyou", "2000", "charlie", "robert", "thomas",
    "hockey", "ranger", "daniel", "starwars", "klaster", "112233", "george", "computer",
    "michelle", "jessica", "pepper", "1111", "zxcvbn", "555555", "11111111", "131313", "freedom",
    "777777", "pass", "maggie", "159753", "aaaaaa", "ginger", "princess", "joshua", "cheese",
    "amanda", "summer", "love", "ashley", "nicole", "chelsea", "biteme", "matthew", "access",
    "yankees", "987654321", "dallas", "austin", "thunder", "taylor", "matrix", "mobilemail",
    "mom", "monitor", "monitoring", "montana", "moon", "moscow",
];

pub async fn index_account(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        index_action(call, Some(account_id), None)
    })
    .await
}

pub async fn index_user(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| index_action(call, None, Some(user_id))).await
}

pub async fn create_api(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| create_api_action(call, account_id)).await
}

pub async fn update_api(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| update_api_action(call, account_id, id)).await
}

pub async fn destroy_api(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| destroy_api_action(call, user_id, id)).await
}

pub async fn forgot_password_api(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| forgot_password_action(call, true, true)).await
}

pub async fn forgot_password_web(State(app): State<AppState>, req: Request) -> Response {
    let accept = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let wants_json = accept.contains("application/json")
        || accept.contains("text/javascript")
        || accept.contains("application/javascript")
        || (xhr && !accept.contains("text/html"));
    api::serve_json(app, req, move |call| {
        forgot_password_action(call, false, wants_json)
    })
    .await
}

async fn get_target_user(
    call: &Call,
    path_user_id: Option<&str>,
    actor_id: i64,
) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let param_uid = path_user_id
        .map(str::to_string)
        .or_else(|| call.params.get("user[id]").map(str::to_string));
    match param_uid {
        Some(raw) => resolve_user_id(pool, &raw, actor_id).await,
        None => Ok(Some(actor_id)),
    }
}

async fn index_action(
    call: Call,
    raw_account_id: Option<String>,
    raw_user_id: Option<String>,
) -> Outcome {
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let actor_id = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    let account = if let Some(ref raw_acct) = raw_account_id {
        match resolve_account(&call.ctx, raw_acct).await? {
            Some(a) => Some(a),
            None => return Ok(call.error(ApiError::NotFound)),
        }
    } else {
        None
    };

    let Some(target_user_id) = get_target_user(&call, raw_user_id.as_deref(), actor_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let can_read = eval_policy(&call.ctx, &[actor_id, target_user_id], &[], |p| {
        p.facts
            .users
            .get(&UserId(target_user_id))
            .is_some_and(|u| p.grants(u, Some(UserId(actor_id)), "read"))
    })
    .await?;
    if !can_read {
        return Ok(call.error(ApiError::Unauthorized));
    }

    if let Some(acct) = account {
        if !acct.is_root_account() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Action must be called on a root account." }),
            )));
        }
        let rows = db::list_pseudonyms_for_account(pool, acct.id, target_user_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        let Some(page) = Page::from_params(&call.params, rows.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let slice = page.slice(&rows);
        let sis_allowed = can_read_or_manage_sis(&call.ctx, acct.id, actor_id).await?;
        let items: Vec<Value> = slice.iter().map(|p| pseudonym_json(p, sis_allowed)).collect();
        let base = format!("{}/api/v1/accounts/{}/logins", call.origin, acct.id);
        let link = page.link_header(&base, &call.params);
        Ok(api::with_link(call.json(Value::Array(items)), &link))
    } else {
        // `ShardedBookmarkedCollection.build` over one shard is the plain
        // relation, so `Api.paginate` numbers the pages
        let rows = db::list_pseudonyms_for_user(pool, target_user_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        let Some(page) = Page::from_params(&call.params, rows.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let mut items = Vec::new();
        for p in page.slice(&rows) {
            let sis_allowed = can_read_or_manage_sis(&call.ctx, p.account_id, actor_id).await?;
            items.push(pseudonym_json(p, sis_allowed));
        }
        // `api_v1_user_pseudonyms_url` keeps the path's user id (`self`)
        let user_seg = raw_user_id.map_or_else(|| target_user_id.to_string(), |u| crate::routes::pages::json::escape_url_segment(&u));
        let base = format!("{}/api/v1/users/{user_seg}/logins", call.origin);
        let link = page.link_header(&base, &call.params);
        Ok(api::with_link(call.json(Value::Array(items)), &link))
    }
}

/// The web form requests :new or :edit on validation failure. Neither
/// template exists, so Rails renders its missing-template error page.
async fn web_error(call: &Call, parts: &axum::http::request::Parts, user: Option<&str>, res: Response) -> Outcome {
    match res.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Fallback::UNAUTHORIZED),
        StatusCode::NOT_FOUND => Err(Fallback::NOT_FOUND),
        StatusCode::BAD_REQUEST => {
            let mut req = crate::page::Req::from_parts(call.ctx.clone(), parts);
            req.ctx.localized = true;
            let at = if let (Some(raw), Some(login)) = (user, &call.ctx.login) {
                let id = resolve_user_id(call.ctx.app.db.default_pool(), raw, login.user.id).await?.ok_or(Fallback::NOT_FOUND)?;
                crate::page::error_pages::ErrorAt::new("User", id, None)
            } else {
                Default::default()
            };
            crate::page::error_pages::render_missing_template_at(&mut req, &parts.headers, at).await
        }
        _ => Ok(res),
    }
}

/// `POST /users/:user_id/pseudonyms` (the user page's Add Login modal).
pub async fn create_web(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    headers: axum::http::HeaderMap,
    req: Request,
) -> Response {
    let path = req.uri().path().to_string();
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            if call.ctx.session_cookie.is_none() && let Some(rc) = &call.ctx.request_context {
                rc.forget_session_id();
            }
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let html = !super::login::wants_json(&headers, &path);
        let mut res = create_login(&call, None, Some(user_id.clone())).await?;
        if html {
            // `format.html { render :new }`: no such template, so
            // `MissingTemplate`'s 500 page in `@context` (the user), whose
            // course flags the shared error page leaves null
            if res.status() != StatusCode::OK {
                // write-safety: create_login's only answer after its insert is the 200
                return web_error(&call, &parts, Some(&user_id), res).await;
            }
            // `format.html { redirect_to user_profile_url(@current_user) }`
            let me = call.ctx.login.as_ref().map_or(0, |l| l.user.id);
            let mut redirect = crate::redirect::found(&format!("{}/about/{me}", call.origin));
            crate::routes::accounts::reports_misc::add_flash_cookie(
                &call,
                &headers,
                &mut redirect,
                "notice",
                "Account registered!",
            );
            return Ok(super::login_redirect::cache_buster(xhr, redirect));
        }
        if res.status() == StatusCode::OK
            && matches!(call.ctx.login.as_ref().map(|l| &l.source), Some(crate::auth::Source::Session))
        {
            crate::routes::accounts::reports_misc::add_flash_cookie(
                &call,
                &headers,
                &mut res,
                "notice",
                "Account registered!",
            );
        }
        Ok(res)
    })
    .await
}

async fn create_api_action(call: Call, raw_account_id: String) -> Outcome {
    create_login(&call, Some(raw_account_id), None).await
}

/// `create`: the API form (`login[...]` on `/accounts/:id/logins`) or the
/// web form (`pseudonym[...]` on `/users/:user_id/pseudonyms`).
async fn create_login(call: &Call, raw_account_id: Option<String>, web_user_id: Option<String>) -> Outcome {
    let web = web_user_id.is_some();
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let actor_id = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    if db::user_is_fake_student(pool, actor_id)
        .await
        .map_err(crate::api::raised::db_err)?
    {
        // `reject_student_view_student`: the JSON 401 (the web forms
        // reach here only as JSON)
        if !call.ctx.api {
            return crate::routes::modules::web_unauthorized(call, true);
        }
        return Ok(crate::routes::accounts::unauthorized(call));
    }

    let Some(target_user_id) = get_target_user(call, web_user_id.as_deref(), actor_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // the web form's account comes from `Account.root_accounts.find`, which
    // keeps deleted ones; the API's from `api_find`
    let mut web_account = None;
    let account_raw = match &raw_account_id {
        Some(raw) => raw.clone(),
        None => {
            // `get_user` made the user the error report's context
            crate::after_write::note_context("User", target_user_id);
            // `params[:pseudonym].delete(:account_id)`, else `@domain_root_account`
            let h = match call.params.value("pseudonym") {
                Some(Param::Hash(h)) => h,
                None => return Err(Fallback::nil_method("delete")),
                Some(Param::Str(_)) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into String".into())),
                Some(Param::List(_)) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
                Some(other) => return Err(Fallback::no_method_on("delete", other)),
            };
            let root = call.ctx.domain_root_account.id.to_string();
            match h.get("account_id") {
                None | Some(Param::Null | Param::Bool(false)) => root,
                Some(v) if v.text() == Some(root.as_str()) => root,
                // `Account.root_accounts.find(account_id)`
                Some(v) => {
                    let id = api::find::find_id(v.text().unwrap_or_default())?.ok_or(Fallback::NOT_FOUND)?;
                    let row = canvas_db::auth_rows::find_account(pool, id).await.map_err(crate::api::raised::db_err)?;
                    // `root_accounts` keeps deleted ones
                    match row {
                        Some(a) if a.is_root_account() => {
                            web_account = Some(a);
                            id.to_string()
                        }
                        _ => return Err(Fallback::NOT_FOUND),
                    }
                }
            }
        }
    };
    let account = match web_account {
        Some(a) => a,
        None => match resolve_account(&call.ctx, &account_raw).await? {
            Some(a) => a,
            None => return Ok(call.error(ApiError::NotFound)),
        },
    };
    if !web && !account.is_root_account() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Action must be called on a root account." }),
        )));
    }

    let login_map = match call.params.value(if web { "pseudonym" } else { "login" }) {
        Some(Param::Hash(h)) => h,
        _ => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "missing required parameter" }),
            )));
        }
    };
    // `params[:pseudonym].slice(...).blank?`: a key sent empty still counts
    if !RECOGNIZED_LOGIN_KEYS.iter().any(|k| login_map.contains_key(*k)) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "missing required parameter" }),
        )));
    }

    // Resolve optional `authentication_provider_id` against `@domain_root_account`
    let auth_provider = if let Some(raw_ap) = login_map
        .get("authentication_provider_id")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
    {
        let found = find_auth_provider_by_id_or_type(pool, call.ctx.domain_root_account.id, raw_ap)
            .await?;
        let Some(ap) = found else {
            return Ok(call.error(ApiError::NotFound));
        };
        Some(ap)
    } else {
        None
    };

    let perms = pseudonym_perms(
        &call.ctx,
        account.id,
        target_user_id,
        actor_id,
        &account,
        auth_provider.as_ref().and_then(|ap| ap.auth_type.as_deref()),
        None, // new record: no existing sis_user_id yet
        true, // new_record
    )
    .await?;

    // Apply `update_pseudonym_from_params` field-by-field authorization
    let unique_id = if let Some(v) = login_map.get("unique_id") {
        if !perms.update {
            return Ok(call.error(ApiError::Unauthorized));
        }
        v.text().unwrap_or("").to_string()
    } else {
        String::new()
    };

    if auth_provider.is_some() && !perms.update {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let declared_user_type = if let Some(v) = login_map.get("declared_user_type") {
        if !perms.update {
            return Ok(call.error(ApiError::Unauthorized));
        }
        v.text().filter(|s| !s.is_empty()).map(str::to_string)
    } else {
        None
    };

    let sis_user_id = if let Some(v) = login_map.get("sis_user_id") {
        if !perms.manage_sis {
            return Ok(call.error(ApiError::Unauthorized));
        }
        v.text().filter(|s| !s.trim().is_empty()).map(str::to_string)
    } else {
        None
    };

    let integration_id = if let Some(v) = login_map.get("integration_id") {
        if !perms.manage_sis {
            return Ok(call.error(ApiError::Unauthorized));
        }
        v.text().filter(|s| !s.trim().is_empty()).map(str::to_string)
    } else {
        None
    };

    let requested_password = login_map
        .get("password")
        .and_then(Param::text)
        .map(str::to_string);
    if login_map.contains_key("password") {
        if !perms.passwordable {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                model_errors_json(vec![("password", "password can only be set for Canvas authentication".into(), None)]),
            )));
        }
        if !perms.change_password {
            return Ok(call.error(ApiError::Unauthorized));
        }
    }

    let workflow_state = if let Some(v) = login_map.get("workflow_state") {
        let ws = v.text().unwrap_or("");
        if ws != "active" && ws != "suspended" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                model_errors_json(vec![("workflow_state", "invalid workflow_state".into(), None)]),
            )));
        }
        let can_del = if sis_user_id.is_some() {
            perms.manage_sis
        } else {
            perms.update
        };
        if !can_del {
            return Ok(call.error(ApiError::Unauthorized));
        }
        ws.to_string()
    } else {
        "active".to_string()
    };

    // Final `authorized_action(@pseudonym, @current_user, :create)`
    if !perms.create {
        return Ok(call.error(ApiError::Unauthorized));
    }

    // `Pseudonym`'s before_validation callbacks abort on their first error;
    // its validations then collect every error (`render json: @pseudonym.errors`)
    let unique_id_normalized = normalize_unique_id(&unique_id)?;
    // `invalid_email?` reads `Account#email_pseudonyms`, an `attr_accessor`
    // nothing sets for a request: never a `not_email` error here
    let legacy_filter = auth_provider
        .as_ref()
        .is_some_and(|ap| ap.auth_type.as_deref().is_some_and(|t| LEGACY_AUTH_TYPES.contains(&t)));
    if db::exists_pseudonym_unique_id(
        pool,
        account.id,
        &unique_id_normalized,
        auth_provider.as_ref().map(|ap| ap.id),
        legacy_filter,
        None,
    )
    .await
    .map_err(crate::api::raised::db_err)?
    {
        return Ok(model_errors(&call, vec![("unique_id", TAKEN.into(), Some("taken"))]));
    }
    if let Some(ref sis) = sis_user_id
        && db::exists_pseudonym_sis_user_id(pool, account.id, sis, None)
            .await
            .map_err(crate::api::raised::db_err)?
    {
        return Ok(model_errors(&call, vec![("sis_user_id", format!("SIS ID \"{sis}\" is already in use"), Some("taken"))]));
    }
    if let Some(ref iid) = integration_id
        && db::exists_pseudonym_integration_id(pool, account.id, iid, None)
            .await
            .map_err(crate::api::raised::db_err)?
    {
        return Ok(model_errors(&call, vec![("integration_id", format!("Integration ID \"{iid}\" is already in use"), Some("taken"))]));
    }

    let mut errors = Vec::new();
    if let Some(ref dut) = declared_user_type
        && !VALID_DECLARED_USER_TYPES.contains(&dut.as_str())
    {
        errors.push(("declared_user_type", "is not included in the list".to_string(), Some("inclusion")));
    }
    errors.extend(unique_id_errors(&unique_id));
    // Validate password if explicitly given; else generate temporary password
    let (plain_pw, auto_generated) = match requested_password {
        Some(pw) => {
            let confirm = login_map.get("password_confirmation").and_then(Param::text);
            errors.extend(password_errors(&call.ctx, &account, &pw, web, confirm).await?);
            (pw, false)
        }
        None => (friendly_token(20), true),
    };
    if !errors.is_empty() {
        return Ok(model_errors(&call, errors));
    }

    let salt = friendly_token(20);
    let crypted = scrypt_encrypt(&plain_pw, &salt);
    let persistence = authlogic_hex_token();
    let single_access = friendly_token(20);
    let perishable = friendly_token(20);
    let now = call.ctx.clock.now_naive();

    let created = db::insert_pseudonym(
        pool,
        &NewPseudonym {
            user_id: target_user_id,
            account_id: account.id,
            workflow_state: &workflow_state,
            unique_id: &unique_id,
            unique_id_normalized: &unique_id_normalized,
            crypted_password: &crypted,
            password_salt: &salt,
            persistence_token: &persistence,
            single_access_token: &single_access,
            perishable_token: &perishable,
            password_auto_generated: Some(auto_generated),
            sis_user_id: sis_user_id.as_deref(),
            integration_id: integration_id.as_deref(),
            authentication_provider_id: auth_provider.as_ref().map(|ap| ap.id),
            declared_user_type: declared_user_type.as_deref(),
            now,
        },
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    // `after_save :update_account_associations_if_account_changed`
    if let Some(u) = db::find_user(pool, target_user_id)
        .await
        .map_err(crate::api::Fallback::after_write)?
        && u.workflow_state != "creation_pending"
        && u.workflow_state != "deleted"
    {
        let created = db::ensure_user_account_association(pool, account.id, target_user_id, now)
            .await
            .map_err(Fallback::after_write)?;
        // the root account association's `user.update_root_account_ids_later`
        if created
            && canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records")
                .await
                .map_err(Fallback::after_write)?
                .is_none_or(|v| v == "true")
        {
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record("User", target_user_id, "update_root_account_ids")
                    .sender(canvas_jobs::ruby::Sender::SelfObject),
            );
            let default_shard_id = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
            let opts = canvas_jobs::ruby::RubyOptions {
                max_attempts: 5,
                shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
        }
    }

    let sis_allowed = can_read_or_manage_sis(&call.ctx, created.account_id, actor_id).await.map_err(Fallback::after_write)?;
    Ok(call.json(pseudonym_json(&created, sis_allowed)))
}

async fn update_api_action(call: Call, raw_account_id: String, raw_id: String) -> Outcome {
    update_login(&call, Some(raw_account_id), None, raw_id).await
}

async fn update_login(call: &Call, _raw_account_id: Option<String>, web_user_id: Option<String>, raw_id: String) -> Outcome {
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let actor_id = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    if db::user_is_fake_student(pool, actor_id)
        .await
        .map_err(crate::api::raised::db_err)?
    {
        // `reject_student_view_student`: the JSON 401 (the web forms
        // reach here only as JSON)
        if !call.ctx.api {
            return crate::routes::modules::web_unauthorized(call, true);
        }
        return Ok(crate::routes::accounts::unauthorized(call));
    }

    let Some(ps_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(ps) = db::find_pseudonym_active(pool, ps_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(ref wuid) = web_user_id {
        let Some(target_uid) = resolve_user_id(pool, wuid, actor_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if ps.user_id != target_uid {
            return Ok(call.error(ApiError::NotFound));
        }
    }
    let Some(_) = db::find_user(pool, ps.user_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(account) = db::find_account(pool, ps.account_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let param_key = if web_user_id.is_some() { "pseudonym" } else { "login" };
    let login_map = match call.params.value(param_key) {
        Some(Param::Hash(h)) => h,
        _ => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "missing required parameter" }),
            )));
        }
    };

    // Only the API calls allow_self_password_change?. Web forms supply
    // their own confirmation and go through the same change_password right.
    if web_user_id.is_none() && login_map.get("password").and_then(Param::text).is_some() && ps.user_id == actor_id {
        match login_map.get("old_password").and_then(Param::text) {
            None => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    model_errors_json(vec![("old_password", "parameter is required to change your password".into(), None)]),
                )));
            }
            Some(old_pw) => {
                let (ok, _) = verify_pseudonym_password(
                    &ps.crypted_password,
                    &ps.password_salt,
                    ps.sis_ssha.as_deref(),
                    ps.password_auto_generated.unwrap_or(false),
                    old_pw,
                );
                if !ok {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        model_errors_json(vec![("old_password", "parameter is incorrect".into(), None)]),
                    )));
                }
            }
        }
    }

    if !RECOGNIZED_LOGIN_KEYS.iter().any(|k| login_map.contains_key(*k)) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "missing required parameter" }),
        )));
    }

    // Resolve `authentication_provider_id` if non-empty
    let mut resolved_ap: Option<db::AuthProviderRow> = None;
    let mut clear_ap = false;
    if let Some(raw_ap_param) = login_map.get("authentication_provider_id") {
        match raw_ap_param.text().filter(|s| !s.is_empty()) {
            Some(raw_ap) => {
                let Some(ap) =
                    find_auth_provider_by_id_or_type(pool, call.ctx.domain_root_account.id, raw_ap)
                        .await?
                else {
                    return Ok(call.error(ApiError::NotFound));
                };
                resolved_ap = Some(ap);
            }
            None => {
                clear_ap = true;
            }
        }
    }

    let mut cur_ap_id = ps.authentication_provider_id;
    let mut cur_ap_type = ps.authentication_provider_type.clone();
    let mut cur_sis = ps.sis_user_id.clone();

    let override_sis = call
        .params
        .get("override_sis_stickiness")
        .map_or(true, |v| {
            matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "t" | "yes" | "y" | "on")
        });
    let stuck = parse_stuck_sis_fields(ps.stuck_sis_fields.as_deref());
    let can_mod = |field: &str| override_sis || !stuck.contains(field);

    let mut perms = pseudonym_perms(
        &call.ctx,
        account.id,
        ps.user_id,
        actor_id,
        &account,
        cur_ap_type.as_deref(),
        cur_sis.as_deref(),
        false,
    )
    .await?;

    let mut new_unique_id = ps.unique_id.clone();
    if let Some(v) = login_map.get("unique_id") {
        if !perms.update {
            return Ok(call.error(ApiError::Unauthorized));
        }
        if can_mod("unique_id") {
            new_unique_id = v.text().unwrap_or("").to_string();
        }
    }

    if let Some(ref ap) = resolved_ap {
        if !perms.update {
            return Ok(call.error(ApiError::Unauthorized));
        }
        if can_mod("authentication_provider") {
            cur_ap_id = Some(ap.id);
            cur_ap_type = ap.auth_type.clone();
        }
    }

    let mut new_declared = ps.declared_user_type.clone();
    if let Some(v) = login_map.get("declared_user_type") {
        if !perms.update {
            return Ok(call.error(ApiError::Unauthorized));
        }
        if can_mod("declared_user_type") {
            new_declared = v.text().filter(|s| !s.is_empty()).map(str::to_string);
        }
    }

    if let Some(v) = login_map.get("sis_user_id") {
        if !perms.manage_sis {
            return Ok(call.error(ApiError::Unauthorized));
        }
        cur_sis = v.text().filter(|s| !s.trim().is_empty()).map(str::to_string);
    }

    let mut new_integration = ps.integration_id.clone();
    if let Some(v) = login_map.get("integration_id") {
        if !perms.manage_sis {
            return Ok(call.error(ApiError::Unauthorized));
        }
        new_integration = v.text().filter(|s| !s.trim().is_empty()).map(str::to_string);
    }

    // Recompute passwordable/delete if auth_provider or sis_user_id changed
    if resolved_ap.is_some() || login_map.contains_key("sis_user_id") {
        perms = pseudonym_perms(
            &call.ctx,
            account.id,
            ps.user_id,
            actor_id,
            &account,
            cur_ap_type.as_deref(),
            cur_sis.as_deref(),
            false,
        )
        .await?;
    }

    let mut new_pw_plain: Option<String> = None;
    if login_map.contains_key("password") {
        if !perms.passwordable {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                model_errors_json(vec![("password", "password can only be set for Canvas authentication".into(), None)]),
            )));
        }
        if !perms.change_password {
            return Ok(call.error(ApiError::Unauthorized));
        }
        if can_mod("password") {
            new_pw_plain = Some(
                login_map
                    .get("password")
                    .and_then(Param::text)
                    .unwrap_or("")
                    .to_string(),
            );
        }
    }

    let mut new_workflow_state = ps.workflow_state.clone();
    if let Some(v) = login_map.get("workflow_state") {
        let ws = v.text().unwrap_or("");
        if ws != "active" && ws != "suspended" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                model_errors_json(vec![("workflow_state", "invalid workflow_state".into(), None)]),
            )));
        }
        if !perms.delete {
            return Ok(call.error(ApiError::Unauthorized));
        }
        if can_mod("workflow_state") {
            new_workflow_state = ws.to_string();
        }
    }

    if clear_ap {
        if !perms.update {
            return Ok(call.error(ApiError::Unauthorized));
        }
        if cur_ap_id.is_some() {
            cur_ap_id = None;
            cur_ap_type = None;
        }
    }

    // `authorized_action(@pseudonym, @current_user, [:update, :change_password])`
    if !perms.update && !perms.change_password {
        return Ok(call.error(ApiError::Unauthorized));
    }

    // before_validation aborts, then every validation error (see create)
    let new_norm = normalize_unique_id(&new_unique_id)?;
    let legacy_filter = cur_ap_type
        .as_deref()
        .is_some_and(|t| LEGACY_AUTH_TYPES.contains(&t));
    if db::exists_pseudonym_unique_id(
        pool,
        account.id,
        &new_norm,
        cur_ap_id,
        legacy_filter,
        Some(ps.id),
    )
    .await
    .map_err(crate::api::raised::db_err)?
    {
        return Ok(model_errors(&call, vec![("unique_id", TAKEN.into(), Some("taken"))]));
    }
    if let Some(ref sis) = cur_sis
        && db::exists_pseudonym_sis_user_id(pool, account.id, sis, Some(ps.id))
            .await
            .map_err(crate::api::raised::db_err)?
    {
        return Ok(model_errors(&call, vec![("sis_user_id", format!("SIS ID \"{sis}\" is already in use"), Some("taken"))]));
    }
    if let Some(ref iid) = new_integration
        && db::exists_pseudonym_integration_id(pool, account.id, iid, Some(ps.id))
            .await
            .map_err(crate::api::raised::db_err)?
    {
        return Ok(model_errors(&call, vec![("integration_id", format!("Integration ID \"{iid}\" is already in use"), Some("taken"))]));
    }
    let mut errors = Vec::new();
    if let Some(ref dut) = new_declared
        && !VALID_DECLARED_USER_TYPES.contains(&dut.as_str())
    {
        errors.push(("declared_user_type", "is not included in the list".to_string(), Some("inclusion")));
    }
    errors.extend(unique_id_errors(&new_unique_id));
    if let Some(ref pw) = new_pw_plain {
        let confirm = login_map.get("password_confirmation").and_then(Param::text);
        errors.extend(password_errors(&call.ctx, &account, pw, web_user_id.is_some(), confirm).await?);
    }
    if !errors.is_empty() {
        return Ok(model_errors(&call, errors));
    }

    let new_pw_tuple = if let Some(ref pw) = new_pw_plain {
        let salt = friendly_token(20);
        let crypted = scrypt_encrypt(pw, &salt);
        let persistence = authlogic_hex_token();
        Some((crypted, salt, persistence, false))
    } else {
        None
    };

    let now = call.ctx.clock.now_naive();

    // `before_update :audit_log_update`
    if new_workflow_state != ps.workflow_state {
        let audit_action = if new_workflow_state == "suspended" || new_workflow_state == "deleted" {
            Some(new_workflow_state.as_str())
        } else if ps.workflow_state == "suspended" {
            Some("unsuspended")
        } else {
            None
        };
        if let Some(act) = audit_action {
            let killswitch = canvas_db::settings::get(pool, "pseudonym_auditor_killswitch")
                .await
                .ok()
                .flatten();
            if killswitch.as_deref() != Some("true") {
                let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".to_string());
                let pid = std::process::id().to_string();
                let uuid = random_uuid();
                let _ = db::insert_pseudonym_audit(
                    pool,
                    ps.id,
                    ps.account_id,
                    actor_id,
                    act,
                    &hostname,
                    &pid,
                    &uuid,
                    None,
                    now,
                )
                .await;
            }
        }
    }

    let updated = db::update_pseudonym(
        pool,
        ps.id,
        &new_unique_id,
        &new_norm,
        &new_workflow_state,
        cur_sis.as_deref(),
        new_integration.as_deref(),
        cur_ap_id,
        new_declared.as_deref(),
        new_pw_tuple
            .as_ref()
            .map(|(c, s, p, ag)| (c.as_str(), s.as_str(), p.as_str(), *ag)),
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    let sis_allowed = can_read_or_manage_sis(&call.ctx, updated.account_id, actor_id).await.map_err(Fallback::after_write)?;
    Ok(call.json(pseudonym_json(&updated, sis_allowed)))
}

async fn destroy_api_action(call: Call, raw_user_id: String, raw_id: String) -> Outcome {
    destroy_login(&call, raw_user_id, raw_id, true).await
}

async fn destroy_login(call: &Call, raw_user_id: String, raw_id: String, is_api: bool) -> Outcome {
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let actor_id = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let Some(target_user_id) = resolve_user_id(pool, &raw_user_id, actor_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(ps_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(ps) = db::find_pseudonym_active(pool, ps_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ps.user_id != target_user_id {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(account) = db::find_account(pool, ps.account_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let perms = pseudonym_perms(
        &call.ctx,
        account.id,
        ps.user_id,
        actor_id,
        &account,
        ps.authentication_provider_type.as_deref(),
        ps.sis_user_id.as_deref(),
        false,
    )
    .await?;
    if !perms.delete {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let active_count = db::count_active_pseudonyms_for_user(pool, target_user_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    if active_count < 2 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({
                "errors": {
                    "base": [{
                        "attribute": null,
                        "message": "Users must have at least one login",
                        "type": "Users must have at least one login"
                    }]
                }
            }),
        )));
    }

    let now = call.ctx.clock.now_naive();
    let killswitch = canvas_db::settings::get(pool, "pseudonym_auditor_killswitch")
        .await
        .ok()
        .flatten();
    if killswitch.as_deref() != Some("true") {
        let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".to_string());
        let pid = std::process::id().to_string();
        let uuid = random_uuid();
        let _ = db::insert_pseudonym_audit(
            pool,
            ps.id,
            ps.account_id,
            actor_id,
            "deleted",
            &hostname,
            &pid,
            &uuid,
            None,
            now,
        )
        .await;
    }

    let deleted = db::soft_delete_pseudonym(pool, ps.id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    if !is_api {
        let raw = canvas_db::users_rows::row_json(pool, "pseudonyms", deleted.id)
            .await
            .map_err(crate::api::Fallback::after_write)?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let Value::Object(mut m) = serde_json::from_str::<Value>(&raw)
            .map_err(crate::api::Fallback::after_write)?
        else {
            return Err(crate::api::Fallback::AFTER_WRITE);
        };
        for k in ["crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token", "reset_password_token", "sis_ssha"] {
            m.shift_remove(k);
        }
        let stuck: Vec<String> = match m.get("stuck_sis_fields") {
            Some(Value::String(s)) => s.split(',').filter(|f| !f.is_empty()).map(str::to_string).collect(),
            _ => vec![],
        };
        m.insert("stuck_sis_fields".into(), json!(stuck));
        if let Some(Value::String(s)) = m.get("unique_ids") {
            if let Ok(v) = serde_json::from_str::<Value>(s) {
                m.insert("unique_ids".into(), v);
            }
        }
        for v in m.values_mut() {
            if let Value::String(s) = v {
                let b = s.as_bytes();
                if b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' {
                    *s = format!("{}Z", &s[..19]);
                }
            }
        }
        return Ok(call.json(json!({ "pseudonym": m })));
    }
    let sis_allowed = can_read_or_manage_sis(&call.ctx, deleted.account_id, actor_id).await?;
    Ok(call.json(pseudonym_json(&deleted, sis_allowed)))
}

async fn forgot_password_action(call: Call, is_api: bool, wants_json: bool) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    if is_api {
        let Some(login) = &call.ctx.login else {
            return Ok(call.error(ApiError::Unauthenticated));
        };
        let actor_id = login.user.id;
        let actor_ps_acct = match &login.pseudonym {
            Some(p) => p.account_id,
            None => match canvas_db::users::first_login_account(pool, actor_id)
                .await
                .map_err(crate::api::raised::db_err)?
            {
                Some(a) => a,
                None => return Ok(call.error(ApiError::Unauthorized)),
            },
        };
        let allowed = eval_policy(&call.ctx, &[actor_id], &[actor_ps_acct], |p| {
            p.grants(
                p.account(AccountId(actor_ps_acct)),
                Some(UserId(actor_id)),
                "manage_user_logins",
            )
        })
        .await?;
        if !allowed {
            return Ok(call.error(ApiError::Unauthorized));
        }
    }

    let email = if is_api {
        call.params.get("email").map(str::to_string)
    } else {
        call.params
            .get("pseudonym_session[unique_id_forgot]")
            .map(str::to_string)
    };

    let root_id = call.ctx.domain_root_account.id;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|a| a.id);
    let mut trusted_accounts = vec![root_id];
    if let Some(sa) = site_admin_id
        && sa != root_id
    {
        trusted_accounts.push(sa);
    }

    let mut ccs = Vec::new();
    let mut seen_ids = HashSet::new();
    if let Some(ref em) = email
        && !em.trim().is_empty()
    {
        for cc in db::find_active_email_channels_by_path(pool, em)
            .await
            .map_err(crate::api::raised::db_err)?
        {
            if seen_ids.insert(cc.id) {
                ccs.push(cc);
            }
        }
        {
            let norm = normalize_unique_id(em)?;
            for ps in db::find_pseudonyms_in_accounts_by_unique_id(pool, &[root_id], &norm)
                .await
                .map_err(crate::api::raised::db_err)?
            {
                let cc = match db::find_comm_channel_by_path_type(pool, ps.user_id, &ps.unique_id, "email", true)
                    .await
                    .map_err(crate::api::raised::db_err)?
                {
                    Some(c) => Some(c),
                    None => db::find_default_comm_channel_for_user(pool, ps.user_id)
                        .await
                        .map_err(crate::api::raised::db_err)?,
                };
                if let Some(c) = cc
                    && seen_ids.insert(c.id)
                {
                    ccs.push(c);
                }
            }
        }
    }

    // Keep only CCs whose user has an active pseudonym in root_id or trusted_accounts
    let mut matched = Vec::new();
    for cc in ccs {
        let user_pseudonyms = db::list_pseudonyms_for_user(pool, cc.user_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        if let Some(ps) = user_pseudonyms
            .iter()
            .find(|p| trusted_accounts.contains(&p.account_id))
        {
            matched.push((cc, ps.account_id));
        }
    }

    if is_api {
        let actor_id = call.ctx.login.as_ref().expect("checked").user.id;
        for &(_, ps_acct) in &matched {
            let ok = eval_policy(&call.ctx, &[actor_id], &[ps_acct], |p| {
                p.grants(
                    p.account(AccountId(ps_acct)),
                    Some(UserId(actor_id)),
                    "manage_user_logins",
                )
            })
            .await?;
            if !ok {
                return Ok(call.error(ApiError::Unauthorized));
            }
        }
        if matched.is_empty() {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "requested": false }),
            )));
        }
    }

    let now = call.ctx.clock.now_naive();
    let expires_at = now + Duration::hours(2);
    let mut redis = RedisClient::connect(call.ctx.app.test_mode).ok();
    for (cc, _) in &matched {
        let cache_key = format!("recent_password_reset/{}", cc.id);
        let skip = redis
            .as_mut()
            .and_then(|r| r.get(&cache_key).ok().flatten())
            .is_some();
        if !skip {
            let code = random_hex(20);
            let _ = db::update_cc_forgot_password_code(pool, cc.id, &code, expires_at, now).await;
            if let Some(r) = redis.as_mut() {
                let _ = r.setex(&cache_key, 1800, "1");
            }
        }
    }

    // the action never reads the session: no new session id to log
    if !is_api
        && call.ctx.session_cookie.is_none()
        && let Some(rc) = &call.ctx.request_context
    {
        rc.forget_session_id();
    }
    if is_api {
        Ok(call.json(json!({ "requested": true })))
    } else {
        // Web `/forgot_password` responds JSON for Accept JSON/JS or XHR, else redirects to `/login/canvas`
        let is_json = wants_json
            || call.params.get("format") == Some("json")
            || call.params.get("format") == Some("js");
        if is_json {
            Ok(call.json(json!({ "requested": true })))
        } else {
            Ok(redirect::found(&format!("{}/login/canvas", call.origin)))
        }
    }
}

/// `Api::V1::Pseudonym#pseudonym_json` (`lib/api/v1/pseudonym.rb`).
pub fn pseudonym_json(p: &AuthPseudonymRow, include_sis: bool) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("user_id".into(), json!(p.user_id));
    m.insert("account_id".into(), json!(p.account_id));
    m.insert("unique_id".into(), json!(p.unique_id));
    if include_sis {
        m.insert("sis_user_id".into(), json!(p.sis_user_id));
        m.insert("integration_id".into(), json!(p.integration_id));
    }
    m.insert(
        "authentication_provider_id".into(),
        json!(p.authentication_provider_id),
    );
    m.insert("created_at".into(), json!(fmt_time(p.created_at)));
    m.insert("workflow_state".into(), json!(p.workflow_state));
    m.insert("declared_user_type".into(), json!(p.declared_user_type));
    if let Some(ref ap_type) = p.authentication_provider_type {
        m.insert("authentication_provider_type".into(), json!(ap_type));
    }
    Value::Object(m)
}

async fn can_read_or_manage_sis(
    ctx: &crate::Ctx,
    account_id: i64,
    actor_id: i64,
) -> Result<bool, Fallback> {
    eval_policy(ctx, &[actor_id], &[account_id], |p| {
        let acct = p.account(AccountId(account_id));
        p.grants(acct, Some(UserId(actor_id)), "read_sis")
            || p.grants(acct, Some(UserId(actor_id)), "manage_sis")
    })
    .await
}

struct PseudonymPerms {
    create: bool,
    update: bool,
    manage_sis: bool,
    passwordable: bool,
    change_password: bool,
    delete: bool,
}

#[allow(clippy::too_many_arguments)]
async fn pseudonym_perms(
    ctx: &crate::Ctx,
    account_id: i64,
    owner_id: i64,
    actor_id: i64,
    account_row: &AuthAccountRow,
    auth_provider_type: Option<&str>,
    sis_user_id: Option<&str>,
    is_new_record: bool,
) -> Result<PseudonymPerms, Fallback> {
    let pool = ctx.app.db.default_pool();
    let passwordable = match auth_provider_type {
        Some(t) => t == "canvas",
        None => db::account_has_canvas_auth(pool, account_id)
            .await
            .map_err(crate::api::raised::db_err)?,
    };

    let (base_update, has_manage_sis) =
        eval_policy(ctx, &[actor_id, owner_id], &[account_id], |p| {
            let acct = p.account(AccountId(account_id));
            let manage_logins = p.grants(acct, Some(UserId(actor_id)), "manage_user_logins");
            let subset = p.has_subset_of_account_permissions(
                UserId(owner_id),
                Some(UserId(actor_id)),
                AccountId(account_id),
            );
            let can_read_user = p
                .facts
                .users
                .get(&UserId(owner_id))
                .is_some_and(|u| p.grants(u, Some(UserId(actor_id)), "read"));
            let upd = manage_logins && subset && can_read_user;
            let sis = upd && p.grants(acct, Some(UserId(actor_id)), "manage_sis");
            (upd, sis)
        })
        .await?;

    let admins_can_change_pw =
        account_setting_bool(account_row.settings.as_deref(), "admins_can_change_passwords", false);
    let change_password = passwordable
        && (owner_id == actor_id
            || (is_new_record && base_update)
            || (admins_can_change_pw && base_update));
    let delete = if sis_user_id.is_some() {
        has_manage_sis
    } else {
        base_update
    };

    Ok(PseudonymPerms {
        create: base_update,
        update: base_update,
        manage_sis: has_manage_sis,
        passwordable,
        change_password,
        delete,
    })
}

async fn find_auth_provider_by_id_or_type(
    pool: &canvas_db::PgPool,
    account_id: i64,
    raw: &str,
) -> Result<Option<db::AuthProviderRow>, Fallback> {
    const VALID_TYPES: &[&str] = &[
        "apple",
        "canvas",
        "cas",
        "clever",
        "facebook",
        "github",
        "google",
        "ldap",
        "linkedin",
        "microsoft",
        "openid_connect",
        "saml",
        "saml_idp_discovery",
    ];
    if VALID_TYPES.contains(&raw) {
        return db::find_active_auth_provider_by_type(pool, account_id, raw)
            .await
            .map_err(crate::api::raised::db_err);
    }
    let Some(id) = parse_local_id(raw)? else {
        return Ok(None);
    };
    db::find_active_auth_provider_by_id(pool, account_id, id)
        .await
        .map_err(crate::api::raised::db_err)
}

fn parse_stuck_sis_fields(raw: Option<&str>) -> HashSet<String> {
    let mut set = HashSet::new();
    let Some(raw) = raw else {
        return set;
    };
    if let Ok(Yaml::Array(items)) = yaml::decode(raw) {
        for item in items {
            match item {
                Yaml::Str(s) | Yaml::Symbol(s) => {
                    set.insert(s);
                }
                _ => {}
            }
        }
    }
    set
}

async fn password_errors(
    ctx: &crate::Ctx,
    account: &AuthAccountRow,
    password: &str,
    web: bool,
    confirmation: Option<&str>,
) -> Result<Vec<(&'static str, String, Option<&'static str>)>, Fallback> {
    // API actions copy the password into the confirmation field.
    let confirmation = if web { confirmation } else { Some(password) };
    let mut errors = Vec::new();
    if confirmation.is_some_and(|c| c != password) {
        errors.push(("password_confirmation", "doesn't match Password".into(), Some("confirmation")));
    }
    if let Some(messages) = validate_password_policy(ctx, account, password).await? {
        errors.extend(messages.into_iter().map(|e| ("password", e.to_string(), None)));
    }
    if confirmation.is_none_or(|c| c.trim().is_empty()) {
        errors.push(("password_confirmation", "can't be blank".into(), Some("blank")));
    }
    Ok(errors)
}

/// `Canvas::Security::PasswordPolicy.validate` (`lib/canvas/security/password_policy.rb`).
pub(crate) async fn validate_password_policy(
    ctx: &crate::Ctx,
    account: &AuthAccountRow,
    password: &str,
) -> Result<Option<Vec<&'static str>>, Fallback> {
    let mut errs = Vec::new();
    if password.chars().count() > 255 {
        errs.push("too_long");
    }
    let complexity_enabled = eval_policy(ctx, &[], &[account.id], |p| {
        p.feature_enabled(AccountId(account.id), "password_complexity")
    })
    .await?;

    // Check if account has custom `password_policy` hash in settings
    let policy_entries = account.settings.as_deref().and_then(|raw| {
        let (Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) =
            yaml::decode(raw).ok()?
        else {
            return None;
        };
        entries.into_iter().find_map(|(k, v)| {
            if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy") {
                match v {
                    Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => Some(e),
                    _ => None,
                }
            } else {
                None
            }
        })
    });

    let get_pol = |key: &str| -> Option<Yaml> {
        policy_entries.as_ref()?.iter().find_map(|(k, v)| {
            matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key).then(|| v.clone())
        })
    };

    let dictionary = match get_pol("common_passwords_attachment_id") {
        Some(Yaml::Int(n)) => Some(n),
        Some(Yaml::Str(s)) if !s.trim().is_empty() => Some(crate::api::paginate::ruby_to_i(&s)),
        _ => None,
    };
    // `PasswordPolicy.validate` checks runs before the complexity feature flag.
    let repeats = match get_pol("max_repeats") {
        Some(Yaml::Int(n)) => usize::try_from(n).ok(),
        Some(Yaml::Str(s)) => s.parse::<usize>().ok(),
        _ => None,
    };
    if let Some(limit) = repeats {
        let mut last = None;
        let mut run = 0;
        for c in password.chars() {
            run = if last == Some(c) { run + 1 } else { 1 };
            if c != '\n' && run > limit {
                errs.push("repeated");
                break;
            }
            last = Some(c);
        }
    }
    match get_pol("max_sequence") {
        Some(Yaml::Int(n)) if (0..26).contains(&n) => {
            // The Rails sequences are ASCII. A non-ASCII byte cannot match
            // a window in one of these rows in either direction.
            const ROWS: &[&[u8]] = &[b"abcdefghijklmnopqrstuvwxyz", b"`1234567890-=", b"qwertyuiop[]\\", b"asdfghjkl;'", b"zxcvbnm,./"];
            let width = n as usize + 1;
            if password.as_bytes().windows(width).any(|candidate| {
                ROWS.iter().any(|row| row.windows(width).any(|w| w == candidate || w.iter().rev().eq(candidate)))
            }) {
                errs.push("sequence");
            }
        }
        Some(Yaml::Str(_)) => return Err(Fallback::raised("ArgumentError", "comparison of Integer with String failed".into())),
        _ => {}
    }
    let disallow_common = match get_pol("disallow_common_passwords") {
        Some(Yaml::Bool(b)) => b,
        Some(Yaml::Str(s)) => matches!(s.as_str(), "true" | "1"),
        _ => false,
    };
    let default_common = || disallow_common && DEFAULT_COMMON_PASSWORDS.contains(&password.to_ascii_lowercase().as_str());
    if dictionary.is_none() && default_common() {
        errs.push("common");
    }

    if complexity_enabled {
        let min_len = match get_pol("minimum_character_length") {
            Some(Yaml::Int(n)) => n.max(0) as usize,
            Some(Yaml::Str(s)) => s.parse().unwrap_or(8),
            _ => 8,
        };
        if password.chars().count() < min_len {
            errs.push("too_short");
        }
        let req_num = match get_pol("require_number_characters") {
            Some(Yaml::Bool(b)) => b,
            Some(Yaml::Str(s)) => matches!(s.as_str(), "true" | "1"),
            _ => false,
        };
        if req_num && !password.chars().any(|c| c.is_ascii_digit()) {
            errs.push("no_digits");
        }
        let req_sym = match get_pol("require_symbol_characters") {
            Some(Yaml::Bool(b)) => b,
            Some(Yaml::Str(s)) => matches!(s.as_str(), "true" | "1"),
            _ => false,
        };
        if req_sym
            && !password
                .chars()
                .any(|c| "!@#$%^&*()_+-=[]{}|;:'\"<>,.?/".contains(c))
        {
            errs.push("no_symbols");
        }
        if let Some(id) = dictionary
            && dictionary_contains(ctx, account.id, id, password).await?.unwrap_or_else(default_common)
        {
            errs.push("common");
        }
    } else if password.chars().count() < 8 {
        errs.push("too_short");
    }

    if errs.is_empty() {
        Ok(None)
    } else {
        Ok(Some(errs))
    }
}

/// PasswordPolicy.check_password_membership returns nil only when Redis
/// is unavailable. A missing, oversized or corrupt attachment returns false.
async fn dictionary_contains(ctx: &crate::Ctx, account: i64, id: i64, password: &str) -> Result<Option<bool>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + account;
    let key = format!("common_passwords:{{{gid}}}/{id}");
    let Ok(mut redis) = RedisClient::connect(ctx.app.test_mode) else { return Ok(None) };
    let Ok(sample) = redis.cmd(&["SRANDMEMBER", &key]) else { return Ok(None) };
    if sample.into_string().is_none_or(|s| s.trim().is_empty()) {
        let Some(att) = canvas_db::files_store::attachment_by_id(pool, id).await.map_err(crate::api::raised::db_err)?
            .filter(|a| a.file_state.as_deref() != Some("deleted") && a.size.unwrap_or(0) <= 1_048_576)
        else { return Ok(Some(false)) };
        let root = att.root_account_id.unwrap_or(account);
        if !eval_policy(ctx, &[], &[root], |p| p.feature_enabled(AccountId(root), "password_complexity")).await? {
            return Ok(Some(false));
        }
        let Some((path_id, name)) = crate::file_store::resolve_storage_location(pool, &att).await.map_err(crate::api::raised::db_err)? else {
            return Ok(Some(false));
        };
        let store = crate::file_store::LocalStore::from_env(ctx.app.test_mode)?;
        let Ok(bytes) = store.read(path_id, &name) else { return Ok(Some(false)) };
        if att.md5.as_deref().is_some_and(|md5| !md5.is_empty() && md5 != crate::file_store::md5_hex(&bytes)) {
            return Ok(Some(false));
        }
        let text = String::from_utf8(bytes).map_err(|_| Fallback::raised("ArgumentError", "invalid byte sequence in UTF-8".into()))?;
        let words: Vec<_> = text.trim_end_matches('\n').split_terminator('\n').map(str::trim).collect();
        for chunk in words.chunks(10_000) {
            let mut args = vec!["SADD", key.as_str()];
            args.extend_from_slice(chunk);
            if redis.cmd(&args).is_err() {
                return Ok(None);
            }
        }
    }
    Ok(redis.cmd(&["SISMEMBER", &key, password]).ok().and_then(|v| v.into_i64()).map(|n| n == 1))
}

pub(crate) const TAKEN: &str = "ID already in use for this account and authentication provider";

/// `validates :unique_id, format: /\A[[:print:]]+\z/, length: 1..100`.
/// Onigmo's Unicode `[[:print:]]` is `Graph` plus `Space_Separator`: no
/// control, surrogate, unassigned, or non-`Zs` whitespace character.
pub(crate) fn unique_id_errors(unique_id: &str) -> Vec<(&'static str, String, Option<&'static str>)> {
    static PRINT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let print = PRINT.get_or_init(|| regex::Regex::new(r"\A(?:\p{Zs}|[^\p{White_Space}\p{Cc}\p{Cn}])+\z").expect("print class"));
    let mut out = Vec::new();
    if !print.is_match(unique_id) {
        out.push(("unique_id", "is invalid".to_string(), Some("invalid")));
    }
    if unique_id.is_empty() {
        out.push(("unique_id", "is too short (minimum is 1 character)".to_string(), Some("too_short")));
    } else if unique_id.chars().count() > 100 {
        out.push(("unique_id", "is too long (maximum is 100 characters)".to_string(), Some("too_long")));
    }
    out
}

/// `ActiveModel::Errors#as_json` as Canvas renders it: each attribute's
/// errors, in the order they were added, as `{attribute, message, type}`.
/// An error added with a plain string message has that string as its type.
fn model_errors_json(errors: Vec<(&'static str, String, Option<&'static str>)>) -> Value {
    let entries = errors.iter().map(|(attr, msg, kind)| {
        (*attr, msg.as_str(), kind.as_deref().unwrap_or(msg.as_str()))
    }).collect::<Vec<_>>();
    api::error::record_errors(&entries)
}

pub(super) fn model_errors(call: &Call, errors: Vec<(&'static str, String, Option<&'static str>)>) -> Response {
    call.error(ApiError::Json(StatusCode::BAD_REQUEST, model_errors_json(errors)))
}

pub async fn create_profile_web(
    State(app): State<AppState>,
    headers: axum::http::HeaderMap,
    req: Request,
) -> Response {
    create_web(State(app), Path("self".to_string()), headers, req).await
}

pub async fn update_profile_web(
    State(app): State<AppState>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    req: Request,
) -> Response {
    update_web_inner(app, "self".to_string(), id, headers, req).await
}

pub async fn update_user_web(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    req: Request,
) -> Response {
    update_web_inner(app, user_id, id, headers, req).await
}

async fn update_web_inner(
    app: AppState,
    user_id: String,
    id: String,
    headers: axum::http::HeaderMap,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let path = req.uri().path().to_string();
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let html = !super::login::wants_json(&headers, &path);
        let mut res = update_login(&call, None, Some(user_id), id).await?;
        if html && !res.status().is_success() {
            // write-safety: update_login returns HTTP errors only before the audit and update.
            return web_error(&call, &parts, None, res).await;
        }
        if res.status() == StatusCode::NOT_FOUND {
            // write-safety: update_login checks this before writing the audit row.
            return Err(Fallback::NOT_FOUND);
        }
        if res.status() == StatusCode::OK {
            if html {
                let me = call.ctx.login.as_ref().unwrap().user.id;
                res = crate::redirect::found(&format!("{}/about/{me}", call.origin));
            }
            crate::routes::accounts::reports_misc::add_flash_cookie(
                &call,
                &headers,
                &mut res,
                "notice",
                "Account updated!",
            );
        }
        if !xhr {
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            res.headers_mut().insert(
                axum::http::header::PRAGMA,
                axum::http::HeaderValue::from_static("no-cache"),
            );
        }
        Ok(res)
    })
    .await
}

pub async fn destroy_profile_web(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    destroy_web_inner(app, "self".to_string(), id, req).await
}

pub async fn destroy_user_web(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    destroy_web_inner(app, user_id, id, req).await
}

async fn destroy_web_inner(
    app: AppState,
    user_id: String,
    id: String,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = super::login::wants_json(req.headers(), req.uri().path());
    api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let mut res = destroy_login(&call, user_id, id, false).await?;
        if res.status() == StatusCode::NOT_FOUND {
            // write-safety: destroy_login checks this before writing the audit row.
            return Err(Fallback::NOT_FOUND);
        }
        if !wants_json && matches!(res.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            // write-safety: destroy_login checks this before writing the audit row.
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() }));
        }
        if !xhr {
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            res.headers_mut().insert(
                axum::http::header::PRAGMA,
                axum::http::HeaderValue::from_static("no-cache"),
            );
        }
        Ok(res)
    })
    .await
}

// ============================================================================
// Unregistered PseudonymsController web routes:
// - GET /profile/pseudonyms/{new, {id}, {id}/edit}
// - GET /users/{user_id}/pseudonyms/{new, {id}, {id}/edit}
// - GET /pseudonyms/{pseudonym_id}/change_password/{nonce}
// ============================================================================

pub async fn new_web(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, |ctx, parts, _params, origin| {
        no_template_web_action(ctx, parts, origin, false)
    })
    .await
}

pub async fn show_or_edit_web(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, |ctx, parts, _params, origin| {
        no_template_web_action(ctx, parts, origin, true)
    })
    .await
}

async fn no_template_web_action(
    ctx: crate::ctx::Ctx,
    parts: axum::http::request::Parts,
    origin: String,
    reject_student_view: bool,
) -> Outcome {
    use axum::http::{HeaderValue, header};
    use axum::response::IntoResponse;
    let xhr = parts
        .headers
        .get("x-requested-with")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    let wants_json = parts.uri.path().ends_with(".json")
        || xhr
        || parts
            .headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json") && !a.contains("text/html"));
    let Some(login) = ctx.login.as_ref() else {
        if wants_json {
            let mut res = ApiError::Unauthenticated.render(crate::api::Encoding::default());
            if !parts.uri.path().starts_with("/api/") {
                res.headers_mut().remove(header::WWW_AUTHENTICATE);
            }
            return Ok(res);
        }
        let mut res = redirect::found(&format!("{origin}/login"));
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        let key = &ctx.app.cookie_key;
        let now_ts = ctx.clock.now().timestamp();
        let mut sess = super::session_cookie::SessionHash::from_headers_with_expiry(
            key,
            &parts.headers,
            now_ts,
            ctx.session_expire_after,
        );
        let fullpath = parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or_else(|| parts.uri.path());
        sess.set_str("return_to", &format!("{origin}{fullpath}"));
        sess.flash_keep_set("warning", "You must be logged in to access this page");
        let sid = sess.ensure_session_id();
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.load_session_id(&sid);
        }
        let (_, csrf) = super::session_cookie::fresh_csrf_cookie();
        res.headers_mut().append(header::SET_COOKIE, csrf);
        res.headers_mut()
            .append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        return Ok(res);
    };
    if reject_student_view {
        let pool = ctx.app.db.default_pool();
        let is_fake = db::user_is_fake_student(pool, login.user.id)
            .await
            .map_err(crate::api::raised::db_err)?;
        if is_fake {
            if wants_json {
                let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
                let msg = crate::i18n::t(
                    locale.as_str(),
                    "application.errors.student_view_unauthorized",
                    "You cannot access this functionality in student view.",
                    &[],
                );
                let mut res = crate::api::Encoding::default().render(
                    StatusCode::UNAUTHORIZED,
                    json!({ "status": "unauthorized", "errors": [{ "message": msg }] }),
                );
                res.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                return Ok(res);
            }
            let page_req = crate::page::Req::from_parts(ctx.clone(), &parts);
            let shell = crate::page::Shell::load(&page_req).await?;
            let msg = crate::i18n::t(
                shell.locale.as_str(),
                "application.errors.student_view_unauthorized",
                "You cannot access this functionality in student view.",
                &[],
            );
            let mut res = crate::routes::groups_collab::pages::render_unauthorized_message(
                &page_req,
                &shell,
                &parts.headers,
                &msg,
            )
            .await?;
            res.headers_mut().remove(header::PRAGMA);
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            return Ok(res);
        }
    }
    if wants_json {
        let mut res = StatusCode::NO_CONTENT.into_response();
        res.headers_mut().remove(header::CONTENT_TYPE);
        return Ok(super::login_redirect::cache_buster(xhr, res));
    }
    // No HTML template exists for pseudonyms#{show,edit,new}: Rails answers 406 Page Error
    let mut page_req = crate::page::Req::from_parts(ctx.clone(), &parts);
    let shell = crate::page::Shell::load(&page_req).await?;
    crate::page::error_pages::render_not_acceptable(
        &mut page_req,
        Some(&shell),
        &parts.headers,
        crate::page::error_pages::NotFound::default(),
    )
    .await
}

pub async fn confirm_change_password(
    State(app): State<AppState>,
    Path((pseudonym_id, nonce)): Path<(String, String)>,
    req: Request,
) -> Response {
    super::login::run_web(app, req, move |ctx, parts, _params, origin| {
        confirm_change_password_action(ctx, parts, origin, pseudonym_id, nonce)
    })
    .await
}

pub(crate) fn account_password_policy_json(settings: Option<&str>) -> Value {
    let mut map = Map::new();
    map.insert("minimum_character_length".into(), json!("8"));
    map.insert("maximum_login_attempts".into(), json!("10"));
    if let Some(raw) = settings
        && let Ok(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = yaml::decode(raw)
    {
        for (k, v) in entries {
            if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy")
                && let Ok(Value::Object(extra)) = v.as_json()
            {
                map.extend(extra);
            }
        }
    }
    Value::Object(map)
}

async fn confirm_change_password_action(
    ctx: crate::ctx::Ctx,
    parts: axum::http::request::Parts,
    origin: String,
    pseudonym_id_raw: String,
    nonce: String,
) -> Outcome {
    use axum::http::header;
    let pool = ctx.app.db.default_pool();
    let Some(pid) = crate::api::find::find_id(&pseudonym_id_raw)? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(ps) = db::find_pseudonym_by_id(pool, pid)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(user) = db::find_user(pool, ps.user_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Err(Fallback::NOT_FOUND);
    };
    let managed = if let Some(ap_id) = ps.authentication_provider_id {
        match db::find_auth_provider_by_id_any(pool, ap_id)
            .await
            .map_err(crate::api::raised::db_err)?
        {
            Some(ap) => ap.auth_type.as_deref() != Some("canvas"),
            None => false,
        }
    } else if ps.sis_user_id.as_deref().is_some_and(|s| !s.is_empty()) {
        db::account_has_non_canvas_auth(pool, ps.account_id)
            .await
            .map_err(crate::api::raised::db_err)?
    } else {
        false
    };
    let cc = if managed {
        None
    } else {
        db::find_comm_channel_by_confirmation_code(pool, ps.user_id, &nonce)
            .await
            .map_err(crate::api::raised::db_err)?
    };
    let now = ctx.clock.now_naive();
    let redirect_flash = |msg: &str| {
        let key = &ctx.app.cookie_key;
        let now_ts = ctx.clock.now().timestamp();
        let mut sess = super::session_cookie::SessionHash::from_headers_with_expiry(
            key,
            &parts.headers,
            now_ts,
            ctx.session_expire_after,
        );
        let flash = super::session_cookie::marshal_hash(vec![
            ("discard", super::session_cookie::SessionVal::Array(Vec::new())),
            (
                "flashes",
                super::session_cookie::marshal_hash(vec![(
                    "error",
                    super::session_cookie::SessionVal::str_utf8(msg),
                )]),
            ),
        ]);
        sess.set("flash", flash);
        let sid = sess.ensure_session_id();
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.load_session_id(&sid);
        }
        let mut res = redirect::found(&format!("{origin}/login/canvas"));
        let (_, csrf) = super::session_cookie::fresh_csrf_cookie();
        res.headers_mut().append(header::SET_COOKIE, csrf);
        res.headers_mut()
            .append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        let xhr = parts
            .headers
            .get("x-requested-with")
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
        Ok(super::login_redirect::cache_buster(xhr, res))
    };

    let Some(cc) = cc.filter(|c| c.path_type == "email") else {
        let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t(
            locale.as_str(),
            "pseudonyms.errors.cant_change_password",
            "Cannot change the password for that login, or login does not exist",
            &[],
        );
        return redirect_flash(&msg);
    };
    if cc.confirmation_code_expires_at.is_some_and(|exp| exp <= now) {
        let locale = crate::api::locale::infer(&ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(
            &locale,
            "The link you used has expired. Click \"Forgot Password?\" to get a new reset-password link.",
            &[],
        );
        return redirect_flash(&msg);
    }

    let root_row = db::find_account(pool, ctx.domain_root_account.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let root_policy = account_password_policy_json(root_row.as_ref().and_then(|a| a.settings.as_deref()));

    // `@password_pseudonyms`: active pseudonyms whose account allows canvas auth
    let user_pseudonyms = db::list_pseudonyms_for_user(pool, user.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let mut password_policies = Map::new();
    for up in &user_pseudonyms {
        if up.workflow_state != "active" {
            continue;
        }
        let acct = db::find_account(pool, up.account_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        let has_canvas = db::find_active_auth_provider_by_type(pool, up.account_id, "canvas")
            .await
            .map_err(crate::api::raised::db_err)?
            .is_some();
        let has_any_other = db::account_has_non_canvas_auth(pool, up.account_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        if !has_canvas && has_any_other {
            continue;
        }
        let disp = acct
            .as_ref()
            .and_then(|a| a.name.as_deref())
            .filter(|n| !n.is_empty())
            .unwrap_or("Canvas");
        let pol = account_password_policy_json(acct.as_ref().and_then(|a| a.settings.as_deref()));
        password_policies.insert(
            up.id.to_string(),
            json!({
                "pseudonym": {
                    "unique_id": up.unique_id,
                    "account_display_name": disp,
                },
                "policy": pol,
            }),
        );
    }

    let page_req = crate::page::Req::from_parts(ctx.clone(), &parts);
    let shell = match ctx.login {
        Some(_) => crate::page::Shell::load(&page_req).await?,
        None => crate::page::Shell::load_anonymous(&page_req).await?,
    };
    let l = shell.locale.as_str();
    let title = crate::i18n::t(l, "pseudonyms.confirm_change_password.page_title", "Change Password", &[]);
    let loading = crate::page::nav::esc(&crate::i18n::t(
        l,
        "pseudonyms.confirm_change_password.confirm_change_password.loading",
        "Loading...",
        &[],
    ));
    let mut env = Map::new();
    env.insert("PASSWORD_POLICY".into(), root_policy);
    env.insert("PASSWORD_POLICIES".into(), Value::Object(password_policies));
    env.insert(
        "CC".into(),
        json!({
            "confirmation_code": cc.confirmation_code,
            "path": cc.path,
        }),
    );
    env.insert(
        "PSEUDONYM".into(),
        json!({
            "id": ps.id,
            "user_name": user.name,
        }),
    );
    let content = format!(
        "<div id=\"confirm_change_password_mount_point\" style=\"position: fixed; inset:0; display: grid; place-items: center;\">\n  <span>{loading}</span>\n</div>"
    );
    let page = crate::page::Page {
        title: Some(title),
        js_bundles: vec!["change_password"],
        no_headers: true,
        env,
        content,
        ..crate::page::Page::default()
    };
    let mut res = crate::page::render(&page_req, &shell, page).await?;
    let key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    let mut sess = super::session_cookie::SessionHash::from_headers_with_expiry(
        key,
        &parts.headers,
        now_ts,
        ctx.session_expire_after,
    );
    let sid = sess.ensure_session_id();
    if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
        rc.load_session_id(&sid);
    }
    let (_, csrf) = super::session_cookie::fresh_csrf_cookie();
    res.headers_mut().append(header::SET_COOKIE, csrf);
    res.headers_mut()
        .append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    let xhr = parts
        .headers
        .get("x-requested-with")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    Ok(super::login_redirect::cache_buster(xhr, res))
}


/// The login `CommunicationChannel#consider_building_pseudonym` saves when a
/// channel that asked for one becomes active: in `Account.default`, with the
/// user's first active login's password there, or a generated one
/// (`infer_defaults`). Its validations raise `RecordInvalid`.
pub(crate) struct ChannelLogin {
    user_id: i64,
    account_id: i64,
    unique_id: String,
    normalized: String,
    crypted: String,
    salt: String,
    persistence: String,
    single_access: String,
    perishable: String,
    generated: bool,
}

impl ChannelLogin {
    pub(crate) async fn build(pool: &canvas_db::PgPool, user_id: i64, path: &str) -> Result<ChannelLogin, Fallback> {
        let account = canvas_db::accounts::special(pool, "default").await?.ok_or(Fallback::NOT_FOUND)?;
        let normalized = normalize_unique_id(path)?;
        if normalized.is_empty()
            || path.chars().count() > 100
            || db::exists_pseudonym_unique_id(pool, account.id, &normalized, None, true, None).await?
        {
            return Err(Fallback::RECORD_INVALID);
        }
        let old = db::list_pseudonyms_for_user(pool, user_id)
            .await?
            .into_iter()
            .find(|p| p.account_id == account.id && p.workflow_state == "active");
        let generated = old.is_none();
        let (salt, crypted) = match old {
            Some(p) => (p.password_salt, p.crypted_password),
            None => {
                let salt = friendly_token(20);
                let crypted = super::crypto::scrypt_encrypt(&friendly_token(20), &salt);
                (salt, crypted)
            }
        };
        Ok(ChannelLogin {
            user_id,
            account_id: account.id,
            unique_id: path.to_string(),
            normalized,
            crypted,
            salt,
            persistence: authlogic_hex_token(),
            single_access: friendly_token(20),
            perishable: friendly_token(20),
            generated,
        })
    }

    pub(crate) fn account_id(&self) -> i64 {
        self.account_id
    }

    pub(crate) fn new_pseudonym(&self, now: chrono::NaiveDateTime) -> db::NewPseudonym<'_> {
        db::NewPseudonym {
            user_id: self.user_id,
            account_id: self.account_id,
            workflow_state: "active",
            unique_id: &self.unique_id,
            unique_id_normalized: &self.normalized,
            crypted_password: &self.crypted,
            password_salt: &self.salt,
            persistence_token: &self.persistence,
            single_access_token: &self.single_access,
            perishable_token: &self.perishable,
            password_auto_generated: self.generated.then_some(true),
            sis_user_id: None,
            integration_id: None,
            authentication_provider_id: None,
            declared_user_type: None,
            now,
        }
    }
}
