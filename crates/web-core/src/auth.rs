//! `AuthenticationMethods#load_user` (`lib/authentication_methods.rb`):
//! InstAccess JWT first, then OAuth access token for API requests, then the
//! session, then masquerading.

use canvas_core::token;
use canvas_db::PgPool;
use canvas_db::access_tokens::{self, AccessToken};
use canvas_db::accounts::{self, Account};
use canvas_db::chrome_counts;
use canvas_db::developer_keys::{self, DeveloperKey};
use canvas_db::feature_flags::ContextRef;
use canvas_db::pseudonyms::{self, Pseudonym};
use canvas_db::users::{self, User};
use canvas_flags::{Env as FlagEnv, EvalError, Target};
use canvas_policy::Policy;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load as load_facts};
use serde_json::json;

use crate::App;
use crate::ctx::{Clock, CtxError};
use crate::policy_flags::PolicyFlags;
use crate::session::Session;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    /// `@current_user`: the masquerade target when masquerading.
    pub user: User,
    /// `@current_pseudonym`. A masquerade target may have none in this account.
    pub pseudonym: Option<Pseudonym>,
    pub source: Source,
    /// The user acting, when it isn't `user`.
    pub real: Option<Real>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The session cookie, or `X-Canvas-Test-Pseudonym` in test mode.
    Session,
    Token(AccessToken),
    /// Verified `InstAccess::Token` (`@authenticated_with_jwt = true`).
    InstAccess,
    /// Verified `CanvasSecurity::ServicesJwt` (`@authenticated_with_jwt = true`).
    ServicesJwt,
}

impl Login {
    /// `@authenticated_with_jwt`.
    pub fn authenticated_with_jwt(&self) -> bool {
        matches!(self.source, Source::InstAccess | Source::ServicesJwt)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Real {
    pub user: User,
    pub pseudonym: Option<Pseudonym>,
}

pub struct Request<'a> {
    pub api: bool,
    /// `request.method` and `request.path`, for token scopes.
    pub method: &'a str,
    pub path: &'a str,
    pub authorization: Option<&'a str>,
    pub query: &'a str,
    pub params: Option<&'a crate::api::Params>,
    pub test_pseudonym: Option<i64>,
    /// The handler ports `invalidate_session` ([`crate::ctx::AllowVoidedSession`]).
    pub allow_voided: bool,
    /// `X-Canvas-Test-Rcs-Host` in test mode: the services JWT secrets are
    /// the test harness's ([`crate::page::services_jwt::Secrets::load`]).
    pub rcs_host: bool,
}

impl Request<'_> {
    fn param(&self, name: &str) -> Option<String> {
        if let Some(params) = self.params {
            return params
                .get(name)
                .map(str::to_string)
                .filter(|v| !v.trim().is_empty());
        }
        form_urlencoded::parse(self.query.as_bytes())
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    }

    /// `token_auth_allowed?` on FilePreviews, MediaObjects and MediaTracks.
    pub fn media_token_allowed(&self) -> bool {
        if !matches!(self.method, "GET" | "HEAD") {
            return false;
        }
        matches!(self.path.trim_matches('/').split('/').collect::<Vec<_>>().as_slice(),
            ["courses" | "users", _, "files", _, "file_preview"]
            | ["media_objects_iframe"] | ["media_objects_iframe" | "media_attachments_iframe", _]
            | ["media_objects" | "media_attachments", _, "redirect"]
            | ["media_objects" | "media_attachments", _, "media_tracks", _])
    }

    /// `AuthenticationMethods.access_token`.
    fn access_token(&self) -> Option<String> {
        match self.authorization.and_then(|a| a.split_once(' ')) {
            Some(("Bearer", tok)) => Some(tok.to_string()),
            _ => self.param("access_token"),
        }
    }
}

fn unauthorized(message: &str) -> CtxError {
    CtxError::Unauthorized {
        body: json!({ "errors": [{ "message": message }] }),
        www_authenticate: true,
    }
}

