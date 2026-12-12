//! Route group `dev-keys` (rust/docs/route-groups.md): `DeveloperKeysController`,
//! `DeveloperKeyAccountBindingsController#create_or_update` and
//! `ScopesApiController#index`. LTI keys (a registration or tool
//! configuration) and the HTML page stay on Rails.

pub(crate) mod input;
pub(crate) mod json;
pub(crate) mod lti_config;
pub(crate) mod scopes;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post, put};
use canvas_core::id::GlobalId;
use canvas_db::PgPool;
use canvas_db::dev_keys_store::{self as store, AccountRow, Key, Owner};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::{Value, json};

use self::input::{Attrs, Submitted};
use self::json::{Lti, Opts, key_json};
use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    let accounts = "/api/v1/accounts/{account_id}";
    Router::new()
        .route(&format!("{accounts}/developer_keys"), ported(get(index).post(create)))
        .route(&format!("{accounts}/developer_keys.json"), ported(get(index).post(create)))
        .route(&format!("{accounts}/developer_keys/lookup_utids"), ported(get(lookup_utids)))
        .route(
            &format!("{accounts}/developer_keys/{{developer_key_id}}/developer_key_account_bindings"),
            ported(post(bind)),
        )
        .route("/api/v1/developer_keys/{id}", ported(put(update).delete(destroy)))
        .route(&format!("{accounts}/scopes"), ported(get(scopes_index)))
        .route("/accounts/{account_id}/developer_keys/{key_id}", ported(get(developer_keys_html)))
}

async fn developer_keys_html(
    State(app): State<AppState>,
    Path((account_id, _key_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    super::context_pages::developer_keys(State(app), Path(account_id), req).await
}

type Outcome = Result<Response, Fallback>;

macro_rules! handler {
    ($name:ident, $serve:ident, $action:ident) => {
        async fn $name(
            State(app): State<AppState>,
            Path(params): Path<Vec<(String, String)>>,
            req: Request,
        ) -> Response {
            api::$serve(app, req, move |call| async move {
                // ApplicationController's `require_user`
                if call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).is_none() {
                    return Ok(call.error(ApiError::Unauthenticated));
                }
                let e = Env::new(&call).await?;
                $action(&e, params).await
            })
            .await
        }
    };
}

handler!(index, serve, index_action);
handler!(create, serve_json, create_action);
handler!(update, serve_json, update_action);
handler!(destroy, serve, destroy_action);
handler!(lookup_utids, serve, lookup_utids_action);
handler!(bind, serve_json, bind_action);
handler!(scopes_index, serve, scopes_action);

/// What every action reads first.
struct Env<'a> {
    call: &'a Call,
    pool: &'a PgPool,
    site_admin: i64,
    shard: i64,
}

impl<'a> Env<'a> {
    async fn new(call: &'a Call) -> Result<Env<'a>, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let shard = canvas_db::default_shard_id(pool).await?;
        Ok(Env { call, pool, site_admin, shard })
    }

    /// `@current_user`; `require_user` already ran.
    fn user(&self) -> i64 {
        self.call.ctx.login.as_ref().expect("require_user").user.id
    }

    fn render(&self, e: ApiError) -> Outcome {
        Ok(self.call.error(e))
    }

    /// `api_find(Account.active, raw)`.
    async fn account(&self, raw: &str) -> Result<Option<AccountRow>, Fallback> {
        let id = match raw {
            "self" => self.call.ctx.domain_root_account.id,
            "site_admin" => self.site_admin,
            "default" => crate::site_admin::default_id(&self.call.ctx).await?,
            raw => self.local_id(raw)?,
        };
        Ok(store::account(self.pool, id).await?.filter(|a| a.workflow_state != "deleted"))
    }

    /// A numeric or `shard~id` param on the default shard.
    fn local_id(&self, raw: &str) -> Result<i64, Fallback> {
        if let Some(none) = crate::api::find::no_row(raw) {
            return Ok(none);
        }
        let id = GlobalId::parse(raw).ok_or(Fallback("api_find with a non-numeric id"))?;
        if id.shard() != 0 && id.shard() != self.shard {
            return Ok(id.0);
        }
        Ok(id.local())
    }

