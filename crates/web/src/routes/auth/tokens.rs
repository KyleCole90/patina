//! `TokensController` (`app/controllers/tokens_controller.rb`, `lib/api/v1/token.rb`):
//! - `GET    /api/v1/users/:user_id/user_generated_tokens` (`user_generated_tokens`)
//! - `GET    /api/v1/users/:user_id/tokens/:id` (`show`)
//! - `POST   /api/v1/users/:user_id/tokens` (`create`)
//! - `PUT    /api/v1/users/:user_id/tokens/:id` (`update`)
//! - `DELETE /api/v1/users/:user_id/tokens/:id` (`destroy`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::token as core_token;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccessTokenRow, AuthDeveloperKeyRow, NewAccessToken};
use canvas_policy::ids::{AccountId, UserId};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::auth::crypto::canvas_slug;
use crate::routes::auth::{
    Outcome, account_setting_bool, eval_policy, fmt_time, fmt_time_opt, parse_local_id,
    parse_ruby_datetime, resolve_user_id, user_check_accounts_right,
};

async fn ensure_default_developer_key(call: &Call) -> Result<AuthDeveloperKeyRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some(key) = db::default_developer_key(pool)
        .await
        .map_err(crate::api::raised::db_err)?
    {
        return Ok(key);
    }
    let now = call.ctx.clock.now_naive();
    let api_key = crate::ctx::random_alnum(64);
    let site_admin_uuid = crate::ctx::random_alnum(40);
    let dummy_uuid = crate::ctx::random_alnum(40);
    let id = canvas_db::developer_keys::ensure_default(pool, &api_key, &site_admin_uuid, &dummy_uuid, now)
        .await
        .map_err(Fallback::after_write)?;
    db::find_developer_key(pool, id)
        .await
        .map_err(Fallback::after_write)?
        .ok_or(Fallback::AFTER_WRITE)
}

const MAX_STUDENT_EXPIRATION_DAYS: i64 = 120;

pub async fn user_generated_tokens(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let rq = Rq::of(&req);
    api::serve(app, req, move |call| user_generated_tokens_action(call, rq, user_id)).await
}