pub async fn load_user(
    app: &App,
    clock: &Clock,
    root: &Account,
    session: Option<&Session>,
    req: &Request<'_>,
) -> Result<Option<Login>, CtxError> {
    let pool = app.db.default_pool();
    // `load_pseudonym_from_access_token` also runs for `login#session_token`
    // and `oauth2_provider#destroy`
    let session_token = !req.api
        && ((req.method == "GET" && req.path == "/login/session_token")
            || (req.method == "DELETE" && req.path == "/login/oauth2/token"));
    let mut login = match req.access_token().filter(|_| req.api || session_token || req.media_token_allowed()) {
        Some(tok) if session_token => match token_login(app, pool, clock, root, &tok, req).await {
            Ok(l) => Some(l),
            // `AccessTokenError` outside the API
            Err(_) => return Err(CtxError::Unsupported("session_token or oauth2 destroy with a token Rails refuses")),
        },
        Some(tok) => match crate::inst_access::load_login(app, clock, root, &tok).await? {
            Some(l) => Some(l),
            None => match services_jwt_login(app, pool, clock, root, &tok, req.rcs_host).await? {
                Some(l) => Some(l),
                None if !req.api && !file_api_tokens_enabled(app, root.id).await? => {
                    session_login(app, pool, app.test_mode, clock, root, session, req.test_pseudonym).await?
                }
                None => Some(token_login(app, pool, clock, root, &tok, req).await?),
            },
        },
        None => session_login(app, pool, app.test_mode, clock, root, session, req.test_pseudonym).await?,
    };
    finish_session_login(app, clock, root, session, req, login).await
}

/// Applies `user.unavailable?` and masquerading (`as_user_id` /
/// `session[:become_user_id]`) after a session or remember-me login.
pub async fn finish_session_login(
    app: &App,
    clock: &Clock,
    root: &Account,
    session: Option<&Session>,
    req: &Request<'_>,
    mut login: Option<Login>,
) -> Result<Option<Login>, CtxError> {
    if login.as_ref().is_some_and(|l| l.user.unavailable()) {
        login = None;
    }
    let target = req
        .param("as_user_id")
        .filter(|_| req.api)
        .or_else(|| session.and_then(|s| s.become_user_id.clone()));
    match target {
        Some(target) => masquerade(app, clock, root, login, req.api, &target).await,
        None => Ok(login),
    }
}

/// `load_pseudonym_from_jwt`'s `CanvasSecurity::ServicesJwt` half: a
/// wrapped token (canvas-rce-api's callbacks into Canvas). `None` where
/// Rails rescues the decode and moves on to the access token.
async fn services_jwt_login(
    app: &App,
    pool: &PgPool,
    clock: &Clock,
    root: &Account,
    tok: &str,
    rcs_host: bool,
) -> Result<Option<Login>, CtxError> {
    use crate::page::services_jwt::{self as sj, TokenError};
    let secrets = sj::Secrets::load(app.test_mode, rcs_host);
    // `wrapper_token`: `decode_jwt(base64_decode(token), [signing, previous])`
    let mut keys: Vec<Option<&[u8]>> = vec![secrets.signing.as_deref()];
    if let Some(p) = secrets.previous_signing.as_deref() {
        keys.push(Some(p));
    }
    let jwt_keys = crate::security_yml::jwt_encryption_keys().map_err(|f| CtxError::Unsupported(f.0))?;
    keys.extend(jwt_keys.iter().map(|k| Some(k.as_bytes())));
    let now = clock.now().timestamp();
    let Ok(wrapper) = sj::decode_jwt(&sj::ruby_base64_decode(tok), &keys, now) else {
        return Ok(None);
    };
    // `ServicesJwt.decrypt(wrapper_token[:user_token])`
    let Some(serde_json::Value::String(user_token)) = wrapper.get("user_token") else {
        return Ok(None);
    };
    let claims = match sj::decrypt_service(pool, app.test_mode, user_token.as_bytes(), &secrets, now, false)
        .await.map_err(|f| CtxError::Unsupported(f.0))? {
        Ok(c) => c,
        Err(TokenError::Expired | TokenError::Invalid | TokenError::InvalidFormat) => return Ok(None),
        // an exception `load_pseudonym_from_jwt` doesn't rescue: Rails' 500
        Err(TokenError::Raised(class, message)) => {
            return Err(CtxError::Unsupported(crate::api::Fallback::raised(class, message).0));
        }
    };
    let id = jwt_user_id(claims.get("sub"))?;
    let real_id = match claims.get("masq_sub") {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => None,
        masq => Some(jwt_user_id(masq)?),
    };
    // Only verified claims can change the set of visible shards. Keep
    // foreign ids global so a missing shard cannot select a local user.
    let shards = [id.shard(), real_id.map_or(0, |i| i.shard())];
    let scope = app.db.including(&shards).await?;
    let pool = scope.as_ref().map_or(pool, |db| db.default_pool());
    let default = canvas_db::default_shard_id(pool).await?;
    let user = find_global_user(pool, id, default).await?;
    let Some(pseudonym) = pseudonyms::sis_for(pool, user.id, root.id).await? else {
        return Err(unauthorized("Invalid access token."));
    };
    let real = if let Some(id) = real_id {
        let user = find_global_user(pool, id, default).await?;
        Some(Real { pseudonym: pseudonyms::sis_for(pool, user.id, root.id).await?, user })
    } else {
        None
    };
    Ok(Some(Login { user, pseudonym: Some(pseudonym), source: Source::ServicesJwt, real }))
}