    /// `account.grants_right?(@current_user, right)`.
    async fn grants(&self, account: i64, right: &'static str) -> Result<bool, Fallback> {
        let me = self.user();
        let scope = Scope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(account), AccountId(self.site_admin)],
            courses: vec![],
        };
        let facts = load(self.pool, &scope).await?;
        let target = facts.accounts.get(&AccountId(account)).ok_or(Fallback("account facts"))?;
        let env = FlagEnv {
            pool: self.pool,
            registry: &self.call.ctx.app.flags,
            site_admin_id: Some(self.site_admin),
            domain_root_account_id: Some(self.call.ctx.domain_root_account.id),
            local: self.call.ctx.app.test_mode,
        };
        let now = self.call.ctx.clock.now_naive();
        let granted = PolicyFlags::new(&self.call.ctx.app.flags)
            .settle(&env, |flags| Policy::new(&facts, flags, now).grants(target, Some(UserId(me)), right))
            .await?;
        Ok(granted)
    }

    /// `Account.site_admin.feature_enabled?(flag)`.
    async fn site_admin_flag(&self, flag: &str) -> Result<bool, Fallback> {
        self.account_flag(self.site_admin, flag).await
    }

    async fn account_flag(&self, account_id: i64, flag: &str) -> Result<bool, Fallback> {
        let env = FlagEnv {
            pool: self.pool,
            registry: &self.call.ctx.app.flags,
            site_admin_id: Some(self.site_admin),
            domain_root_account_id: Some(self.call.ctx.domain_root_account.id),
            local: self.call.ctx.app.test_mode,
        };
        let target = Target::account(&env, account_id).await?;
        Ok(env.feature_enabled(&target, flag).await?)
    }

    /// `require_context_with_permission(account, :manage_developer_keys)`'s
    /// `render_json_unauthorized`, or `None` when granted.
    async fn require(&self, account: i64, right: &'static str) -> Result<Option<ApiError>, Fallback> {
        Ok(match self.grants(account, right).await? {
            true => None,
            false => Some(json_unauthorized()),
        })
    }

    /// `read_only_mode?` for `account_context`.
    async fn read_only(&self, account_context: &AccountRow) -> Result<bool, Fallback> {
        Ok(resolved_root(account_context) == self.site_admin
            && self.site_admin_flag("modify_site_admin_developer_keys_permission").await?
            && !self.grants(self.site_admin, "modify_site_admin_developer_keys").await?)
    }

    /// `DeveloperKey.default(create_if_missing: true)`'s id.
    async fn default_key(&self) -> Result<i64, Fallback> {
        let id = canvas_db::settings::get(self.pool, "User-Generated_developer_key_id").await?;
        if let Some(id) = id.and_then(|v| v.parse().ok())
            && store::find(self.pool, id).await?.is_some()
        {
            return Ok(id);
        }
        let now = self.call.ctx.clock.now_naive();
        let api_key = crate::ctx::random_alnum(64);
        let site_admin_uuid = crate::ctx::random_alnum(40);
        let dummy_uuid = crate::ctx::random_alnum(40);
        canvas_db::developer_keys::ensure_default(self.pool, &api_key, &site_admin_uuid, &dummy_uuid, now)
            .await
            .map_err(crate::api::raised::db_err)
    }

    async fn opts(&self, context: &AccountRow, inherited: bool, include_tool_config: bool) -> Result<Opts, Fallback> {
        let checks = canvas_db::settings::get(self.pool, "dev_key_test_cluster_checks_enabled").await?;
        Ok(Opts {
            context: context.id,
            context_is_root: is_root(context),
            inherited,
            include_tool_config,
            test_cluster_checks: checks.is_some_and(|v| !input::blank(&v)),
            shard: self.shard,
        })
    }

    /// `developer_key_json` for each key, with `account_binding_for(context)`.
    async fn keys_json(&self, keys: &[Key], context: &AccountRow, opts: &Opts) -> Result<Value, Fallback> {
        let mut chain = store::account_chain(self.pool, context.id).await?;
        chain.reverse();
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let binding = store::binding_for(self.pool, k, self.site_admin, &chain).await?;
            let lti = self.lti_parts(k, context, opts).await?;
            out.push(key_json(k, binding.as_ref(), opts, lti)?);
        }
        Ok(Value::Array(out))
    }

    /// The key's LTI associations, as `developer_key_json` reads them. An
    /// overlay, a manual configuration, or a registration with no
    /// configuration (Rails raises) falls back.
    async fn lti_parts(&self, k: &Key, context: &AccountRow, opts: &Opts) -> Result<Lti, Fallback> {
        use canvas_db::dev_keys_lti as dkl;
        let ims = dkl::ims_for_key(self.pool, k.id).await?;
        if ims.len() > 1 {
            return Err(Fallback("LTI developer key several ims registrations"));
        }
        let ims = ims.into_iter().next();
        let reg = match k.lti_registration_id {
            Some(id) => Some(dkl::registration(self.pool, id).await?.ok_or(Fallback("LTI developer key registration row"))?),
            None => None,
        };
        let registration_workflow_state = if k.is_lti_key && self.account_flag(resolved_root(context), "lti_deactivate_registrations").await? {
            Some(reg.as_ref().map_or(Value::Null, |r| json!(r.workflow_state)))
        } else {
            None
        };
        let mut lti = Lti {
            registration_workflow_state,
            tool_configuration: Value::Null,
            ims_registration: Value::Null,
            has_ims_registration: ims.is_some(),
        };
        if !opts.include_tool_config {
            return Ok(lti);
        }
        // `Lti::Registration#canvas_configuration(context:)`: its own IMS registration
        let registration_config = |id: i64| async move {
            let r = dkl::registration(self.pool, id).await?.ok_or(Fallback("LTI developer key registration row"))?;
            if r.has_overlays {
                return Err(Fallback("LTI developer key overlay"));
            }
            let mut rows = dkl::ims_for_registration(self.pool, id).await?;
            if rows.len() > 1 {
                return Err(Fallback("LTI developer key several ims registrations"));
            }
            match rows.pop() {
                Some(row) => Ok((row.id, lti_config::from_internal(lti_config::internal_lti_configuration(&row)?)?)),
                None => match dkl::manual_configuration(self.pool, id).await? {
                    Some(c) => Ok((0, lti_config::from_internal(lti_config::manual_internal_lti_configuration(&c))?)),
                    None => Err(Fallback("LTI developer key registration without configuration")),
                },
            }
        };
        if let Some(id) = k.lti_registration_id {
            lti.tool_configuration = registration_config(id).await?.1;
        }
        if let Some(row) = &ims {
            let id = row.lti_registration_id.ok_or(Fallback("LTI developer key ims registration without lti_registration"))?;
            if registration_config(id).await?.0 != row.id {
                return Err(Fallback("LTI developer key ims registration mismatch"));
            }
            lti.ims_registration = lti_config::ims_as_json(row, |id| opts.global(id))?;
        }
        Ok(lti)
    }

    async fn key_json(&self, id: i64, context: &AccountRow) -> Outcome {
        let key = store::find(self.pool, id).await?.ok_or(Fallback("key vanished"))?;
        let opts = self.opts(context, false, false).await?;
        let Value::Array(mut list) = self.keys_json(&[key], context, &opts).await? else {
            unreachable!("keys_json returns an array")
        };
        Ok(self.call.json(list.remove(0)))
    }

    /// `account_context` for an action with `params[:account_id]`: the
    /// account when it is the domain root account, else site admin.
    async fn account_context(&self, context: &AccountRow) -> Result<AccountRow, Fallback> {
        if context.id == self.call.ctx.domain_root_account.id {
            return Ok(context.clone());
        }
        self.site_admin_row().await
    }

    async fn site_admin_row(&self) -> Result<AccountRow, Fallback> {
        store::account(self.pool, self.site_admin).await?.ok_or(Fallback("site admin row"))
    }
}

