//! `JwtsController#create` (`POST /api/v1/jwts`) and
//! `InstAccessTokensController#create` (`POST /api/v1/inst_access_tokens`).

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::auth::Source;
use crate::page::services_jwt as sj;
use crate::policy_flags::PolicyFlags;

/// `JwtsController#create` (`POST /api/v1/jwts`).
pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    let domain = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost")
        .to_string();
    api::serve_json(app, req, move |call| create_action(call, domain)).await
}

/// `InstAccessTokensController#create` (`POST /api/v1/inst_access_tokens`).
pub async fn inst_access_token_create(State(app): State<AppState>, req: Request) -> Response {
    let domain = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost")
        .to_string();
    api::serve_json(app, req, move |call| inst_access_create_action(call, domain)).await
}

async fn create_action(call: Call, domain: String) -> Result<Response, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    if matches!(login.source, Source::ServicesJwt | Source::InstAccess) {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "error": "cannot generate a JWT when authorized by a JWT" }),
        )));
    }
    if login.pseudonym.is_none() {
        return Ok(call.error(ApiError::Unauthenticated));
    }

    let pool = call.ctx.app.db.default_pool();

    // `before_action :require_access_token` and `:validate_requested_audience`
    let requested_audience: Option<Vec<String>> = match call.params.value("audience") {
        None | Some(Param::Null) => None,
        Some(other) => {
            let dk_id = match &login.source {
                Source::Token(t) => t.developer_key_id,
                _ => {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::UNAUTHORIZED,
                        json!({ "errors": { "jwt": "unauthorized" } }),
                    )));
                }
            };
            let aud_str = match other {
                Param::Str(s) => s.as_str(),
                _ => return Err(Fallback::no_method_on("split", other)),
            };
            let auds: Vec<String> = aud_str.split_whitespace().map(str::to_string).collect();
            let allowed = canvas_db::developer_keys::allowed_audiences(pool, dk_id)
                .await
                .map_err(api::raised::db_err)?;
            if !auds.iter().all(|a| allowed.iter().any(|x| x == a)) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "error": "invalid_target",
                        "error_description": "The requested audience is not permitted for this client",
                    }),
                )));
            }
            Some(auds)
        }
    };

    // Parse `workflows` param
    let workflows_val = call.params.value("workflows");
    let workflows_list: Option<Vec<String>> = match workflows_val {
        Some(Param::List(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Param::Str(s) => out.push(s.clone()),
                    Param::Num(n) => out.push(n.clone()),
                    Param::Bool(b) => out.push(b.to_string()),
                    other => return Err(Fallback::no_method_on("to_sym", other)),
                }
            }
            Some(out)
        }
        _ => None,
    };

    let requires_context = workflows_list
        .as_ref()
        .is_some_and(|ws| ws.iter().any(|w| matches!(w.as_str(), "rich_content" | "scone" | "autopilot")));
    let symmetric = workflows_list
        .as_ref()
        .is_some_and(|ws| ws.iter().any(|w| w == "rich_content"));
    let encrypt = if requested_audience.is_some() {
        false
    } else {
        match call.params.value("canvas_audience") {
            None | Some(Param::Null) => true,
            Some(v) => param_to_bool(v),
        }
    };

    // `before_action :require_authorized_context`
    let context: Option<(String, i64)> = if requires_context {
        let context_type = non_blank_param(call.params.value("context_type"));
        let context_id = non_blank_param(call.params.value("context_id"));
        let context_uuid = non_blank_param(call.params.value("context_uuid"));

        let Some(ct_raw) = context_type else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "Missing context_type parameter." }),
            )));
        };
        if context_id.is_none() && context_uuid.is_none() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "Missing context_id or context_uuid parameter." }),
            )));
        }
        if context_id.is_some() && context_uuid.is_some() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "Should provide context_id or context_uuid parameters, but not both." }),
            )));
        }
        let canon = if ct_raw.eq_ignore_ascii_case("course") {
            "Course"
        } else if ct_raw.eq_ignore_ascii_case("user") {
            "User"
        } else if ct_raw.eq_ignore_ascii_case("account") {
            "Account"
        } else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "Invalid context_type parameter." }),
            )));
        };
        let cid = if let Some(raw_id) = context_id {
            let Some(id) = crate::api::find::find_id(&raw_id)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let exists = canvas_db::user_content_store::context_exists(pool, canon, id)
                .await
                .map_err(api::raised::db_err)?;
            if !exists {
                return Ok(call.error(ApiError::NotFound));
            }
            id
        } else {
            let uuid = context_uuid.unwrap();
            let Some(id) = canvas_db::developer_keys::find_context_id_by_uuid(pool, canon, &uuid)
                .await
                .map_err(api::raised::db_err)?
            else {
                return Ok(call.error(ApiError::NotFound));
            };
            id
        };

        let allowed = context_grants(&call, canon, cid, login.user.id, "read").await?;
        if !allowed {
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({
                    "status": "unauthorized",
                    "errors": [{ "message": "user not authorized to perform that action" }]
                }),
            )));
        }
        Some((canon.to_string(), cid))
    } else {
        None
    };

    // Build payload (`CanvasSecurity::ServicesJwt.for_user`)
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let base = crate::session_sync::global_base(pool).await.map_err(api::raised::db_err)?;
    let me = login.user.id;
    let user_uuid = canvas_db::users_rows::user_uuid(pool, me)
        .await
        .map_err(api::raised::db_err)?;
    let root_account_uuid = canvas_db::accounts::uuid(pool, call.ctx.domain_root_account.id)
        .await
        .map_err(api::raised::db_err)?;

    let mut claims = Map::new();
    claims.insert("sub".into(), json!(base + me));
    claims.insert("user_uuid".into(), json!(user_uuid));
    claims.insert("domain".into(), json!(domain));
    if let Some(real) = &login.real {
        claims.insert("masq_sub".into(), json!(base + real.user.id));
    }
    if let Some(ws) = &workflows_list
        && !ws.is_empty()
    {
        claims.insert("workflows".into(), json!(ws));
        let mut state = Map::new();
        for w in ws {
            match w.as_str() {
                "rich_content" => {
                    let (usage_rights, can_upload, can_create_pages) =
                        rich_content_state(&call, site_admin, me, context.as_ref()).await?;
                    state.insert("usage_rights_required".into(), json!(usage_rights));
                    state.insert("can_upload_files".into(), json!(can_upload));
                    state.insert("can_create_pages".into(), json!(can_create_pages));
                }
                "ui" => {
                    let high_contrast = match Target::load(&flag_env, ContextRef::User(me))
                        .await
                        .map_err(api::raised::db_err)?
                    {
                        Some(t) => flag_env
                            .feature_enabled(&t, "high_contrast")
                            .await
                            .map_err(api::raised::db_err)?,
                        None => false,
                    };
                    state.insert("use_high_contrast".into(), json!(high_contrast));
                }
                "scone" => {
                    if let Some((ct, cid)) = &context
                        && ct == "Course"
                    {
                        let can_manage = context_grants(&call, "Course", *cid, me, "manage").await?;
                        state.insert("can_manage_course".into(), json!(can_manage));
                    }
                }
                "autopilot" => {
                    if let Some((ct, cid)) = &context
                        && ct == "Account"
                    {
                        for perm in [
                            "manage_rules_view",
                            "manage_rules_add",
                            "manage_rules_edit",
                            "manage_rules_delete",
                        ] {
                            let ok = context_grants(&call, "Account", *cid, me, perm).await?;
                            state.insert(perm.into(), json!(ok));
                        }
                    }
                }
                _ => {}
            }
        }
        if !state.is_empty() {
            claims.insert("workflow_state".into(), Value::Object(state));
        }
    }
    if let Some((ct, cid)) = &context {
        claims.insert("context_type".into(), json!(ct));
        claims.insert("context_id".into(), json!(cid.to_string()));
    }
    if let Some(auds) = requested_audience {
        claims.insert("aud".into(), json!(auds));
    }
    if let Some(ra_uuid) = root_account_uuid {
        claims.insert("root_account_uuid".into(), json!(ra_uuid));
    }

    if symmetric && !encrypt {
        return Err(Fallback::raised(
            "ArgumentError",
            "Cannot generate a symmetric, non-encrypted JWT".into(),
        ));
    }

    let now = call.ctx.clock.now().timestamp();
    let mut payload = Map::new();
    payload.insert("iss".into(), json!("Canvas"));
    payload.insert("aud".into(), json!(["Instructure"]));
    payload.insert("exp".into(), json!(now + 3600));
    payload.insert("nbf".into(), json!(now - 30));
    payload.insert("iat".into(), json!(now));
    payload.insert("jti".into(), json!(sj::random_uuid_v4()));
    payload.extend(claims);
    let payload_val = Value::Object(payload);

    let secrets = sj::Secrets::load(call.ctx.app.test_mode, call.ctx.rcs_host.is_some());
    let environment = crate::dynamic_settings::rails_env(call.ctx.app.test_mode);

    let token = if !encrypt {
        if let Some((priv_key, kid)) = load_present_jwk(pool, call.ctx.app.test_mode).await? {
            let jws = crate::inst_access::sign_rs256_jws(&payload_val, &priv_key, kid.as_deref())
                .map_err(|e| Fallback::raised("OpenSSL::PKey::RSAError", e.to_string()))?;
            sj::encode_unencrypted_jws(&jws)
        } else {
            let key = crate::security_yml::jwt_encryption_key()?;
            let jws = sj::sign_hs256_jws(&payload_val, key.as_bytes());
            sj::encode_unencrypted_jws(&jws)
        }
    } else if symmetric {
        let (Some(signing), Some(encryption)) = (secrets.signing.as_deref(), secrets.encryption.as_deref()) else {
            return Ok(call.error(ApiError::Status(StatusCode::UNAUTHORIZED)));
        };
        let Ok(enc_32) = <&[u8; 32]>::try_from(encryption) else {
            return Err(Fallback::raised("ArgumentError", "key must be 32 bytes".into()));
        };
        sj::encode_services_jwt(&payload_val, signing, enc_32, Some(&environment))
    } else {
        let present = load_present_jwk(pool, call.ctx.app.test_mode).await?;
        let (Some((priv_key, kid)), Some(encryption)) = (present, secrets.encryption.as_deref()) else {
            return Ok(call.error(ApiError::Status(StatusCode::UNAUTHORIZED)));
        };
        let Ok(enc_32) = <&[u8; 32]>::try_from(encryption) else {
            return Err(Fallback::raised("ArgumentError", "key must be 32 bytes".into()));
        };
        let jws = crate::inst_access::sign_rs256_jws(&payload_val, &priv_key, kid.as_deref())
            .map_err(|e| Fallback::raised("OpenSSL::PKey::RSAError", e.to_string()))?;
        sj::encrypt_jws_to_services_jwt(&jws, enc_32, Some(&environment))
    };

    Ok(call.json(json!({ "token": token })))
}