fn jwt_user_id(value: Option<&serde_json::Value>) -> Result<canvas_core::id::GlobalId, CtxError> {
    let id = value.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
    id.filter(|id| *id > 0).map(canvas_core::id::GlobalId)
        .ok_or(CtxError::Unsupported(crate::api::Fallback::NOT_FOUND.0))
}

async fn find_global_user(pool: &PgPool, id: canvas_core::id::GlobalId, default: i64) -> Result<User, CtxError> {
    let id = if id.shard() == default { id.local() } else { id.0 };
    users::find(pool, id).await?.ok_or(CtxError::Unsupported(crate::api::Fallback::NOT_FOUND.0))
}

async fn token_login(
    app: &App,
    pool: &PgPool,
    clock: &Clock,
    root: &Account,
    tok: &str,
    req: &Request<'_>,
) -> Result<Login, CtxError> {
    let now = clock.now_naive();
    let hashes: Vec<String> = app
        .encryption_keys
        .iter()
        .map(|k| token::hashed(tok, k))
        .collect();
    let token = access_tokens::find_by_crypted(pool, &hashes)
        .await?
        .ok_or_else(|| unauthorized("Invalid access token."))?;
    if token.permanent_expires_at.is_some_and(|t| t < now) {
        return Err(CtxError::Unauthorized {
            body: json!({ "errors": [{
                "message": "Expired access token.",
                "expired_at": token.permanent_expires_at.map(|t| t.and_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
            }] }),
            www_authenticate: true,
        });
    }
    if token.workflow_state == "deleted" {
        return Err(unauthorized("Revoked access token."));
    }
    // `AccessToken#usable?`; `developer_key_id` is NOT NULL, so the key must exist
    let key = developer_keys::find(pool, token.developer_key_id).await?;
    let Some(key) = key.filter(|k| {
        token.workflow_state != "pending"
            && k.workflow_state == "active"
            && !(k.auto_expire_tokens && token.expires_at.is_some_and(|t| t < now))
            && token.user_id.is_some()
    }) else {
        return Err(unauthorized("Invalid access token."));
    };
    if !authorized_for_account(pool, &key, root).await? {
        return Err(unauthorized("Invalid access token."));
    }

    let user = match token.user_id {
        Some(id) => find_user_on_owning_shard(app, pool, id).await?,
        None => None,
    };
    let real_user = match token.real_user_id {
        Some(id) => find_user_on_owning_shard(app, pool, id).await?,
        None => None,
    };
    let real = match real_user {
        Some(user) => Some(Real {
            pseudonym: pseudonyms::sis_for(pool, user.id, root.id).await?,
            user,
        }),
        None => None,
    };
    let Some(user) = user else {
        return Err(unauthorized("Invalid access token."));
    };
    // a suspended real pseudonym voids the login; otherwise the current one's own state counts
    let pseudonym = pseudonyms::sis_for(pool, user.id, root.id)
        .await?
        .filter(|p| match real.as_ref().and_then(|r| r.pseudonym.as_ref()) {
            Some(real) => !real.suspended(),
            None => !p.suspended(),
        });
    if pseudonym.is_none() {
        return Err(unauthorized("Invalid access token."));
    }
    if key.require_scopes {
        validate_scopes(&token, req, user.id)?;
    }
    access_tokens::touch(pool, &token, now).await?;
    Ok(Login {
        user,
        pseudonym,
        source: Source::Token(token),
        real,
    })
}

/// `AuthenticationMethods#validate_scopes` for a key that requires scopes.
/// A refusal raises `AccessTokenScopeError`, which Rails answers with a 401
/// and an `ErrorReport` row ([`CtxError::ScopeRefused`]).
fn validate_scopes(token: &AccessToken, req: &Request<'_>, user_id: i64) -> Result<(), CtxError> {
    // TokenScopes.api_routes only issues URL scopes under api/v1,
    // api/sis, api/quiz/v1 and file downloads. Neither GraphQL route
    // can pass validate_scopes, even with an optional format suffix.
    if matches!(req.path, "/api/graphql" | "/api/graphql.json") {
        return Err(CtxError::ScopeRefused { user_id });
    }
    if req.path == "/login/oauth2/token" {
        return Ok(());
    }
    let method = if req.method.eq_ignore_ascii_case("HEAD") { "GET".to_string() } else { req.method.to_ascii_uppercase() };
    let prefix = format!("url:{method}|");
    if let Some(raw) = &token.scopes {
        use canvas_core::yaml::Value;
        let scopes = crate::api::raised::yaml(raw).map_err(|e| CtxError::Unsupported(e.0))?;
        if let Value::Array(items) = scopes {
            for item in items {
                if let Value::Str(scope) = item
                    && let Some(pattern) = scope.strip_prefix(&prefix)
                    && scope_matches(pattern.rsplit('|').next().unwrap_or_default(), req.path)
                {
                    return Ok(());
                }
            }
        }
    }
    Err(CtxError::ScopeRefused { user_id })
}

/// AccessToken#url_scopes_for_method, including optional groups, glob
/// parameters, preview aliases and the optional format suffix.
fn scope_matches(pattern: &str, path: &str) -> bool {
    static PARAM: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[:*][^/)]+").unwrap());
    let pattern = PARAM.replace_all(pattern, |m: &regex::Captures<'_>| {
        if m[0].starts_with(':') { "[^/]+" } else { ".+" }
    });
    let pattern = pattern.replace('(', "(?:").replace(')', ")?")
        .replace("/download", r"/(?:download|preview)(?:\.:type)?");
    regex::Regex::new(&format!(r"^{pattern}(?:\.[^/]+)?$")).is_ok_and(|re| re.is_match(path))
}

