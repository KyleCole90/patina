//! Route group `dev-keys` (rust/docs/route-groups.md): `DeveloperKeysController`,
//! `DeveloperKeyAccountBindingsController#create_or_update` and
//! `ScopesApiController#index`. The HTML page uses `context_pages`.

pub use canvas_web_core::routes::dev_keys::*;
pub(crate) mod input;
pub(crate) mod scopes;

use std::sync::{Arc, OnceLock};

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
use super::{lti, ported};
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

/// Pagination precedes serialization, and a second failed permission
/// check reports a double render without replacing the first response.
enum Rendered {
    Link(String),
    Unauthorized(api::Encoding),
}

macro_rules! handler {
    ($name:ident, $serve:ident, $action:ident) => {
        async fn $name(
            State(app): State<AppState>,
            Path(params): Path<Vec<(String, String)>>,
            req: Request,
        ) -> Response {
            let rendered = Arc::new(OnceLock::new());
            let during_action = rendered.clone();
            let response = api::$serve(app, req, move |call| async move {
                // ApplicationController's `require_user`
                if call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).is_none() {
                    return Ok(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Unauthenticated)));
                }
                let e = Env::new(&call, during_action).await?;
                $action(&e, params).await
            })
            .await;
            match rendered.get() {
                Some(Rendered::Link(link)) => api::with_link(response, link),
                Some(Rendered::Unauthorized(enc)) => json_unauthorized().render(*enc),
                None => response,
            }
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
    rendered: Arc<OnceLock<Rendered>>,
    call: &'a Call,
    pool: &'a PgPool,
    site_admin: i64,
    shard: i64,
}

impl<'a> Env<'a> {
    async fn new(call: &'a Call, rendered: Arc<OnceLock<Rendered>>) -> Result<Env<'a>, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let shard = canvas_db::default_shard_id(pool).await?;
        Ok(Env { call, pool, site_admin, shard, rendered })
    }

    /// `@current_user`; `require_user` already ran.
    fn user(&self) -> i64 {
        self.call.ctx.login.as_ref().expect("require_user").user.id
    }

    fn render(&self, e: ApiError) -> Outcome {
        Ok(self.call.error(e))
    }

    /// A before_action's refusal (`require_manage_developer_keys`).
    fn halt(&self, e: ApiError) -> Outcome {
        Ok(crate::session_sync::Filters::Halted.mark(self.call.error(e)))
    }

    /// `api_find(Account.active, raw)`.
    async fn account(&self, raw: &str) -> Result<Option<AccountRow>, Fallback> {
        let Some(id) = api::find::account_id(&self.call.ctx, raw).await? else {
            return Ok(None);
        };
        Ok(store::account(self.pool, id).await?.filter(|a| a.workflow_state != "deleted"))
    }