/// `render_json_unauthorized` with a user: 403 and no no-cache headers.
fn json_unauthorized() -> ApiError {
    ApiError::Json(
        StatusCode::FORBIDDEN,
        json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}),
    )
}

/// `Account#root_account?`: a root's `root_account_id` is 0 (the dummy).
fn is_root(a: &AccountRow) -> bool {
    a.root_account_id.is_none_or(|r| r == 0)
}

/// `Account#resolved_root_account_id`.
fn resolved_root(a: &AccountRow) -> i64 {
    if is_root(a) { a.id } else { a.root_account_id.unwrap_or(a.id) }
}

/// `DeveloperKey#protect_default_key` (`before_save`): a `RuntimeError` before the write.
fn protect_default_binding() -> Fallback {
    Fallback::raised("RuntimeError", "Please don't turn off the default developer key".into())
}

fn protect_default_key() -> Fallback {
    Fallback::raised("RuntimeError", "Please never delete the default developer key".into())
}

fn read_only_error() -> ApiError {
    ApiError::Json(
        StatusCode::FORBIDDEN,
        json!({"errors": [{"message": "You don't have permission to modify Site Admin developer keys"}]}),
    )
}

fn param<'p>(params: &'p [(String, String)], name: &str) -> &'p str {
    params.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or_default()
}