/// `DeveloperKey#authorized_for_account?` for the domain root account. Rails
/// may use the request's context account for an account-owned key; with no
/// route context here, the domain root account stands in.
async fn authorized_for_account(
    pool: &PgPool,
    key: &DeveloperKey,
    root: &Account,
) -> Result<bool, CtxError> {
    let site_admin = accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let binding = developer_keys::binding_state(pool, key, site_admin, &[root.id]).await?;
    Ok(binding.as_deref() == Some("on")
        && key.workflow_state == "active"
        && key.account_id.is_none_or(|a| a == root.id))
}

async fn find_user_on_owning_shard(
    app: &App,
    pool: &PgPool,
    id: i64,
) -> Result<Option<User>, CtxError> {
    let shard = canvas_core::id::GlobalId(id).shard();
    if shard > 0
        && let Some(scoped) = app.db.including(&[shard]).await?
    {
        return Ok(users::find(scoped.default_pool(), id).await?);
    }
    Ok(users::find(pool, id).await?)
}

async fn session_login(
    app: &App,
    pool: &PgPool,
    test_mode: bool,
    clock: &Clock,
    root: &Account,
    session: Option<&Session>,
    test_pseudonym: Option<i64>,
) -> Result<Option<Login>, CtxError> {
    let pseudonym = match (test_pseudonym, session.and_then(|s| s.credentials.as_ref())) {
        // the test header stands in for a logged-in session record, as the
        // Rails test mode's PseudonymSession#record does, unchecked
        (Some(id), _) => {
            let shard = canvas_core::id::GlobalId(id).shard();
            if shard > 0
                && let Some(scoped) = app.db.including(&[shard]).await?
            {
                pseudonyms::find(scoped.default_pool(), id).await?
            } else {
                pseudonyms::find(pool, id).await?
            }
        }
        (None, Some((id, persistence))) => match pseudonyms::find(pool, id.local()).await? {
            Some(p)
                if p.persistence_token == *persistence
                    && works_for_account(pool, &p, root).await? =>
            {
                Some(p)
            }
            _ => None,
        },
        (None, None) => match session.and_then(|s| s.persistence_token.as_deref()) {
            Some(persistence) => match pseudonyms::find_by_persistence_token(pool, persistence).await? {
                Some(p) if works_for_account(pool, &p, root).await? => Some(p),
                _ => None,
            },
            None => None,
        },
    };
    let Some(pseudonym) = pseudonym else {
        return Ok(None);
    };
    let Some(user) = find_user_on_owning_shard(app, pool, pseudonym.user_id).await? else {
        return Ok(None);
    };
    if let Some(session) = session {
        // CAS and OIDC single logout use the same invalidation as
        // last_logged_out. Redis failures are a miss (failsafe: nil).
        let expired = session.slo_keys.as_deref().is_some_and(|keys| {
            if keys.is_empty() {
                return false;
            }
            let mut redis = crate::routes::auth::redis_client::RedisClient::connect(test_mode).ok();
            keys.iter().any(|k| redis.as_mut().is_some_and(|r| r.get(k).ok().flatten().is_some()))
        });
        // a session refreshed before the user's last explicit logout is void
        // (`invalidate_session`): the cookie's whole seconds against the
        // logout's microseconds; a logout time in the future is ignored
        if expired || pseudonym.suspended() || user.last_logged_out.is_some_and(|out| {
            out <= clock.now_naive() && chrono::DateTime::from_timestamp(session.refreshed_at, 0)
                .is_some_and(|refreshed| refreshed.naive_utc() < out)
        })
        {
            // Authlogic set `last_request_at` while finding the session,
            // before Canvas voids it.
            if test_pseudonym.is_none() {
                pseudonyms::touch_last_request_at(pool, pseudonym.id, clock.now_naive()).await?;
            }
            return Err(CtxError::VoidedSession);
        }
    }
    // Authlogic's `validate_magic_states`: only an `active?` record logs in
    if pseudonym.workflow_state != "active" {
        return Ok(None);
    }
    if test_pseudonym.is_none() {
        pseudonyms::touch_last_request_at(pool, pseudonym.id, clock.now_naive()).await?;
    }
    Ok(Some(Login {
        user,
        pseudonym: Some(pseudonym),
        source: Source::Session,
        real: None,
    }))
}