    /// Developer keys can be referenced by their global id.
    fn local_id(&self, id: i64) -> i64 {
        let id = GlobalId(id);
        if id.shard() == 0 || id.shard() == self.shard { id.local() } else { id.0 }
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
        let Some(target) = facts.accounts.get(&AccountId(account)) else { return Ok(false) };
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

    /// The key and its IMS registration each resolve their own association.
    async fn lti_parts(&self, k: &Key, context: &AccountRow, opts: &Opts) -> Result<Lti, Fallback> {
        use canvas_db::dev_keys_lti as dkl;
        let ims = dkl::ims_for_key(self.pool, k.id).await?.into_iter().next();
        let reg = match k.lti_registration_id {
            Some(id) => dkl::registration(self.pool, id).await?,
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
        let env = lti::Env { call: self.call, pool: self.pool, site_admin: self.site_admin, shard: self.shard };
        if let Some(id) = k.lti_registration_id.filter(|_| reg.is_some()) {
            lti.tool_configuration = lti::canvas_configuration_for(&env, id, resolved_root(context)).await?;
        }
        if let Some(row) = &ims {
            // IMS#as_json gets no context, so its overlay defaults to the
            // registration's account, even when the outer context differs.
            let id = row.lti_registration_id.ok_or_else(|| Fallback::nil_method("internal_lti_configuration"))?;
            let owner = if Some(id) == k.lti_registration_id {
                reg.map(|r| r.account_id)
            } else {
                dkl::registration(self.pool, id).await?.map(|r| r.account_id)
            }.ok_or_else(|| Fallback::nil_method("internal_lti_configuration"))?;
            let config = if Some(id) == k.lti_registration_id && owner == resolved_root(context) {
                lti.tool_configuration.clone()
            } else {
                lti::canvas_configuration_for(&env, id, owner).await?
            };
            lti.ims_registration = lti_config::ims_with_config(row, |id| opts.global(id), config)?;
        }
        Ok(lti)
    }

    async fn key_json(&self, id: i64, context: &AccountRow) -> Outcome {
        let key = store::find(self.pool, id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
        let opts = self.opts(context, false, false).await.map_err(Fallback::after_write)?;
        let Value::Array(mut list) = self.keys_json(&[key], context, &opts).await.map_err(Fallback::after_write)? else {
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
        store::account(self.pool, self.site_admin).await?.ok_or(Fallback::NOT_FOUND)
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

async fn index_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(context) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    let ac = e.account_context(&context).await?;
    if let Some(err) = e.require(ac.id, "manage_developer_keys").await? {
        return e.halt(err);
    }
    if !is_root(&context) {
        return e.render(ApiError::NotFound);
    }
    let p = &e.call.params;
    let inherited = p.get("inherited").is_some_and(|v| !input::blank(v));
    let id = match p.get("id").filter(|v| !input::blank(v)) {
        Some(raw) => Some(api::find::where_id(raw).map_or(api::find::NO_ROW, |id| e.local_id(id))),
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
    // `api_v1_account_developer_keys_url(@context)`; site admin's to_param is "site_admin"
    let param = if context.id == e.site_admin { "site_admin".to_string() } else { crate::shard::to_param(context.id) };
    let base = format!("{}/api/v1/accounts/{param}/developer_keys", e.call.origin);
    let _ = e.rendered.set(Rendered::Link(page.link_header(&base, p)));
    let body = e.keys_json(page.slice(&keys), &ac, &opts).await?;
    Ok(e.call.json(body))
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
        return e.halt(err);
    }
    if e.read_only(&ac).await? {
        return e.render(read_only_error());
    }
    if !is_root(&context) {
        return e.render(ApiError::NotFound);
    }
    let attrs = match input::read(e.call) {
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
    let mut saved = new.saved(false, None);
    // `@key.account = @context if params[:account_id] && @context != Account.site_admin`
    let account_id = (context.id != e.site_admin).then_some(context.id);
    // before_create: generate_api_key, set_auto_expire_tokens, set_visible
    saved.fields.auto_expire_tokens = Some(true);
    saved.fields.visible = Some(account_id.is_some());
    let root_account_id = if account_id.is_some() { resolved_root(&context) } else { e.site_admin };
    let owner = match account_id {
        Some(_) => context.clone(),
        None => e.site_admin_row().await?,
    };
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    let id = store::insert(&mut *tx, &saved.fields, account_id, root_account_id, &api_key(), now).await.map_err(api::raised::db_err)?;
    // after_create :create_default_account_binding (workflow_state "off")
    store::insert_binding(&mut *tx, owner.id, id, "off", resolved_root(&owner), now).await?;
    tx.commit().await?;
    // `account_context` now that `@key` is set: `@key.account || Account.site_admin`
    e.key_json(id, &owner).await
}

/// `set_key`, `require_manage_developer_keys` and
/// `require_modify_site_admin_developer_keys` for update and destroy.
async fn load_key(e: &Env<'_>, params: &[(String, String)]) -> Result<Result<(Key, AccountRow), ApiError>, Fallback> {
    let raw = api::format::api_id(param(params, "id"))?;
    let Some(id) = api::find::where_id(raw).map(|id| e.local_id(id)) else {
        return Ok(Err(ApiError::NotFound));
    };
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
    Ok(Ok((key, ac)))
}

type ValidationErrors = Vec<(&'static str, String, String)>;

/// The remaining validations read fields only the LTI APIs can set.
fn validate_existing(k: &Key, new: &mut Attrs) -> Result<ValidationErrors, Fallback> {
    let mut errs = new.validate_for_save()?.err().unwrap_or_default();
    if !matches!(k.client_type.as_str(), "public" | "confidential") {
        let pos = errs.iter().take_while(|e| e.0 == "scopes").count();
        errs.insert(pos, ("client_type", "is not included in the list".into(), "inclusion".into()));
    }
    for (name, raw) in [("oidc_initiation_url", &k.oidc_initiation_url), ("public_jwk_url", &k.public_jwk_url)] {
        if let Some(url) = raw.as_ref().filter(|u| !input::blank(u)) {
            let mut normalized = url.clone();
            if !input::normalize_url(&mut normalized) {
                let pos = errs.iter().take_while(|e| e.0 != "redirect_uris").count();
                errs.insert(pos, (name, "is not a valid URL".into(), "is not a valid URL".into()));
            }
        }
    }
    let mut add = |name, msg: String| errs.push((name, msg.clone(), msg));
    let jwk = k.public_jwk.as_deref().map(serde_json::from_str::<serde_json::Map<String, Value>>)
        .transpose().map_err(api::raised::db_err)?.filter(|j| !j.is_empty());
    if let Some(jwk) = &jwk {
        // The schema validates the supplied properties before the required list.
        let mut errors = lti::public_jwk_validation_errors(jwk);
        if errors.first().is_some_and(|e| e.starts_with("The following fields are required")) {
            errors.rotate_left(1);
        }
        for msg in errors {
            add("public_jwk", msg);
        }
    } else if k.is_lti_key && k.public_jwk_url.as_deref().is_none_or(input::blank) {
        add("lti_key", "developer key must have public jwk or public jwk url".into());
    }
    if new.fields.auto_expire_tokens == Some(true) && k.force_token_reuse == Some(true) {
        add("auto_expire_tokens", "auto_expire_tokens cannot be set if force_token_reuse is set".into());
    }
    let invalid: Vec<_> = k.authorized_flows.iter().filter(|v| *v != "service_user_client_credentials").cloned().collect();
    if !invalid.is_empty() {
        add("authorized_flows", format!("contains invalid values: {}", invalid.join(", ")));
    }
    if k.authorized_flows.iter().enumerate().any(|(i, f)| k.authorized_flows[..i].contains(f)) {
        add("authorized_flows", "contains duplicate values".into());
    }
    Ok(errs)
}

/// `process_event!` saves the transition separately. Defer this until all
/// possible proxy decisions are made, but keep it if the next save fails.
async fn persist_event(e: &Env<'_>, key: &Key, event: Option<&Attrs>) -> Result<(), Fallback> {
    if let Some(event) = event {
        store::update(e.pool, key.id, &event.fields, e.call.ctx.clock.now_naive()).await.map_err(api::raised::db_err)?;
    }
    Ok(())
}

async fn update_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let (key, ac) = match load_key(e, &params).await? {
        Ok(found) => found,
        Err(err) => return e.render(err),
    };
    // `params[:developer_key].key?(:event)`
    let (event, attrs) = match input::read(e.call) {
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
    let has_jwk = key.public_jwk_url.is_some() || key.public_jwk.is_some();
    // the transition's `update_attribute` saves at once, so `protect_default_key`
    // raises before the attributes are assigned, and a later 400 keeps the state
    let evented = (new.fields.workflow_state != old.fields.workflow_state).then(|| new.clone().saved(has_jwk, Some(&old)));
    if evented.is_some() && new.fields.workflow_state != "active" && e.default_key().await? == key.id {
        return Err(protect_default_key());
    }
    if let Err(err) = new.assign(&attrs) {
        if err.0 == Fallback::RAISED.0 {
            persist_event(e, &key, evented.as_ref()).await?;
        }
        return Err(err);
    }
    // API keys drop unknown scopes. LTI keys keep them for validate_scopes!.
    if !key.is_lti_key {
        new.scopes.retain(|s| scopes::known(s));
    }
    let errs = validate_existing(&key, &mut new)?;
    if !errs.is_empty() {
        persist_event(e, &key, evented.as_ref()).await?;
        return e.render(validation_400(&errs));
    }
    let saved = new.saved(has_jwk, Some(&old));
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
    let with_endpoints: Vec<_> = tokens.iter().filter(|t| t.has_endpoints).map(|t| t.id).collect();
    let (endpoints, sns) = if with_endpoints.is_empty() {
        (Vec::new(), None)
    } else {
        let creds = super::auth::sns_credentials(e.call.ctx.app.test_mode)?;
        (store::notification_endpoints(e.pool, &with_endpoints).await?, creds)
    };
    if !tokens.is_empty() {
        // `before_validation`: `purpose ||= developer_key.name unless manually_created?`
        let manual = e.default_key().await? == key.id || saved.fields.name.as_deref() == Some("User-Generated");
        for t in &tokens {
            let purpose = if manual { t.purpose.clone() } else { t.purpose.clone().or(saved.fields.name.clone()) };
            // `validates :purpose, length: 1..255`: the token's `RecordInvalid`
            // rolls the key back, and `save` returns false with no key errors
            let len = purpose.as_deref().map_or(0, |p| p.chars().count());
            if !(1..=255).contains(&len) {
                persist_event(e, &key, evented.as_ref()).await?;
                return e.render(validation_400(&[]));
            }
            purposes.push(purpose);
        }
    }
    let now = e.call.ctx.clock.now_naive();
    persist_event(e, &key, evented.as_ref()).await?;
    if saved.differs(evented.as_ref().unwrap_or(&old)) {
        let mut tx = e.pool.begin().await.map_err(Fallback::after_write)?;
        store::update(&mut *tx, key.id, &saved.fields, now).await.map_err(Fallback::after_write)?;
        for (t, purpose) in tokens.iter().zip(&purposes) {
            for ep in endpoints.iter().filter(|ep| ep.access_token_id == t.id) {
                canvas_db::comm_channels_extra::soft_delete_notification_endpoint(&mut *tx, ep.id, now)
                    .await.map_err(Fallback::after_write)?;
                super::auth::delete_platform_endpoint(e.pool, ep, sns.as_ref()).await?;
            }
            store::soft_delete_token(&mut *tx, t.id, purpose.as_deref(), now).await.map_err(Fallback::after_write)?;
        }
        tx.commit().await.map_err(Fallback::after_write)?;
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
    let mut saved = old.clone();
    let errs = validate_existing(&key, &mut saved)?;
    if !errs.is_empty() {
        let messages = errs.into_iter().map(|(field, msg, _)| {
            let mut label = field.replace('_', " ");
            label[..1].make_ascii_uppercase();
            format!("{label} {msg}")
        }).collect::<Vec<_>>();
        return Err(Fallback::raised("ActiveRecord::RecordInvalid", format!("Validation failed: {}", messages.join(", "))));
    }
    if let Some(reg_id) = key.lti_registration_id {
        if let Some(response) = lti::destroy_key_registration(e.call, ac.id, reg_id).await? {
            return Ok(response);
        }
        return e.key_json(key.id, &ac).await;
    }
    let mut saved = saved.saved(key.public_jwk_url.is_some() || key.public_jwk.is_some(), Some(&old));
    saved.fields.workflow_state = "deleted".into();
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    // destroy_associated_records!: each binding's soft `destroy`
    for b in store::bindings_of(&mut *tx, key.id).await? {
        if b.workflow_state != "deleted" {
            store::set_binding_state(&mut *tx, b.id, "deleted", now).await?;
        }
    }
    store::update(&mut *tx, key.id, &saved.fields, now).await.map_err(api::raised::db_err)?;
    tx.commit().await?;
    e.key_json(key.id, &ac).await
}

/// LearnPlatform::GlobalApi.lookup_api_registrations. Configuration
/// failures reach the controller's rescue. HTTP and parse failures have
/// the same empty result as a disabled integration.
async fn lookup_registrations(e: &Env<'_>, uris: &Param) -> Result<Value, ()> {
    use api::params::cgi_escape;
    let test = e.call.ctx.app.test_mode;
    let cfg = crate::dynamic_settings::find(Some("learn_platform_global_api")).service("canvas");
    let enabled = cfg.get_failsafe(Some(e.pool), test, "enabled_for_canvas").await;
    if !enabled.is_some_and(|v| v != "false") { return Ok(json!([])); }
    let creds = crate::inst_access::credentials_section("learn_platform_creds", test).ok_or(())?;
    let secret = creds["service_secret"].as_str().filter(|v| !v.trim().is_empty()).ok_or(())?;
    let claims = json!({"iss": creds["service_name"].as_str().unwrap_or("interop"),
        "exp": e.call.ctx.clock.now().timestamp() + 300});
    let token = crate::page::services_jwt::sign_hs256_jws(&claims, secret.as_bytes());
    let mut query = Vec::new();
    match uris {
        Param::List(items) => for item in items {
            query.push(format!("redirect_urls%5B%5D={}", cgi_escape(item.text().unwrap_or_default())));
        },
        Param::Str(s) => query.push(format!("redirect_urls={}", cgi_escape(s))),
        _ => return Err(()),
    }
    if let Some(Param::List(items)) = e.call.params.value("sources") {
        for item in items {
            query.push(format!("sources%5B%5D={}", cgi_escape(item.text().unwrap_or_default())));
        }
    } else {
        query.push("sources".into());
    }
    let endpoint = cfg.get_failsafe(Some(e.pool), test, "url").await.unwrap_or_default();
    let url = format!("{}/public-products/api/public/v1/products/api_registrations/lookup?{}",
        endpoint.trim_end_matches('/'), query.join("&"));
    let data = crate::canvas_http::get_with_bearer(&url, &token, test).await.ok()
        .filter(|r| (200..300).contains(&r.status))
        .and_then(|r| serde_json::from_slice::<Value>(&r.body).ok());
    Ok(data.and_then(|mut body| body.get_mut("api_registrations").map(Value::take))
        .filter(|v| !matches!(v, Value::Null | Value::Bool(false))).unwrap_or_else(|| json!([])))
}

async fn lookup_utids_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(context) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    let ac = e.account_context(&context).await?;
    if let Some(err) = e.require(ac.id, "manage_developer_keys").await? {
        return e.halt(err);
    }
    // `params.require(:redirect_uris)`; every error renders the same 400
    let result = match e.call.params.require("redirect_uris") {
        Ok(uris) => lookup_registrations(e, uris).await,
        Err(_) => Err(()),
    };
    match result {
        Ok(registrations) => Ok(e.call.json(json!({"api_registrations": registrations}))),
        Err(()) => e.render(ApiError::Json(StatusCode::BAD_REQUEST, json!({"error": "Failed to match redirect URIs"}))),
    }

}

async fn bind_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let Some(account) = e.account(param(&params, "account_id")).await? else {
        return e.render(ApiError::NotFound);
    };
    crate::after_write::note_context("Account", account.id);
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
        (false, false) => {
            let _ = e.rendered.set(Rendered::Unauthorized(e.call.enc));
            return Err(super::pages::double_render_error());
        }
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
    let found_owned = owned.iter().any(|&id| canvas_db::shards::global_id(e.shard, id).to_string() == raw);
    let Some(key) = store::find(e.pool, e.local_id(parsed_gid)).await? else {
        return e.render(ApiError::NotFound);
    };
    if !found_owned && !(key.account_id.is_none() && key.workflow_state == "active") {
        return e.render(ApiError::NotFound);
    }
    if !is_root(&account) {
        return e.render(ApiError::NotFound);
    }
    let raw_state = e.call.params.get("developer_key_account_binding[workflow_state]").map(str::to_string);
    let state = match raw_state.as_deref() {
        None | Some("") => return e.render(ApiError::param_missing("developer_key_account_binding")),
        Some("on" | "off" | "allow" | "deleted") => raw_state.expect("matched"),
        // `write_initial_state`: a state the workflow doesn't know saves as the initial `off`
        Some(_) => "off".to_string(),
    };
    // `bind_lti_key`: a key whose registration this account owns goes
    // through `Lti::AccountBindingService`, which keeps the registration's
    // binding (and its state) in step with the key's.
    if let Some(reg_id) = key.lti_registration_id
        && let Some(reg) = canvas_db::dev_keys_lti::registration(e.pool, reg_id).await?
    {
        if reg.account_id == account.id {
            return bind_lti_key(e, &key, reg_id, &reg, account.id, &state).await;
        }
        return bind_inherited_lti_key(e, &key, reg_id, account.id, &state).await;
    }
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

async fn bind_lti_key(
    e: &Env<'_>,
    key: &Key,
    reg_id: i64,
    reg: &canvas_db::dev_keys_lti::Registration,
    account_id: i64,
    state: &str,
) -> Outcome {
    use canvas_web_core::routes::lti::reg_services::{clear_multi_cache_for_reg, run_account_binding_tx};
    let Some(lti_account) = canvas_db::lti_rows::find_account(e.pool, account_id).await? else {
        return e.render(ApiError::NotFound);
    };
    let existed = store::find_binding(e.pool, account_id, key.id).await?.is_some();
    let has_tool_config = canvas_db::lti_reg_rows::has_tool_configuration(e.pool, key.id).await?;
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    let ab = run_account_binding_tx(
        &mut tx,
        reg_id,
        reg.account_id,
        &reg.workflow_state,
        key.id,
        key.account_id,
        has_tool_config,
        &lti_account,
        e.site_admin,
        Some(e.user()),
        state,
        false,
        now,
        e.shard,
    )
    .await
    .map_err(Fallback::after_write)?;
    for (job, opts) in &ab.jobs {
        canvas_jobs::ruby::enqueue(&mut *tx, job, opts, now).await.map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    clear_multi_cache_for_reg(e.call.ctx.app.test_mode, e.shard, reg_id, key.id, None, account_id == e.site_admin);
    let binding = store::find_binding(e.pool, account_id, key.id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
    let account = e.account(&account_id.to_string()).await.map_err(|_| Fallback::AFTER_WRITE)?.ok_or(Fallback::AFTER_WRITE)?;
    let opts = e.opts(&account, false, false).await.map_err(|_| Fallback::AFTER_WRITE)?;
    let body = json::binding_json(&binding, account_id, &opts);
    let status = if existed { StatusCode::CREATED } else { StatusCode::OK };
    Ok(e.call.enc.render(status, body))
}

/// `bind_inherited_lti_key`: `Lti::InstallTemplateRegistrationService`
/// with the key's registration as the template.
async fn bind_inherited_lti_key(e: &Env<'_>, key: &Key, reg_id: i64, account_id: i64, state: &str) -> Outcome {
    let install = canvas_web_core::routes::lti::INSTALL_TEMPLATE.get().ok_or(Fallback::NOT_FOUND)?;
    let existed = store::find_binding(e.pool, account_id, key.id).await?.is_some();
    if let Err(response) = install(e.call, account_id, reg_id, state).await? {
        return Ok(response);
    }
    let binding = store::find_binding(e.pool, account_id, key.id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
    let account = e.account(&account_id.to_string()).await.map_err(|_| Fallback::AFTER_WRITE)?.ok_or(Fallback::AFTER_WRITE)?;
    let opts = e.opts(&account, false, false).await.map_err(|_| Fallback::AFTER_WRITE)?;
    let body = json::binding_json(&binding, account_id, &opts);
    let status = if existed { StatusCode::CREATED } else { StatusCode::OK };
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