/// The path `id` of `/api/v1/developer_keys/:id(.:format)`.
fn path_id(raw: &str) -> Result<&str, Fallback> {
    let id = raw.strip_suffix(".json").unwrap_or(raw);
    if id.contains('.') {
        return Err(Fallback("path format"));
    }
    Ok(id)
}

async fn index_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(context) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    let ac = e.account_context(&context).await?;
    if let Some(err) = e.require(ac.id, "manage_developer_keys").await? {
        return e.render(err);
    }
    if !is_root(&context) {
        return e.render(ApiError::NotFound);
    }
    let p = &e.call.params;
    let inherited = p.get("inherited").is_some_and(|v| !input::blank(v));
    let id = match p.get("id").filter(|v| !input::blank(v)) {
        Some(raw) => Some(e.local_id(raw)?),
        None => None,
    };
    let keys = match (inherited, context.id == e.site_admin) {
        (true, true) => Vec::new(),
        (true, false) => store::list(e.pool, Owner::SiteAdmin { visible_only: true }, id).await?,
        (false, true) => store::list(e.pool, Owner::SiteAdmin { visible_only: false }, id).await?,
        (false, false) => store::list(e.pool, Owner::Account(context.id), id).await?,
    };
    let Some(page) = Page::from_params(p, keys.len()) else {
        return e.render(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let opts = e.opts(&ac, inherited, !inherited).await?;
    let body = e.keys_json(page.slice(&keys), &ac, &opts).await?;
    // `api_v1_account_developer_keys_url(@context)`; site admin's to_param is "site_admin"
    let param = if context.id == e.site_admin { "site_admin".to_string() } else { context.id.to_string() };
    let base = format!("{}/api/v1/accounts/{param}/developer_keys", e.call.origin);
    Ok(api::with_link(e.call.json(body), &page.link_header(&base, p)))
}

/// `CanvasSlug.generate(nil, 64)`: 64 uniform picks from `CanvasSlug::CHARS`.
fn api_key() -> String {
    const CHARS: &[u8] = b"2346789acefhkmnrtuvwxyzABCDEFGHJKLMNPQRTUVWXYZ";
    // reject bytes past the last whole multiple, so each pick is uniform
    let limit = 256 - 256 % CHARS.len();
    let mut out = String::with_capacity(64);
    while out.len() < 64 {
        let mut b = [0u8; 64];
        getrandom::fill(&mut b).expect("OS randomness");
        for v in b.into_iter().map(usize::from).filter(|&v| v < limit).take(64 - out.len()) {
            out.push(char::from(CHARS[v % CHARS.len()]));
        }
    }
    out
}

fn validation_400(errs: &[(&'static str, String, String)]) -> ApiError {
    let mut map = serde_json::Map::new();
    for (attr, msg, ty) in errs {
        map.entry((*attr).to_string())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .expect("array")
            .push(json!({ "attribute": attr, "message": msg, "type": ty }));
    }
    ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": Value::Object(map) }))
}

async fn create_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(context) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    let ac = e.account_context(&context).await?;
    if let Some(err) = e.require(ac.id, "manage_developer_keys").await? {
        return e.render(err);
    }
    if e.read_only(&ac).await? {
        return e.render(read_only_error());
    }
    if !is_root(&context) {
        return e.render(ApiError::NotFound);
    }
    let attrs = match input::read(e.call)? {
        Submitted::Hash { empty: false, attrs, .. } => attrs,
        // `params.require(:developer_key).permit(..)` on a present scalar or list
        Submitted::Other(p) if !p.blank() => return Err(Fallback::no_method_on("permit", &p)),
        _ => return e.render(ApiError::param_missing("developer_key")),
    };
    let mut new = Attrs::new_record();
    new.assign(&attrs)?;
    if let Err(errs) = new.validate_for_save()? {
        return e.render(validation_400(&errs));
    }
    let mut saved = new.saved(false, None)?;
    // `@key.account = @context if params[:account_id] && @context != Account.site_admin`
    let account_id = (context.id != e.site_admin).then_some(context.id);
    // before_create: generate_api_key, set_auto_expire_tokens, set_visible
    saved.fields.auto_expire_tokens = true;
    saved.fields.visible = account_id.is_some();
    let root_account_id = if account_id.is_some() { resolved_root(&context) } else { e.site_admin };
    let owner = match account_id {
        Some(_) => context.clone(),
        None => e.site_admin_row().await?,
    };
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    let id = store::insert(&mut *tx, &saved.fields, account_id, root_account_id, &api_key(), now).await?;
    // after_create :create_default_account_binding (workflow_state "off")
    store::insert_binding(&mut *tx, owner.id, id, "off", resolved_root(&owner), now).await?;
    tx.commit().await?;
    // `account_context` now that `@key` is set: `@key.account || Account.site_admin`
    e.key_json(id, &owner).await
}

/// `set_key`, `require_manage_developer_keys` and
/// `require_modify_site_admin_developer_keys` for update and destroy.
async fn load_key(e: &Env<'_>, params: &[(String, String)]) -> Result<Result<(Key, AccountRow), ApiError>, Fallback> {
    let id = e.local_id(path_id(param(params, "id"))?)?;
    let Some(key) = store::find(e.pool, id).await?.filter(|k| k.workflow_state != "deleted") else {
        return Ok(Err(ApiError::NotFound));
    };
    // `@key.account || Account.site_admin`
    let ac = match key.account_id {
        Some(a) => store::account(e.pool, a).await?.ok_or(Fallback::NOT_FOUND)?,
        None => e.site_admin_row().await?,
    };
    if let Some(err) = e.require(ac.id, "manage_developer_keys").await? {
        return Ok(Err(err));
    }
    if e.read_only(&ac).await? {
        return Ok(Err(read_only_error()));
    }
    json::plain(&key)?;
    model_valid(&key)?;
    Ok(Ok((key, ac)))
}

/// The validations that read columns the routes never write.
fn model_valid(k: &Key) -> Result<(), Fallback> {
    if !matches!(k.client_type.as_str(), "public" | "confidential")
        || (k.auto_expire_tokens && k.force_token_reuse == Some(true))
        || k.authorized_flows.iter().any(|f| f != "service_user_client_credentials")
        || k.authorized_flows.len() > 1
        || k.public_jwk.is_some()
        || k.oidc_initiation_url.is_some()
    {
        return Err(Fallback("developer key validation the port doesn't run"));
    }
    Ok(())
}

async fn update_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let (key, ac) = match load_key(e, &params).await? {
        Ok(found) => found,
        Err(err) => return e.render(err),
    };
    // `params[:developer_key].key?(:event)`
    let (event, attrs) = match input::read(e.call)? {
        Submitted::Hash { event, attrs, .. } => (event, attrs),
        Submitted::Missing => return Err(Fallback::nil_method("key?")),
        Submitted::Other(p) => return Err(Fallback::no_method_on("key?", &p)),
    };
    let old = Attrs::of(&key)?;
    let mut new = old.clone();
    // `process_event!`
    match (event.as_ref(), key.workflow_state.as_str()) {
        (None, _) => {}
        (Some(Param::Str(ev)), "active") if ev == "deactivate" => new.fields.workflow_state = "inactive".into(),
        (Some(Param::Str(ev)), "inactive") if ev == "activate" => new.fields.workflow_state = "active".into(),
        (Some(Param::Str(ev)), state) => {
            let msg = format!("There is no event {ev} defined for the {state} state");
            return Err(Fallback::raised("Workflow::NoTransitionAllowed", msg));
        }
        // `name.to_sym`
        (Some(other), _) => return Err(Fallback::no_method_on("to_sym", other)),
    }
    let has_jwk = key.public_jwk_url.is_some();
    // the transition's `update_attribute` saves at once, so `protect_default_key`
    // raises before the attributes are assigned, and a later 400 keeps the state
    let evented = (new.fields.workflow_state != old.fields.workflow_state).then(|| new.clone());
    if evented.is_some() && new.fields.workflow_state != "active" && e.default_key().await? == key.id {
        return Err(protect_default_key());
    }
    new.assign(&attrs)?;
    // `@key.scopes & TokenScopes.all_scopes` (not an LTI key: `load_key`)
    let mut kept = Vec::new();
    for s in new.scopes.iter().filter(|s| scopes::known(s)) {
        if !kept.contains(s) {
            kept.push(s.clone());
        }
    }
    new.scopes = kept;
    if let Err(errs) = new.validate_for_save()? {
        if let Some(evented) = evented {
            let state = evented.saved(has_jwk, Some(&old))?;
            store::update(e.pool, key.id, &state.fields, e.call.ctx.clock.now_naive()).await?;
        }
        return e.render(validation_400(&errs));
    }
    let saved = new.saved(has_jwk, Some(&old))?;
    if saved.fields.workflow_state != "active" && e.default_key().await? == key.id {
        return Err(protect_default_key());
    }
    // after_update :invalidate_access_tokens_if_scopes_removed! (in the save's
    // transaction): each active token's soft `destroy`
    let tokens = if old.scopes.iter().any(|s| !saved.scopes.contains(s)) {
        store::active_tokens(e.pool, key.id).await?
    } else {
        Vec::new()
    };
    let mut purposes = Vec::with_capacity(tokens.len());
    if tokens.iter().any(|t| t.has_endpoints) {
        return Err(Fallback("invalidate_access_tokens! with notification endpoints (SNS)"));
    }
    if !tokens.is_empty() {
        // `before_validation`: `purpose ||= developer_key.name unless manually_created?`
        let manual = e.default_key().await? == key.id || saved.fields.name.as_deref() == Some("User-Generated");
        for t in &tokens {
            let purpose = if manual { t.purpose.clone() } else { t.purpose.clone().or(saved.fields.name.clone()) };
            // `validates :purpose, length: 1..255`: the token's `RecordInvalid`
            // rolls the key back, and `save` returns false with no key errors
            let len = purpose.as_deref().map_or(0, |p| p.chars().count());
            if !(1..=255).contains(&len) {
                return e.render(validation_400(&[]));
            }
            purposes.push(purpose);
        }
    }
    let now = e.call.ctx.clock.now_naive();
    if saved.differs(&old) {
        let mut tx = e.pool.begin().await?;
        store::update(&mut *tx, key.id, &saved.fields, now).await?;
        for (t, purpose) in tokens.iter().zip(&purposes) {
            store::soft_delete_token(&mut *tx, t.id, purpose.as_deref(), now).await?;
        }
        tx.commit().await?;
    }
    e.key_json(key.id, &ac).await
}

async fn destroy_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let (key, ac) = match load_key(e, &params).await? {
        Ok(found) => found,
        Err(err) => return e.render(err),
    };
    if e.default_key().await? == key.id {
        // `destroy_associated_records!` soft-destroys each binding first,
        // and a default key's binding refuses to turn off
        if !store::bindings_of(e.pool, key.id).await?.is_empty() {
            return Err(protect_default_binding());
        }
        return Err(protect_default_key());
    }
    let old = Attrs::of(&key)?;
    let mut saved = old.clone().saved(key.public_jwk_url.is_some(), Some(&old))?;
    saved.fields.workflow_state = "deleted".into();
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    // destroy_associated_records!: each binding's soft `destroy`
    for b in store::bindings_of(&mut *tx, key.id).await? {
        if b.workflow_state != "deleted" {
            store::set_binding_state(&mut *tx, b.id, "deleted", now).await?;
        }
    }
    store::update(&mut *tx, key.id, &saved.fields, now).await?;
    tx.commit().await?;
    e.key_json(key.id, &ac).await
}