async fn inst_access_create_action(call: Call, domain: String) -> Result<Response, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    if matches!(login.source, Source::ServicesJwt | Source::InstAccess) {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "error": "cannot generate a JWT when authorized by a JWT" }),
        )));
    }
    if login.pseudonym.is_none() {
        return Ok(call.error(ApiError::Unauthenticated));
    }

    // `InstAccessTokensController::ADDITIONAL_CREATE_REQUEST_COST = 200`
    crate::throttle::increment_request_cost(200.0);

    let pool = call.ctx.app.db.default_pool();
    let base = crate::session_sync::global_base(pool).await.map_err(api::raised::db_err)?;
    let user_uuid = canvas_db::users_rows::user_uuid(pool, login.user.id)
        .await
        .map_err(api::raised::db_err)?
        .unwrap_or_default();
    let account_uuid = canvas_db::accounts::uuid(pool, call.ctx.domain_root_account.id)
        .await
        .map_err(api::raised::db_err)?
        .unwrap_or_default();
    let real_user_uuid = match &login.real {
        Some(r) => canvas_db::users_rows::user_uuid(pool, r.user.id)
            .await
            .map_err(api::raised::db_err)?,
        None => None,
    };
    let real_user_shard_id = match &login.real {
        Some(_) => canvas_db::users_rows::default_shard_id(pool)
            .await
            .map_err(api::raised::db_err)?,
        None => None,
    };
    let unencrypted = call.params.value("unencrypted").is_some_and(param_to_bool)
        && crate::dynamic_settings::rails_env(call.ctx.app.test_mode) == "development";

    let params = crate::inst_access::MintParams {
        user_uuid: &user_uuid,
        account_uuid: &account_uuid,
        canvas_domain: &domain,
        real_user_uuid: real_user_uuid.as_deref(),
        real_user_shard_id,
        user_global_id: base + login.user.id,
        real_user_global_id: login.real.as_ref().map(|r| base + r.user.id),
        region: None,
        now: call.ctx.clock.now().timestamp(),
        unencrypted,
    };

    match crate::inst_access::mint_token(Some(pool), call.ctx.app.test_mode, &params).await {
        Ok(token) => Ok(call.enc.render(StatusCode::CREATED, json!({ "token": token }))),
        Err(crate::inst_access::MintError::Config(msg)) => {
            Err(Fallback::raised("InstAccess::ConfigError", msg.into()))
        }
        Err(crate::inst_access::MintError::Argument(msg)) => {
            Err(Fallback::raised("ArgumentError", msg.into()))
        }
    }
}

