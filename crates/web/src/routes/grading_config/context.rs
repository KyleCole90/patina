//! What every grading-config action does first: `get_context` /
//! `require_context` on a course or account, the user's grants on it, and
//! the response details `ApplicationController` adds (`cache_buster`, the
//! unauthorized renders).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::grading_config_rows::{self as rows, Account, Course};
use canvas_flags::{Env, Target};
use canvas_policy::Features;
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::json;

use crate::Source;
use crate::api::{ApiError, Call, Fallback};

pub type Outcome = Result<Response, Fallback>;

/// Request facts `Call` doesn't carry.
#[derive(Clone, Debug, Default)]
pub struct Meta {
    /// `request.xhr?`
    pub xhr: bool,
    /// The request asked for JSON (`.json` or an `Accept` naming it).
    pub wants_json: bool,
}

impl Meta {
    pub fn read(req: &axum::extract::Request) -> Meta {
        let h = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        let accept = h("accept").unwrap_or("");
        Meta {
            xhr: h("x-requested-with").is_some_and(|v| v.to_ascii_lowercase().contains("xmlhttprequest")),
            wants_json: req.uri().path().ends_with(".json") || accept.contains("application/json"),
        }
    }
}

pub enum Kind {
    Course(Course),
    Account(Account),
}

/// `@context`: a course or account, with its account chain (the course's
/// account first, or the account itself first).
pub struct Context {
    pub kind: Kind,
    pub chain: Vec<Account>,
}

impl Context {
    pub fn id(&self) -> i64 {
        match &self.kind {
            Kind::Course(c) => c.id,
            Kind::Account(a) => a.id,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Course(_) => "Course",
            Kind::Account(_) => "Account",
        }
    }

    pub fn asset_string(&self) -> String {
        match self.kind {
            Kind::Course(_) => format!("course_{}", self.id()),
            Kind::Account(_) => format!("account_{}", self.id()),
        }
    }

    pub fn name(&self) -> Option<&str> {
        match &self.kind {
            Kind::Course(c) => c.name.as_deref(),
            Kind::Account(a) => a.name.as_deref(),
        }
    }

    pub fn root_account_id(&self) -> i64 {
        match &self.kind {
            Kind::Course(c) => c.root_account_id,
            Kind::Account(a) => a.root_id(),
        }
    }

    pub fn grading_standard_id(&self) -> Option<i64> {
        match &self.kind {
            Kind::Course(c) => c.grading_standard_id,
            Kind::Account(a) => a.grading_standard_id,
        }
    }