/// `LearnPlatform::GlobalApi.endpoint.present?` via `DynamicSettings`.
async fn learn_platform_configured(pool: &canvas_db::PgPool, test_mode: bool) -> bool {
    crate::dynamic_settings::find(Some("learn_platform_global_api"))
        .service("canvas")
        .get_failsafe(Some(pool), test_mode, "url")
        .await
        .is_some_and(|v| !v.is_empty())
}

async fn lookup_utids_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(context) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    let ac = e.account_context(&context).await?;
    if let Some(err) = e.require(ac.id, "manage_developer_keys").await? {
        return e.render(err);
    }
    // `params.require(:redirect_uris)`; every error renders the same 400
    let p = &e.call.params;
    let present = !p.list("redirect_uris").is_empty() || p.get("redirect_uris").is_some_and(|v| !input::blank(v));
    if !present {
        let body = json!({"error": "Failed to match redirect URIs"});
        return e.render(ApiError::Json(StatusCode::BAD_REQUEST, body));
    }
    // `LearnPlatform::GlobalApi.enabled?` is false without its dynamic setting
    if learn_platform_configured(e.pool, e.call.ctx.app.test_mode).await {
        return Err(Fallback("LearnPlatform::GlobalApi"));
    }
    Ok(e.call.json(json!({"api_registrations": []})))
}