async fn load_present_jwk(
    pool: &canvas_db::PgPool,
    test_mode: bool,
) -> Result<Option<(rsa::RsaPrivateKey, Option<String>)>, Fallback> {
    let raw = crate::dynamic_settings::find(Some("services-jwt"))
        .tree("store")
        .fetch(Some(pool), test_mode, "jwk-present.json", None)
        .await
        .map_err(|e| Fallback::raised("StandardError", format!("{e:?}")))?;
    let Some(raw) = raw.filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    let Value::Object(jwk) = serde_json::from_str::<Value>(&raw)
        .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?
    else {
        return Ok(None);
    };
    Ok(sj::parse_private_rsa_jwk(&jwk))
}

async fn context_grants(
    call: &Call,
    context_type: &str,
    context_id: i64,
    user_id: i64,
    right: &str,
) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut scope = Scope {
        users: vec![UserId(user_id)],
        ..Default::default()
    };
    match context_type {
        "Course" => scope.courses.push(CourseId(context_id)),
        "Account" => scope.accounts.push(AccountId(context_id)),
        "User" => scope.users.push(UserId(context_id)),
        _ => return Ok(false),
    }
    let facts = load(pool, &scope).await.map_err(api::raised::db_err)?;
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let now = call.ctx.clock.now_naive();
    PolicyFlags::new(&call.ctx.app.flags)
        .settle(&flag_env, |flags| {
            let p = Policy::new(&facts, flags, now);
            match context_type {
                "Course" => facts
                    .courses
                    .get(&CourseId(context_id))
                    .is_some_and(|c| p.grants(c, Some(UserId(user_id)), right)),
                "Account" => facts
                    .accounts
                    .get(&AccountId(context_id))
                    .is_some_and(|a| p.grants(a, Some(UserId(user_id)), right)),
                "User" => facts
                    .users
                    .get(&UserId(context_id))
                    .is_some_and(|u| p.grants(u, Some(UserId(user_id)), right)),
                _ => false,
            }
        })
        .await
        .map_err(api::raised::db_err)
}