pub async fn show(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let rq = Rq::of(&req);
    api::serve(app, req, move |call| show_action(call, rq, user_id, id)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let rq = Rq::of(&req);
    api::serve_json(app, req, move |call| create_action(call, rq, user_id)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let rq = Rq::of(&req);
    api::serve_json(app, req, move |call| update_action(call, rq, user_id, id)).await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let rq = Rq::of(&req);
    api::serve(app, req, move |call| destroy_action(call, rq, user_id, id)).await
}

/// `POST` with `_method` (Rack::MethodOverride, as `$.ajaxJSON` sends a DELETE).
pub async fn method_override(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let rq = Rq::of(&req);
    api::serve(app, req, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("delete") => destroy_action(call, rq, user_id, id).await,
            Some("put") => update_action(call, rq, user_id, id).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

/// `POST /profile/tokens/:id/activate` (`tokens#activate`) outside `/api`:
/// `get_context` uses the current user. Even HTML requests render JSON
/// once the login and token lookup filters pass.
pub async fn activate(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let rq = Rq::of(&req);
    api::serve(app, req, move |call| async move {
        let res = activate_action(call, rq, id, xhr).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

async fn activate_action(call: Call, rq: Rq, raw_id: String, xhr: bool) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let (_current, _logged_in, target_user_id) = match load_token_ctx(&call, "self").await? {
        Ok(ids) => ids,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(token) = find_token_for_user(pool, target_user_id, &raw_id).await?
        .filter(|token| token.workflow_state != "deleted")
    else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx: Some(("User", target_user_id)),
            ..Default::default()
        }));
    };
    if let Some(res) = password_session(&call, &rq).await? {
        return Ok(res);
    }
    if token.workflow_state != "pending" {
        // `render json: errors, status: :bad_request`: the action rendered
        // it, so the after_action `cache_buster` still runs
        let mut res = call.json(json!({ "errors": { "token": ["is already active"] } }));
        *res.status_mut() = axum::http::StatusCode::BAD_REQUEST;
        return Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res));
    }
    // Workflow#persist_workflow_state uses update_attribute and skips validations.
    let default_key_id = db::default_developer_key(pool).await.map_err(crate::api::raised::db_err)?.map(|k| k.id);
    let now = call.ctx.clock.now_naive();
    db::activate_access_token(pool, token.id, now).await.map_err(crate::api::raised::db_err)?;
    let token = find_token_for_user(pool, target_user_id, &token.id.to_string())
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?
        .ok_or(Fallback::AFTER_WRITE)?;
    Ok(call.json(token_json(&token, default_key_id.unwrap_or(-1), None, now)))
}

/// What `require_password_session` needs from the request: the cookies,
/// and `store_location`'s URI (the fullpath of a GET, else the referer).
struct Rq {
    headers: axum::http::HeaderMap,
    return_to: Option<String>,
}

impl Rq {
    fn of(req: &Request) -> Self {
        let return_to = if req.method() == axum::http::Method::GET {
            req.uri().path_and_query().map(|p| p.as_str().to_string())
        } else {
            req.headers().get(axum::http::header::REFERER).and_then(|v| v.to_str().ok()).map(str::to_string)
        };
        Rq { headers: req.headers().clone(), return_to }
    }
}

/// `require_password_session`, the last before_action (after `find_token`):
/// a session that logged in by a remember-me token logs in again.
async fn password_session(call: &Call, rq: &Rq) -> Result<Option<Response>, Fallback> {
    if !call.ctx.session.as_ref().is_some_and(|s| s.used_remember_me_token) {
        return Ok(None);
    }
    let locale = crate::routes::users::profile_api::effective_locale(call).await?;
    let mut res =
        crate::routes::users::password_session_redirect_call(call, &rq.headers, rq.return_to.as_deref(), &locale)?;
    res.extensions_mut().insert(crate::session_sync::Filters::Halted);
    Ok(Some(res))
}

/// Shared `TokensController` before_actions:
/// `require_registered_user`, `get_context`.
async fn load_token_ctx(call: &Call, raw_user_id: &str) -> Result<Result<(i64, i64, i64), Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    if login.user.workflow_state != "registered" {
        // `require_registered_user`'s JSON answer
        return Ok(Err(call.enc.render(
            axum::http::StatusCode::UNAUTHORIZED,
            serde_json::json!({
                "status": "unauthorized",
                "message": "You need to confirm your email address before you can view this page",
            }),
        )));
    }
    let current_user_id = login.user.id;
    let logged_in_user_id = login.real.as_ref().map_or(current_user_id, |r| r.user.id);
    let pool = call.ctx.app.db.default_pool();
    let Some(target_user_id) = resolve_user_id(pool, raw_user_id, current_user_id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    Ok(Ok((current_user_id, logged_in_user_id, target_user_id)))
}

async fn find_token_for_user(
    pool: &canvas_db::PgPool,
    target_user_id: i64,
    raw_id: &str,
) -> Result<Option<AuthAccessTokenRow>, Fallback> {
    if raw_id.len() == 5
        && let Some(t) = db::find_access_token_by_hint_for_user(pool, target_user_id, raw_id)
            .await
            .map_err(crate::api::raised::db_err)?
    {
        return Ok(Some(t));
    }
    if let Some(id) = parse_local_id(raw_id)? {
        return db::find_access_token_by_id_for_user(pool, target_user_id, id)
            .await
            .map_err(crate::api::raised::db_err);
    }
    Ok(None)
}

async fn user_generated_tokens_action(call: Call, rq: Rq, raw_user_id: String) -> Outcome {
    let (current_user_id, _logged_in, target_user_id) = match load_token_ctx(&call, &raw_user_id).await? {
        Ok(ids) => ids,
        Err(res) => return Ok(res),
    };
    if let Some(res) = password_session(&call, &rq).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();

    // `unless @context.grants_right?(@current_user, session, :view_user_generated_access_tokens)`
    let allowed = eval_policy(&call.ctx, &[current_user_id, target_user_id], &[], |p| {
        p.facts
            .users
            .get(&UserId(target_user_id))
            .is_some_and(|u| p.grants(u, Some(UserId(current_user_id)), "view_user_generated_access_tokens"))
    })
    .await?;
    if !allowed {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let default_key = ensure_default_developer_key(&call).await?;

    // `ShardedBookmarkedCollection.build` over one shard is the plain
    // relation, so `Api.paginate` numbers the pages. `per_page` is
    // `params[:per_page]&.to_i || 10`, which `per_page_for` doesn't clamp.
    let per_page = call.params.get("per_page").map_or(10, api::paginate::ruby_to_i);
    // `api_v1_user_generated_tokens_path`: no host
    let base = format!(
        "/api/v1/users/{}/user_generated_tokens",
        crate::routes::pages::json::escape_url_segment(&raw_user_id)
    );
    if per_page < 1 {
        let Some(page) = api::paginate::Page::from_params(&call.params, 0) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        // A negative `LIMIT` raises in Postgres for Rails too
        let offset = i64::try_from((page.current - 1).saturating_mul(i128::from(per_page))).unwrap_or(i64::MIN);
        let rows = db::list_user_generated_tokens_page(pool, target_user_id, default_key.id, Some((per_page, offset)))
            .await
            .map_err(crate::api::raised::db_err)?;
        debug_assert!(rows.is_empty());
        // folio with `per_page` 0: no page count, so no `last`, and `next` always
        let query = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
        let base = if query.is_empty() { format!("{base}?") } else { format!("{base}?{query}&") };
        let n = page.current;
        let mut rels = vec![("current", n), ("next", n + 1)];
        if n > 1 {
            rels.push(("prev", n - 1));
        }
        rels.push(("first", 1));
        let link = rels
            .iter()
            .map(|(r, p)| format!("<{base}page={p}&per_page=0>; rel=\"{r}\""))
            .collect::<Vec<_>>()
            .join(",");
        return Ok(api::with_link(call.json(Value::Array(Vec::new())), &link));
    }
    let tokens = db::list_user_generated_tokens(pool, target_user_id, default_key.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let Some(mut page) = api::paginate::Page::from_params(&call.params, tokens.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    page.per_page = per_page;

    let now = call.ctx.clock.now_naive();
    let json_tokens: Vec<Value> = page.slice(&tokens).iter().map(|t| token_json(t, default_key.id, None, now)).collect();

    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(json_tokens)), &link))
}

async fn show_action(call: Call, rq: Rq, raw_user_id: String, raw_id: String) -> Outcome {
    let (current_user_id, _logged_in, target_user_id) = match load_token_ctx(&call, &raw_user_id).await? {
        Ok(ids) => ids,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(token) = find_token_for_user(pool, target_user_id, &raw_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = password_session(&call, &rq).await? {
        return Ok(res);
    }
    let default_key_id = db::default_developer_key(pool)
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|k| k.id);

    let can_read = token_grants_read(&call.ctx, &token, current_user_id, default_key_id).await?;
    if !can_read {
        return Ok(call.error(ApiError::Unauthorized));
    }
    let now = call.ctx.clock.now_naive();
    Ok(call.json(token_json(
        &token,
        default_key_id.unwrap_or(-1),
        None,
        now,
    )))
}

async fn create_action(call: Call, rq: Rq, raw_user_id: String) -> Outcome {
    let (current_user_id, logged_in_user_id, target_user_id) =
        match load_token_ctx(&call, &raw_user_id).await? {
            Ok(ids) => ids,
            Err(res) => return Ok(res),
        };
    if let Some(res) = password_session(&call, &rq).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();

    let token_param = match call.params.require("token") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(permit_on(&other, target_user_id)),
        Err(e) => return Ok(call.error(e)),
    };
    let Some(purpose_param) = token_param.get("purpose") else {
        return Ok(render_token_error(&call, "token[purpose] is missing"));
    };
    let purpose = purpose_param.text().unwrap_or_default().to_string();

    let default_key = ensure_default_developer_key(&call).await?;

    // Policy check: `@token.grants_right?(logged_in_user, account_session, :create)`
    if !token_grants_create_or_update(&call.ctx, target_user_id, logged_in_user_id).await? {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let now_dt = call.ctx.clock.now();
    let now = now_dt.naive_utc();

    let raw_expires = token_param
        .get("expires_at")
        .and_then(param_as_string)
        .filter(|s| !s.trim().is_empty());

    // Force expiration date for students (`user_has_only_student_enrollments?`)
    let only_student = db::user_has_only_student_enrollments(
        pool,
        call.ctx.domain_root_account.id,
        current_user_id,
    )
    .await
    .map_err(crate::api::raised::db_err)?;

    let mut permanent_expires_at: Option<NaiveDateTime> = None;
    if only_student {
        let Some(ref exp_str) = raw_expires else {
            return Ok(render_token_error(&call, "Expiration date is required"));
        };
        let Some(parsed) = parse_ruby_datetime(exp_str) else {
            return Ok(render_token_error(&call, "Invalid expiration date format"));
        };
        if parsed > now_dt + Duration::days(MAX_STUDENT_EXPIRATION_DAYS) {
            return Ok(render_token_error(
                &call,
                "Expiration date cannot be more than 120 days in the future",
            ));
        }
        permanent_expires_at = Some(parsed.naive_utc());
    } else if let Some(ref exp_str) = raw_expires {
        if let Some(parsed) = parse_ruby_datetime(exp_str) {
            permanent_expires_at = Some(parsed.naive_utc());
        } else {
            // Invalid date parses as nil in Time.zone.parse unless ArgumentError
            permanent_expires_at = None;
        }
    }

    let scopes = token_scopes(token_param.get("scopes"), None);
    if let Some(res) = validation_errors(&call, &purpose, scopes.as_deref(), &default_key)? {
        return Ok(res);
    }

    // AccessToken#set_permanent_expiration keeps the earlier limit on creation.
    if let Some(site_admin) = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
    {
        let site_admin_exp = eval_policy(&call.ctx, &[target_user_id], &[site_admin.id], |p| {
            p.feature_enabled(AccountId(site_admin.id), "site_admin_access_token_expiration")
                && p.grants(p.account(AccountId(site_admin.id)), Some(UserId(target_user_id)), "read")
        })
        .await?;
        if site_admin_exp {
            let seconds = crate::dynamic_settings::find(None)
                .tree("private")
                .get_failsafe(Some(pool), call.ctx.app.test_mode, "site_admin_access_token_expires_in")
                .await
                .and_then(|s| s.parse().ok())
                .unwrap_or(604_800);
            if let Some(limit) = Duration::try_seconds(seconds).and_then(|d| now.checked_add_signed(d)) {
                permanent_expires_at = Some(permanent_expires_at.map_or(limit, |t| t.min(limit)));
            }
        }
    }

    let workflow_state = if target_user_id == logged_in_user_id {
        "active"
    } else {
        "pending"
    };

    let (full_token, crypted_token, token_hint, _refresh, crypted_refresh) =
        mint_token_pair(&call.ctx.app.encryption_keys[0]);

    let expires_at = if default_key.auto_expire_tokens {
        Some(now + Duration::hours(1))
    } else {
        None
    };

    let row = db::insert_access_token(
        pool,
        &NewAccessToken {
            developer_key_id: default_key.id,
            user_id: target_user_id,
            real_user_id: None,
            root_account_id: default_key.root_account_id,
            workflow_state,
            purpose: Some(&purpose),
            crypted_token: &crypted_token,
            token_hint: &token_hint,
            crypted_refresh_token: &crypted_refresh,
            scopes: scopes.as_deref(),
            remember_access: None,
            expires_at,
            permanent_expires_at,
            now,
        },
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(token_json(&row, default_key.id, Some(&full_token), now)))
}

async fn update_action(call: Call, rq: Rq, raw_user_id: String, raw_id: String) -> Outcome {
    let (current_user_id, logged_in_user_id, target_user_id) =
        match load_token_ctx(&call, &raw_user_id).await? {
            Ok(ids) => ids,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();
    let Some(token) = find_token_for_user(pool, target_user_id, &raw_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = password_session(&call, &rq).await? {
        return Ok(res);
    }

    if !token_grants_create_or_update(&call.ctx, target_user_id, logged_in_user_id).await? {
        if current_user_id == target_user_id {
            return Ok(call.error(ApiError::Unauthorized));
        } else {
            return Ok(call.error(ApiError::NotFound));
        }
    }

    let token_param = match call.params.require("token") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(permit_on(&other, target_user_id)),
        Err(e) => return Ok(call.error(e)),
    };
    let default_key = ensure_default_developer_key(&call).await?;
    let now_dt = call.ctx.clock.now();
    let now = now_dt.naive_utc();
    let manually_created = token.developer_key_id == default_key.id;
    let expired = token.permanent_expires_at.is_some_and(|t| t < now);

    let regenerate = token_param
        .get("regenerate")
        .and_then(param_as_bool)
        .unwrap_or(false);

    let has_expires_key = token_param.contains_key("expires_at");
    let new_permanent_expires_at = if has_expires_key {
        token_param
            .get("expires_at")
            .and_then(param_as_string)
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| parse_ruby_datetime(&s))
            .map(|dt| dt.naive_utc())
    } else {
        token.permanent_expires_at
    };

    let mut new_full_token: Option<String> = None;
    let mut new_crypted: Option<String> = None;
    let mut new_hint: Option<String> = None;
    let mut new_expires_at = token.expires_at;
    let mut new_workflow_state = token.workflow_state.clone();

    if regenerate && manually_created {
        if expired && !has_expires_key {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "message": "cannot regenerate an expired token without a new expiration date" } }),
            )));
        }
        let plain = canvas_slug(None, 64);
        let crypted = core_token::hashed(&plain, &call.ctx.app.encryption_keys[0]);
        let hint = plain[..5].to_string();
        new_full_token = Some(plain);
        new_crypted = Some(crypted);
        new_hint = Some(hint);
        if default_key.auto_expire_tokens {
            new_expires_at = Some(now + Duration::hours(1));
        }
        if target_user_id != logged_in_user_id {
            new_workflow_state = "pending".to_string();
        }
    }

    let new_purpose = if let Some(p) = token_param.get("purpose") {
        param_as_string(p)
    } else {
        token.purpose.clone()
    };
    let scopes = token_scopes(token_param.get("scopes"), token.scopes);
    let key = if manually_created {
        default_key.clone()
    } else {
        db::find_developer_key(pool, token.developer_key_id)
            .await
            .map_err(api::raised::db_err)?
            .ok_or(Fallback::NOT_FOUND)?
    };
    if let Some(res) = validation_errors(&call, new_purpose.as_deref().unwrap_or(""), scopes.as_deref(), &key)? {
        return Ok(res);
    }

    let updated = db::update_access_token(
        pool,
        token.id,
        target_user_id,
        new_purpose.as_deref(),
        new_permanent_expires_at,
        new_expires_at,
        scopes.as_deref(),
        &new_workflow_state,
        new_crypted.as_deref(),
        new_hint.as_deref(),
        None,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(token_json(
        &updated,
        default_key.id,
        new_full_token.as_deref(),
        now,
    )))
}