async fn bind_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(account) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    // require_manage_developer_keys renders without returning, so both checks run
    let manage = e.grants(account.id, "manage_developer_keys").await?;
    let modify = if resolved_root(&account) == e.site_admin
        && e.site_admin_flag("modify_site_admin_developer_keys_permission").await?
    {
        e.grants(e.site_admin, "modify_site_admin_developer_keys").await?
    } else {
        true
    };
    match (manage, modify) {
        (false, false) => return Err(Fallback("double render")),
        (true, true) => {}
        _ => return e.render(json_unauthorized()),
    }
    // developer_key_in_account
    let raw = param(&params, "developer_key_id");
    let chain = store::account_chain(e.pool, account.id).await?;
    let owned = store::nondeleted_ids_in(e.pool, &chain).await?;
    let parsed_gid = crate::api::paginate::ruby_to_i(raw);
    if parsed_gid <= 0 {
        return e.render(ApiError::NotFound);
    }
    let parsed_str = parsed_gid.to_string();
    let found_owned = owned.iter().any(|&id| (e.shard * canvas_core::id::IDS_PER_SHARD + id).to_string() == raw);
    let Some(key) = store::find(e.pool, e.local_id(&parsed_str)?).await? else {
        return e.render(ApiError::NotFound);
    };
    if !found_owned && !(key.account_id.is_none() && key.workflow_state == "active") {
        return e.render(ApiError::NotFound);
    }
    if !is_root(&account) {
        return e.render(ApiError::NotFound);
    }
    json::plain(&key)?;
    let raw_state = e.call.params.get("developer_key_account_binding[workflow_state]").map(str::to_string);
    let state = match raw_state.as_deref() {
        None | Some("") => return e.render(ApiError::param_missing("developer_key_account_binding")),
        Some("on" | "off" | "allow" | "deleted") => raw_state.expect("matched"),
        // `write_initial_state`: a state the workflow doesn't know saves as the initial `off`
        Some(_) => "off".to_string(),
    };
    let is_default = key.name.as_deref() == Some("User-Generated")
        && canvas_db::settings::get(e.pool, "User-Generated_developer_key_id").await?.as_deref()
            == Some(key.id.to_string().as_str());
    let existing = store::find_binding(e.pool, account.id, key.id).await?;
    if is_default && existing.is_some() && state != "on" {
        // `protect_default_key_binding` (`before_update`)
        return Err(protect_default_binding());
    }
    let state = if is_default && existing.is_none() { "on".to_string() } else { state };
    let now = e.call.ctx.clock.now_naive();
    let (binding, created) = match existing {
        Some(mut b) => {
            if b.workflow_state != state {
                store::set_binding_state(e.pool, b.id, &state, now).await?;
                b.workflow_state = state;
            }
            (b, false)
        }
        None => {
            let id = store::insert_binding(e.pool, account.id, key.id, &state, resolved_root(&account), now).await?;
            let b = store::Binding { id, account_id: account.id, developer_key_id: key.id, workflow_state: state };
            (b, true)
        }
    };
    let opts = e.opts(&account, false, false).await?;
    let body = json::binding_json(&binding, account.id, &opts);
    // `previously_new_record? ? :ok : :created`, as Rails has it
    let status = if created { StatusCode::OK } else { StatusCode::CREATED };
    Ok(e.call.enc.render(status, body))
}

async fn scopes_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(context) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    // authorized_action: render_unauthorized_action
    if !e.grants(context.id, "manage_developer_keys").await? {
        return e.render(ApiError::Unauthorized);
    }
    let grouped = e.call.params.get("group_by") == Some("resource_name");
    Ok(e.call.json(scopes::named(grouped)))
}