    /// `[context.asset_string] + Account.all_accounts_for(context)`, uniq.
    pub fn context_codes(&self) -> Vec<String> {
        let mut codes = vec![self.asset_string()];
        for a in &self.chain {
            let code = format!("account_{}", a.id);
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        codes
    }

    /// No locale anywhere `assign_localizer` would look, so translated
    /// strings come out in English.
    pub async fn english(&self, call: &Call) -> Result<bool, Fallback> {
        let course_locale = matches!(&self.kind, Kind::Course(c) if c.locale.is_some());
        if course_locale || self.chain.iter().any(|a| a.default_locale.is_some()) {
            return Ok(false);
        }
        let root = rows::account(call.ctx.app.db.default_pool(), call.ctx.domain_root_account.id).await?;
        if root.is_some_and(|r| r.default_locale.is_some()) {
            return Ok(false);
        }
        if let Some(login) = &call.ctx.login {
            let pool = call.ctx.app.db.default_pool();
            let profile = canvas_db::users::profile(pool, login.user.id).await?;
            if profile.is_none_or(|p| p.locale.is_some()) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub enum Which {
    Course,
    Account,
}

/// `get_context` on `params[:course_id]` or `params[:account_id]`:
/// `Ok(None)` is the `RecordNotFound` Rails answers 404 for.
pub async fn load_context(call: &Call, which: Which, raw: &str) -> Result<Option<Context>, Fallback> {
    let Some(id) = GlobalId::parse(raw) else {
        return Err(Fallback("api_find with a non-numeric id"));
    };
    if id.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    let pool = call.ctx.app.db.default_pool();
    let token = call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, Source::Token(_)));
    match which {
        Which::Course => {
            let Some(course) = rows::course(pool, id.0).await? else {
                return Ok(None);
            };
            if course.workflow_state == "deleted" {
                // `@token ? Course : Course.active`
                return if token { Err(Fallback("deleted course with a token")) } else { Ok(None) };
            }
            let chain = rows::account_chain(pool, course.account_id).await?;
            Ok(Some(Context { kind: Kind::Course(course), chain }))
        }
        Which::Account => {
            let chain = rows::account_chain(pool, id.0).await?;
            let Some(account) = chain.first().cloned() else {
                return Ok(None);
            };
            if account.workflow_state == "deleted" {
                return Ok(None);
            }
            Ok(Some(Context { kind: Kind::Account(account), chain }))
        }
    }
}

/// What a grant is asked of.
#[derive(Clone, Copy, Debug)]
pub enum On {
    Course(i64),
    Account(i64),
}

/// The current user's rights, answered by crate `policy` over the facts the
/// context and the user reach. Flags the rules read are looked up as they
/// are asked for, and the question is asked again with them loaded.
pub struct Perms<'a> {
    pub user: Option<i64>,
    facts: Facts,
    flags: FlagCache<'a>,
    env: Env<'a>,
    now: chrono::NaiveDateTime,
}

impl<'a> Perms<'a> {
    pub async fn load(call: &'a Call, ctx: &Context) -> Result<Perms<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let user = call.ctx.login.as_ref().map(|l| l.user.id);
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("no site admin"))?
            .id;
        let mut accounts: Vec<AccountId> = ctx.chain.iter().map(|a| AccountId(a.id)).collect();
        accounts.push(AccountId(site_admin));
        accounts.push(AccountId(call.ctx.domain_root_account.id));
        let courses = match &ctx.kind {
            Kind::Course(c) => vec![CourseId(c.id)],
            Kind::Account(_) => vec![],
        };
        let facts = load(pool, &Scope { users: user.map(UserId).into_iter().collect(), accounts, courses }).await?;
        Ok(Perms {
            user,
            facts,
            flags: FlagCache { registry: &app.flags, known: HashMap::new(), missed: Mutex::default() },
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    /// `on.grants_right?(@current_user, right)`
    pub async fn grants(&mut self, on: On, right: &str) -> Result<bool, Fallback> {
        let loaded = match on {
            On::Course(id) => self.facts.courses.contains_key(&CourseId(id)),
            On::Account(id) => self.facts.accounts.contains_key(&AccountId(id)),
        };
        if !loaded {
            return Err(Fallback("grant on an object outside the loaded facts"));
        }
        loop {
            let answer = {
                let p = canvas_policy::Policy::new(&self.facts, &self.flags, self.now);
                let u = self.user.map(UserId);
                match on {
                    On::Course(id) => p.grants(&self.facts.courses[&CourseId(id)], u, right),
                    On::Account(id) => p.grants(&self.facts.accounts[&AccountId(id)], u, right),
                }
            };
            if !self.flags.fill(&self.env).await? {
                return Ok(answer);
            }
        }
    }

    /// `account.associated_user?(user)`: a `user_account_associations` row.
    pub fn associated(&self, account: i64) -> bool {
        self.user.is_some_and(|u| {
            self.facts.user_accounts.iter().any(|&(uu, a, _)| uu == UserId(u) && a == AccountId(account))
        })
    }

    /// `Account.site_admin.feature_enabled?(flag)`
    pub async fn site_admin_flag(&self, flag: &str) -> Result<bool, Fallback> {
        let target = Target::account(&self.env, self.facts.site_admin.0).await.map_err(Fallback::from_eval)?;
        self.env.feature_enabled(&target, flag).await.map_err(Fallback::from_eval)
    }
}

trait FromEval {
    fn from_eval(e: canvas_flags::EvalError) -> Fallback;
}

impl FromEval for Fallback {
    fn from_eval(e: canvas_flags::EvalError) -> Fallback {
        match e {
            canvas_flags::EvalError::Unported(what) => Fallback(what),
            canvas_flags::EvalError::Db(e) => {
                tracing::error!("grading config flags: {e}");
                Fallback("database error")
            }
        }
    }
}

/// Flag answers for `Policy`, which asks synchronously. A question not
/// loaded yet answers false and is remembered; [`FlagCache::fill`] loads it.
struct FlagCache<'a> {
    registry: &'a canvas_flags::Registry,
    known: HashMap<(AccountId, String), (bool, bool)>,
    missed: Mutex<HashSet<(AccountId, String)>>,
}

impl FlagCache<'_> {
    fn get(&self, account: AccountId, flag: &str) -> (bool, bool) {
        let key = (account, flag.to_string());
        match self.known.get(&key) {
            Some(&v) => v,
            None => {
                self.missed.lock().expect("flag cache").insert(key);
                (false, false)
            }
        }
    }

    /// Loads every missed answer. Whether there were any.
    async fn fill(&mut self, env: &Env<'_>) -> Result<bool, Fallback> {
        let missed: Vec<_> = self.missed.get_mut().expect("flag cache").drain().collect();
        for (account, flag) in &missed {
            let target = Target::account(env, account.0).await.map_err(Fallback::from_eval)?;
            let enabled = env.feature_enabled(&target, flag).await.map_err(Fallback::from_eval)?;
            let allowed = env.feature_allowed(&target, flag).await.map_err(Fallback::from_eval)?;
            self.known.insert((*account, flag.clone()), (enabled, allowed));
        }
        Ok(!missed.is_empty())
    }
}

impl Features for FlagCache<'_> {
    fn enabled(&self, account: AccountId, flag: &str) -> bool {
        self.get(account, flag).0
    }
    fn allowed(&self, account: AccountId, flag: &str) -> bool {
        self.get(account, flag).1
    }
    fn exists(&self, flag: &str) -> bool {
        self.registry.exists(flag)
    }
}

/// `ApplicationController#cache_buster`: an HTML-route request that isn't
/// XHR gets `Pragma: no-cache` and `Cache-Control: no-store`.
pub fn finish(call: &Call, meta: &Meta, mut res: Response) -> Response {
    if !call.ctx.api && !meta.xhr {
        no_cache(&mut res);
    }
    res
}

fn no_cache(res: &mut Response) {
    let h = res.headers_mut();
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

/// `render_unauthorized_action` for a JSON request.
pub fn unauthorized(call: &Call) -> Response {
    let mut res = render_json_unauthorized(call);
    no_cache(&mut res);
    res
}

/// `render_json_unauthorized`: 403 with a user, else 401 (with
/// `WWW-Authenticate` on an API request).
pub fn render_json_unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        return call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}),
        ));
    }
    let mut res = call.error(ApiError::Json(
        StatusCode::UNAUTHORIZED,
        json!({"status": "unauthenticated", "errors": [{"message": "user authorization required"}]}),
    ));
    if call.ctx.api {
        res.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"canvas-lms\""));
    }
    res
}

/// `ActiveRecord::RecordNotFound`: the API's JSON 404. Off the API Rails
/// renders its error page (or an XHR error with a report id) instead.
pub fn not_found(call: &Call) -> Outcome {
    if !call.ctx.api {
        return Err(Fallback("404 error page"));
    }
    Ok(call.error(ApiError::NotFound))
}