/// Whether a session pseudonym may log in under this domain root account:
/// its own account, or one the root trusts, which in open-source Canvas is
/// only site admin (`Account#trusted_account_ids`). Stricter than OSS Rails,
/// whose `Pseudonym#works_for_account?` is always true and which never asks
/// for session logins, so a cookie can't cross tenants once sharding or a
/// multi-tenant plugin makes that possible.
async fn works_for_account(pool: &PgPool, p: &Pseudonym, root: &Account) -> Result<bool, CtxError> {
    if p.account_id == root.id {
        return Ok(true);
    }
    let site_admin = accounts::special(pool, "site_admin").await?.map(|a| a.id);
    Ok(site_admin == Some(p.account_id) && site_admin != Some(root.id))
}

async fn file_api_tokens_enabled(app: &App, root_id: i64) -> Result<bool, CtxError> {
    let pool = app.db.default_pool();
    let Some(site) = accounts::special(pool, "site_admin").await? else { return Ok(false) };
    let env = FlagEnv {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site.id),
        domain_root_account_id: Some(root_id),
        local: app.test_mode,
    };
    let target = Target::account(&env, site.id).await.map_err(eval_to_ctx)?;
    env.feature_enabled(&target, "enable_file_access_with_api_tokens").await.map_err(eval_to_ctx)
}