fn non_blank_param(p: Option<&Param>) -> Option<String> {
    match p {
        None | Some(Param::Null) | Some(Param::Bool(false)) => None,
        Some(Param::Str(s)) if s.trim().is_empty() => None,
        Some(Param::Str(s)) => Some(s.clone()),
        Some(Param::Num(n)) => Some(n.clone()),
        Some(Param::Bool(true)) => Some("true".into()),
        Some(Param::List(l)) if l.is_empty() => None,
        Some(Param::Hash(h)) if h.is_empty() => None,
        Some(other) => Some(format!("{other:?}")),
    }
}

fn param_to_bool(p: &Param) -> bool {
    match p {
        Param::Bool(b) => *b,
        Param::Str(s) => matches!(s.as_str(), "true" | "1" | "t" | "T" | "TRUE" | "on" | "ON" | "yes" | "YES"),
        Param::Num(n) => n == "1",
        _ => false,
    }
}

/// The `rich_content` workflow's `usage_rights_required`, `can_upload_files`
/// and `can_create_pages` for the token's context.
async fn rich_content_state(
    call: &Call,
    site_admin: i64,
    me: i64,
    context: Option<&(String, i64)>,
) -> Result<(bool, bool, bool), Fallback> {
    use canvas_policy::files_facts::{FileContext, FilesScope, load_files};
    let Some((t, id)) = context else {
        return Ok((false, false, false));
    };
    let ctx = &call.ctx;
    let root = ctx.domain_root_account.id;
    let (usage_rights, can_create_pages) = if t == "User" {
        (false, false)
    } else {
        let asset = format!("{}_{id}", t.to_ascii_lowercase());
        let (_, _, u, c) =
            crate::page::rce::rich_content_context(ctx, root, site_admin, me, Some(&asset))
                .await?;
        (u, c)
    };
    let pool = ctx.app.db.default_pool();
    let fc = FileContext::parse(Some(t), Some(*id));
    let mut scope = FilesScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(root)],
        ..FilesScope::default()
    };
    match fc {
        FileContext::Course(c) => scope.courses.push(c),
        FileContext::Group(g) => scope.groups.push(g),
        FileContext::Account(a) => scope.accounts.push(a),
        FileContext::User(u) => scope.users.push(u),
        _ => {}
    }
    let facts = load_files(pool, &scope)
        .await
        .map_err(api::raised::db_err)?;
    let flag_env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root),
        local: ctx.app.test_mode,
    };
    let now = ctx.clock.now_naive();
    let can_upload = PolicyFlags::new(&ctx.app.flags)
        .settle(&flag_env, |flags| {
            Policy::new(&facts, flags, now).file_context_grants(
                fc,
                Some(UserId(me)),
                "manage_files_add",
            )
        })
        .await
        .map_err(api::raised::db_err)?;
    Ok((usage_rights, can_upload, can_create_pages))
}