async fn destroy_action(call: Call, rq: Rq, raw_user_id: String, raw_id: String) -> Outcome {
    let (current_user_id, logged_in_user_id, target_user_id) =
        match load_token_ctx(&call, &raw_user_id).await? {
            Ok(ids) => ids,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();
    let Some(token) = find_token_for_user(pool, target_user_id, &raw_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(res) = password_session(&call, &rq).await? {
        return Ok(res);
    }
    let default_key_id = db::default_developer_key(pool)
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|k| k.id)
        .unwrap_or(-1);

    let can_delete = token_grants_delete(&call.ctx, target_user_id, logged_in_user_id).await?;
    if !can_delete {
        if current_user_id == target_user_id {
            return Ok(call.error(ApiError::Unauthorized));
        } else {
            return Ok(call.error(ApiError::NotFound));
        }
    }

    let now = call.ctx.clock.now_naive();
    let deleted = db::soft_delete_access_token(pool, token.id, target_user_id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    Ok(call.json(token_json(&deleted, default_key_id, None, now)))
}

/// Mint a new `(plaintext_token, crypted_token, token_hint, plaintext_refresh, crypted_refresh)`
/// matching `AccessToken#generate_token` and `AccessToken#generate_refresh_token` byte-for-byte.
pub fn mint_token_pair(encryption_key: &str) -> (String, String, String, String, String) {
    let full_token = canvas_slug(None, 64);
    let crypted_token = core_token::hashed(&full_token, encryption_key);
    let token_hint = full_token[..5].to_string();
    let refresh_token = canvas_slug(None, 64);
    let crypted_refresh = core_token::hashed(&refresh_token, encryption_key);
    (
        full_token,
        crypted_token,
        token_hint,
        refresh_token,
        crypted_refresh,
    )
}

/// `Api::V1::Token#token_json` (`lib/api/v1/token.rb`).
pub fn token_json(
    token: &AuthAccessTokenRow,
    default_dev_key_id: i64,
    full_token: Option<&str>,
    now: NaiveDateTime,
) -> Value {
    let manually_created = token.developer_key_id == default_dev_key_id;
    let expired = token.permanent_expires_at.is_some_and(|t| t < now);
    let app_name = token
        .developer_key_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("No App");
    let visible_token: Value = if !manually_created {
        Value::Null
    } else if let Some(ft) = full_token {
        Value::String(ft.to_string())
    } else {
        Value::String(format!("{}...", token.token_hint.as_deref().unwrap_or("")))
    };
    let scopes: Vec<Value> = parse_yaml_string_array(token.scopes.as_deref())
        .into_iter()
        .map(Value::String)
        .collect();

    let mut m = Map::new();
    m.insert("id".into(), json!(token.id));
    m.insert("created_at".into(), json!(fmt_time(token.created_at)));
    m.insert("last_used_at".into(), fmt_time_opt(token.last_used_at));
    m.insert("purpose".into(), json!(token.purpose));
    m.insert("real_user_id".into(), json!(token.real_user_id));
    m.insert("remember_access".into(), json!(token.remember_access));
    m.insert("scopes".into(), Value::Array(scopes));
    m.insert("updated_at".into(), json!(fmt_time(token.updated_at)));
    m.insert("user_id".into(), json!(token.user_id));
    m.insert("workflow_state".into(), json!(token.workflow_state));
    m.insert("app_name".into(), json!(app_name));
    m.insert("visible_token".into(), visible_token);
    m.insert("expires_at".into(), fmt_time_opt(token.permanent_expires_at));
    m.insert(
        "can_manually_regenerate".into(),
        json!(manually_created && !expired),
    );
    Value::Object(m)
}

pub fn parse_yaml_string_array(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    if raw.trim().is_empty() {
        return Vec::new();
    }
    match yaml::decode(raw) {
        Ok(Yaml::Array(items)) => items
            .into_iter()
            .filter_map(|v| match v {
                Yaml::Str(s) => Some(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `AccessToken#set_policy` `:read`.
async fn token_grants_read(
    ctx: &crate::Ctx,
    token: &AuthAccessTokenRow,
    actor_id: i64,
    default_key_id: Option<i64>,
) -> Result<bool, Fallback> {
    let Some(owner_id) = token.user_id else {
        return Ok(false);
    };
    if actor_id == owner_id {
        return Ok(true);
    }
    if default_key_id != Some(token.developer_key_id) {
        return Ok(false);
    }
    eval_policy(ctx, &[actor_id, owner_id], &[], |p| {
        p.facts
            .users
            .get(&UserId(owner_id))
            .is_some_and(|u| p.grants(u, Some(UserId(actor_id)), "view_user_generated_access_tokens"))
    })
    .await
}

/// `AccessToken#set_policy` `:delete`.
async fn token_grants_delete(
    ctx: &crate::Ctx,
    owner_id: i64,
    actor_id: i64,
) -> Result<bool, Fallback> {
    if actor_id == owner_id {
        return Ok(true);
    }
    eval_policy(ctx, &[actor_id, owner_id], &[], |p| {
        user_check_accounts_right(p, owner_id, actor_id, "delete_access_tokens")
    })
    .await
}

/// `AccessToken#set_policy` `:create` / `:update` with `account_session_for_permissions(@domain_root_account)`.
pub async fn token_grants_create_or_update(
    ctx: &crate::Ctx,
    owner_id: i64,
    actor_id: i64,
) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|a| a.id);

    let mut accounts = vec![root_id];
    if let Some(sa) = site_admin_id {
        accounts.push(sa);
    }

    // Check `can_manage_own_access_tokens?(actor)` and admin `create_access_tokens`
    let (can_manage_own, admin_create_grant) = eval_policy(ctx, &[actor_id, owner_id], &accounts, |p| {
        let own_ok = match site_admin_id {
            Some(sa) => {
                !(p.grants(p.account(AccountId(sa)), Some(UserId(actor_id)), "read")
                    && !p.grants(
                        p.account(AccountId(sa)),
                        Some(UserId(actor_id)),
                        "site_admin_self_token_create",
                    ))
            }
            None => true,
        };
        let admin_ok = user_check_accounts_right(p, owner_id, actor_id, "create_access_tokens");
        (own_ok, admin_ok)
    })
    .await?;

    if actor_id == owner_id && !can_manage_own {
        return Ok(false);
    }
    if actor_id == owner_id {
        let root_row = db::find_account(pool, root_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        let settings = root_row.as_ref().and_then(|a| a.settings.as_deref());
        let limit_pat = account_setting_bool(settings, "limit_personal_access_tokens", false);
        let restrict_students =
            account_setting_bool(settings, "restrict_personal_access_tokens_from_students", false);

        let mut self_allowed = true;
        if limit_pat {
            self_allowed = false;
        } else if restrict_students {
            let is_admin = db::has_account_user(pool, root_id, actor_id)
                .await
                .map_err(crate::api::raised::db_err)?;
            if !is_admin {
                let types = db::user_enrollment_types_in_root(pool, root_id, actor_id)
                    .await
                    .map_err(crate::api::raised::db_err)?;
                let only_student_or_observer = types.iter().all(|t| {
                    matches!(
                        t.as_str(),
                        "StudentEnrollment" | "ObserverEnrollment" | "StudentViewEnrollment"
                    )
                });
                if only_student_or_observer {
                    self_allowed = false;
                }
            }
        }
        if self_allowed {
            return Ok(true);
        }
    }
    Ok(admin_create_grant)
}

fn render_token_error(call: &Call, message: &str) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!([{ "message": message }]),
    ))
}

fn param_as_string(p: &Param) -> Option<String> {
    p.text().map(str::to_string)
}

fn param_as_bool(p: &Param) -> Option<bool> {
    match p {
        Param::Bool(b) => Some(*b),
        Param::Str(s) | Param::Num(s) => Some(matches!(
            s.to_ascii_lowercase().as_str(),
            "true" | "1" | "t" | "yes" | "y" | "on"
        )),
        _ => None,
    }
}

/// Also used by OAuth2 to check if a developer key has `tokens_expire_in`.
#[allow(dead_code)]
pub fn dev_key_permanent_expiration(
    key: &AuthDeveloperKeyRow,
    now: DateTime<Utc>,
    public_ttl_minutes: Option<f64>,
) -> Option<NaiveDateTime> {
    if key.is_public_client() {
        let mins = public_ttl_minutes.unwrap_or(120.0);
        let secs = (mins * 60.0) as i64;
        return Some((now + Duration::seconds(secs)).naive_utc());
    }
    None
}

/// `params.require(:token).permit(...)` on a token that isn't a hash.
/// `@context` is the token's user (`get_context`).
fn permit_on(p: &Param, user_id: i64) -> Fallback {
    crate::after_write::note_context("User", user_id);
    Fallback::no_method_on("permit", p)
}

/// Strong parameters permit an array of scalars. An omitted or rejected
/// parameter leaves the column alone. ActiveRecord serializes [] as NULL.
fn token_scopes(param: Option<&Param>, previous: Option<String>) -> Option<String> {
    let Some(Param::List(items)) = param else { return previous };
    if items.iter().any(|p| matches!(p, Param::Hash(_) | Param::List(_))) {
        return previous;
    }
    let scopes: Vec<_> = items.iter()
        .filter(|p| !matches!(p, Param::Null))
        .map(|p| crate::routes::quizzes::common::json_to_yaml(&p.to_json()))
        .collect();
    (!scopes.is_empty()).then(|| yaml::encode(&Yaml::Array(scopes)))
}

fn validation_errors(
    call: &Call,
    purpose: &str,
    scopes: Option<&str>,
    key: &AuthDeveloperKeyRow,
) -> Result<Option<Response>, Fallback> {
    let mut errors = Vec::new();
    if purpose.is_empty() {
        errors.push(("purpose", "is too short (minimum is 1 character)".into(), Some("too_short")));
    } else if purpose.chars().count() > 255 {
        errors.push(("purpose", "is too long (maximum is 255 characters)".into(), Some("too_long")));
    }
    if key.require_scopes && let Some(raw) = scopes {
        let allowed = key.scopes.as_deref().map(api::raised::yaml).transpose()?;
        let allowed = allowed.as_ref().and_then(Yaml::as_array).unwrap_or_default();
        if let Yaml::Array(requested) = api::raised::yaml(raw)?
            && requested.iter().any(|scope| !allowed.contains(scope))
        {
            let message = "requested scopes must match scopes on developer key";
            errors.push(("scopes", message.into(), None));
        }
    }
    Ok((!errors.is_empty()).then(|| super::pseudonyms::model_errors(call, errors)))
}