fn eval_to_ctx(e: EvalError) -> CtxError {
    match e {
        EvalError::Db(db) => CtxError::Db(db),
    }
}

/// `User#can_masquerade?(masquerader, @domain_root_account)` plus the
/// `SisPseudonym.for(target, root, type: :implicit, require_sis: false)` row.
pub async fn can_masquerade_with_pseudonym(
    app: &App,
    clock: &Clock,
    root_id: i64,
    target_id: i64,
    masquerader_id: i64,
) -> Result<(bool, Option<Pseudonym>), EvalError> {
    let pool = app.db.default_pool();
    let target_pseudonym = pseudonyms::sis_for(pool, target_id, root_id).await?;
    if target_id == masquerader_id {
        return Ok((true, target_pseudonym));
    }
    let (target_prefs, has_student_view) = chrome_counts::fake_student_facts(pool, target_id).await?;
    if has_student_view && Settings::parse(target_prefs.as_deref()).truthy("fake_student") {
        return Ok((true, target_pseudonym));
    }
    if target_pseudonym.is_none() {
        return Ok((false, None));
    }
    let site_admin_id = accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let mut scope_accounts = vec![AccountId(root_id)];
    if let Some(sa) = site_admin_id {
        scope_accounts.push(AccountId(sa));
    }
    let facts = load_facts(
        pool,
        &Scope {
            users: vec![UserId(masquerader_id), UserId(target_id)],
            accounts: scope_accounts,
            courses: vec![],
        },
    )
    .await?;
    let Some(root_acc) = facts.accounts.get(&AccountId(root_id)) else {
        return Ok((false, None));
    };
    let env = FlagEnv {
        pool,
        registry: &app.flags,
        site_admin_id,
        domain_root_account_id: Some(root_id),
        local: app.test_mode,
    };
    let now = clock.now_naive();
    let can_become = PolicyFlags::new(&app.flags)
        .settle(&env, |flags| {
            Policy::new(&facts, flags, now).grants(root_acc, Some(UserId(masquerader_id)), "become_user")
        })
        .await?;
    if !can_become {
        return Ok((false, None));
    }
    let check_course_admin = match Target::load(&env, ContextRef::Account(root_id))
        .await?
    {
        Some(root_target) => env
            .feature_enabled(&root_target, "course_admin_role_masquerade_permission_check")
            .await?,
        None => false,
    };
    let allowed = PolicyFlags::new(&app.flags)
        .settle(&env, |flags| {
            let p = Policy::new(&facts, flags, now);
            let me = Some(UserId(masquerader_id));
            let tid = UserId(target_id);
            let acc = AccountId(root_id);
            (!check_course_admin || p.includes_subset_of_course_admin_permissions(tid, me, acc))
                && p.has_subset_of_account_permissions_for_masquerade(tid, me, acc)
        })
        .await?;
    Ok((allowed, if allowed { target_pseudonym } else { None }))
}

/// `User#can_masquerade?(masquerader, @domain_root_account)` for route handlers.
pub async fn can_masquerade(
    ctx: &crate::Ctx,
    target_id: i64,
    masquerader_id: i64,
) -> Result<bool, crate::api::Fallback> {
    let (allowed, _) = can_masquerade_with_pseudonym(
        &ctx.app,
        &ctx.clock,
        ctx.domain_root_account.id,
        target_id,
        masquerader_id,
    )
    .await
    .map_err(crate::api::raised::db_err)?;
    Ok(allowed)
}

/// `as_user_id` (API) or `session[:become_user_id]`.
async fn masquerade(
    app: &App,
    clock: &Clock,
    root: &Account,
    login: Option<Login>,
    api: bool,
    target: &str,
) -> Result<Option<Login>, CtxError> {
    // `api_find(User, as_user_id)`: SIS-style ids, and `self` for the token's user
    let current = login.as_ref().map(|l| l.user.id);
    let found = crate::api::find::user_id(app.db.default_pool(), root.id, current, target).await?;
    let target = match found {
        Some(id) => users::find(app.db.default_pool(), id).await?,
        None => None,
    };
    let invalid = || CtxError::Unauthorized {
        body: json!({ "errors": "Invalid as_user_id" }),
        www_authenticate: false,
    };
    let Some(target) = target else {
        return if api { Err(invalid()) } else { Ok(login) };
    };
    if let Some(l) = login.as_ref().filter(|l| l.real.is_some()) {
        return if l.user.id == target.id {
            Ok(login)
        } else {
            Err(CtxError::Unauthorized {
                body: json!({ "errors": "Cannot change masquerade" }),
                www_authenticate: false,
            })
        };
    }
    // with nobody logged in there is nobody to masquerade as someone else
    let Some(login) = login else {
        return if api { Err(invalid()) } else { Ok(None) };
    };
    if login.user.id == target.id {
        // `can_masquerade?` is true for oneself, so a session sets
        // `@real_current_user` to the same user (`X-Canvas-Real-User-Id`)
        if api {
            return Ok(Some(login));
        }
        let real = Real { user: login.user.clone(), pseudonym: login.pseudonym.clone() };
        return Ok(Some(Login { real: Some(real), ..login }));
    }
    let pool = app.db.default_pool();
    let (allowed, target_pseudonym) =
        can_masquerade_with_pseudonym(app, clock, root.id, target.id, login.user.id).await.map_err(eval_to_ctx)?;
    if allowed {
        return Ok(Some(Login {
            user: target,
            pseudonym: target_pseudonym,
            source: login.source,
            real: Some(Real {
                user: login.user,
                pseudonym: login.pseudonym,
            }),
        }));
    }
    if !api {
        return Ok(Some(login));
    }
    if target.unavailable() {
        // the error names `merged_into_user_id` when the user may read it
        let Some(merged) = canvas_db::auth_rows::user_merged_into(pool, target.id).await? else {
            return Err(invalid());
        };
        // `user.grants_right?(@current_user, :read)`
        let site_admin_id = accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let mut scope_accounts = vec![AccountId(root.id)];
        scope_accounts.extend(site_admin_id.map(AccountId));
        let facts = load_facts(
            pool,
            &Scope {
                users: vec![UserId(login.user.id), UserId(target.id), UserId(merged)],
                accounts: scope_accounts,
                courses: vec![],
            },
        )
        .await?;
        let env = FlagEnv {
            pool,
            registry: &app.flags,
            site_admin_id,
            domain_root_account_id: Some(root.id),
            local: app.test_mode,
        };
        let now = clock.now_naive();
        let can_read = PolicyFlags::new(&app.flags)
            .settle(&env, |flags| {
                let p = Policy::new(&facts, flags, now);
                let me = Some(UserId(login.user.id));
                let tid = UserId(target.id);
                facts.users.get(&tid).is_some_and(|t| p.grants(t, me, "read"))
                    // `check_accounts`: a merged user with no associations or
                    // logins left asks the active user it was merged into
                    || (!facts.user_accounts.iter().any(|(u, _, _)| *u == tid)
                        && p.pseudonyms_of(tid).next().is_none()
                        && facts.users.get(&UserId(merged)).is_some_and(|m| !m.deleted)
                        && ["manage_students", "manage_user_logins"].iter().any(|r| {
                            crate::routes::auth::user_check_accounts_right(&p, merged, login.user.id, r)
                        }))
            })
            .await
            .map_err(eval_to_ctx)?;
        if !can_read {
            return Err(invalid());
        }
        return Err(CtxError::Unauthorized {
            body: json!({ "errors": "Invalid as_user_id", "merged_into_user_id": merged }),
            www_authenticate: false,
        });
    }
    Err(invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Params;

    #[test]
    fn access_token_reads_bearer_query_form_and_json() {
        let form = Params::from_query("").with_form(b"user_id=2&access_token=1~bodytok");
        let req = Request {
            api: true,
            method: "GET",
            path: "/api/v1/users/self",
            authorization: None,
            query: "",
            params: Some(&form),
            test_pseudonym: None,
            rcs_host: false,
            allow_voided: false,
        };
        assert_eq!(req.access_token().as_deref(), Some("1~bodytok"));

        let req_bearer = Request {
            authorization: Some("Bearer 1~headertok"),
            ..req
        };
        assert_eq!(req_bearer.access_token().as_deref(), Some("1~headertok"));

        let both = Params::from_query("access_token=1~querytok").with_form(b"access_token=1~bodytok");
        let req_both = Request {
            api: true,
            method: "GET",
            path: "/api/v1/users/self",
            authorization: None,
            query: "access_token=1~querytok",
            params: Some(&both),
            test_pseudonym: None,
            rcs_host: false,
            allow_voided: false,
        };
        assert_eq!(req_both.access_token().as_deref(), Some("1~querytok"));

        let blank = Params::from_query("").with_form(b"access_token=%20");
        let req_blank = Request {
            api: true,
            method: "GET",
            path: "/api/v1/users/self",
            authorization: None,
            query: "",
            params: Some(&blank),
            test_pseudonym: None,
            rcs_host: false,
            allow_voided: false,
        };
        assert_eq!(req_blank.access_token(), None);

        let body = serde_json::json!({"access_token": "1~jsontok", "as_user_id": "42"});
        let json_params = Params::from_query("").with_json(body.as_object().unwrap().clone());
        let req_json = Request {
            api: true,
            method: "GET",
            path: "/api/v1/users/self",
            authorization: None,
            query: "",
            params: Some(&json_params),
            test_pseudonym: None,
            rcs_host: false,
            allow_voided: false,
        };
        assert_eq!(req_json.access_token().as_deref(), Some("1~jsontok"));
        assert_eq!(req_json.param("as_user_id").as_deref(), Some("42"));
    }

    #[test]
    fn scope_patterns_match_like_url_scopes_for_method() {
        let quizzes = "/api/v1/courses/:course_id/quizzes";
        assert!(scope_matches(quizzes, "/api/v1/courses/5/quizzes"));
        assert!(scope_matches(quizzes, "/api/v1/courses/5/quizzes.json"));
        assert!(!scope_matches(quizzes, "/api/v1/courses/5/quizzes/1"));
        assert!(!scope_matches("/api/v1/courses/:id", "/api/v1/courses/"));
        assert!(scope_matches("/api/v1/files/:id/download", "/api/v1/files/1/preview"));
        assert!(scope_matches("/api/v1/courses(/:id)", "/api/v1/courses"));
        assert!(scope_matches("/files/*path", "/files/a/b"));
    }
}

/// `User#fake_student?`: a Student View user, for whom
/// `not_fake_student_user` (locale, browser_locale) is the real user.
pub async fn is_fake_student(pool: &canvas_db::PgPool, user_id: i64) -> Result<bool, crate::api::Fallback> {
    let (prefs, has_student_view) = chrome_counts::fake_student_facts(pool, user_id).await?;
    Ok(has_student_view && Settings::parse(prefs.as_deref()).truthy("fake_student"))
}
