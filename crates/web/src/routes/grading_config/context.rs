//! What every grading-config action does first: `get_context` /
//! `require_context` on a course or account, the user's grants on it, and
//! the response details `ApplicationController` adds (`cache_buster`, the
//! unauthorized renders).

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::grading_config_rows::{self as rows, Account, Course};
use canvas_flags::{Env, Target};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::json;

use crate::api::{ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub type Outcome = Result<Response, Fallback>;

/// Request facts `Call` doesn't carry.
#[derive(Clone, Debug, Default)]
pub struct Meta {
    /// `request.xhr?`
    pub xhr: bool,
    /// The request asked for JSON (`.json` or an `Accept` naming it).
    pub wants_json: bool,
    /// `Accept` starts with `text/plain` (Rails' `format.text`).
    pub is_text_plain: bool,
}

impl Meta {
    pub fn read(req: &axum::extract::Request) -> Meta {
        let h = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        let accept = h("accept").unwrap_or("");
        Meta {
            xhr: h("x-requested-with").is_some_and(|v| v.to_ascii_lowercase().contains("xmlhttprequest")),
            wants_json: req.uri().path().ends_with(".json") || accept.contains("application/json"),
            is_text_plain: accept.starts_with("text/plain"),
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

    /// The resolved I18n locale for this request and context, defaulting to `"en"`.
    pub async fn locale(&self, call: &Call) -> Result<String, Fallback> {
        let course = match &self.kind {
            Kind::Course(c) => Some((c.locale.as_deref(), c.account_id)),
            Kind::Account(a) => Some((None, a.id)),
        };
        Ok(crate::api::locale::settled_locale(call, course).await?.unwrap_or_else(|| "en".to_string()))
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
    if !call.ctx.api {
        // a page route's segment: a dot is Rails' routing 404
        crate::api::format::segment(raw)?;
    }
    let id = match which {
        Which::Course => crate::api::find::course_id(call, raw).await?,
        Which::Account => crate::api::find::account_id(&call.ctx, raw).await?,
    };
    let Some(id) = id else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    match which {
        Which::Course => {
            let Some(course) = rows::course(pool, id).await? else {
                return Ok(None);
            };
            if course.workflow_state == "deleted" {
                crate::api::find::deleted_course(&call.ctx)?;
                return Ok(None);
            }
            let chain = rows::account_chain(pool, course.account_id).await?;
            Ok(Some(Context { kind: Kind::Course(course), chain }))
        }
        Which::Account => {
            let chain = rows::account_chain(pool, id).await?;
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
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    now: chrono::NaiveDateTime,
}

impl<'a> Perms<'a> {
    pub async fn load(call: &'a Call, ctx: &Context) -> Result<Perms<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let user = call.ctx.login.as_ref().map(|l| l.user.id);
        let site_admin = crate::site_admin::id(&call.ctx).await?;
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
            flags: PolicyFlags::new(&app.flags),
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
            let mut accounts: Vec<AccountId> = self.facts.accounts.keys().copied().collect();
            let mut courses: Vec<CourseId> = self.facts.courses.keys().copied().collect();
            match on {
                On::Course(id) => {
                    courses.push(CourseId(id));
                    if let Some(c) = rows::course(self.env.pool, id).await? {
                        for a in rows::account_chain(self.env.pool, c.account_id).await? {
                            accounts.push(AccountId(a.id));
                        }
                    }
                }
                On::Account(id) => {
                    for a in rows::account_chain(self.env.pool, id).await? {
                        accounts.push(AccountId(a.id));
                    }
                    accounts.push(AccountId(id));
                }
            }
            accounts.sort_unstable_by_key(|a| a.0);
            accounts.dedup();
            courses.sort_unstable_by_key(|c| c.0);
            courses.dedup();
            self.facts = load(
                self.env.pool,
                &Scope { users: self.user.map(UserId).into_iter().collect(), accounts, courses },
            )
            .await?;
            let now_loaded = match on {
                On::Course(id) => self.facts.courses.contains_key(&CourseId(id)),
                On::Account(id) => self.facts.accounts.contains_key(&AccountId(id)),
            };
            if !now_loaded {
                return Ok(false);
            }
        }
        let (facts, user) = (&self.facts, self.user.map(UserId));
        let now = self.now;
        let answer = self
            .flags
            .settle(&self.env, |flags| {
                let p = canvas_policy::Policy::new(facts, flags, now);
                match on {
                    On::Course(id) => p.grants(&facts.courses[&CourseId(id)], user, right),
                    On::Account(id) => p.grants(&facts.accounts[&AccountId(id)], user, right),
                }
            })
            .await?;
        Ok(answer)
    }

    /// `account.associated_user?(user)`: a `user_account_associations` row.
    pub fn associated(&self, account: i64) -> bool {
        self.user.is_some_and(|u| {
            self.facts.user_accounts.iter().any(|&(uu, a, _)| uu == UserId(u) && a == AccountId(account))
        })
    }

    /// `Account.site_admin.feature_enabled?(flag)`
    pub async fn site_admin_flag(&self, flag: &str) -> Result<bool, Fallback> {
        let target = Target::account(&self.env, self.facts.site_admin.0).await?;
        Ok(self.env.feature_enabled(&target, flag).await?)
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

/// `render_unauthorized_action` for either JSON or HTML (non-API) requests.
pub fn unauthorized_for(call: &Call, meta: &Meta, ctx: &Context, tab: Option<&'static str>) -> Outcome {
    if !call.ctx.api && !meta.wants_json && !meta.xhr {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(
            ctx.type_name(),
            ctx.id(),
            tab,
        )));
    }
    Ok(finish(call, meta, unauthorized(call)))
}

/// `render_unauthorized_action` from a `before_action` (halts before `cache_buster`,
/// so the 401 HTML page carries `Cache-Control: no-cache` without `Pragma`).
pub fn unauthorized_for_before_action(call: &Call, meta: &Meta, ctx: &Context, tab: Option<&'static str>) -> Outcome {
    if !call.ctx.api && !meta.wants_json && !meta.xhr {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new(ctx.type_name(), ctx.id(), tab)
        }));
    }
    Ok(finish(call, meta, unauthorized(call)))
}

/// `respond_to { format.json }` when a non-API request didn't ask for JSON:
/// `ActionController::UnknownFormat` (406).
pub fn unknown_format_for(ctx: &Context, tab: Option<&'static str>) -> Fallback {
    Fallback::unknown_format_at(crate::page::error_pages::ErrorAt::new(ctx.type_name(), ctx.id(), tab))
}

/// Guard before writing when `!meta.wants_json`: ensures `UNKNOWN_FORMAT`
/// rescue won't proxy to Rails after a write.
pub async fn check_unknown_format_prewrite(call: &Call, meta: &Meta, ctx: &Context) -> Result<(), Fallback> {
    if call.ctx.api || meta.wants_json {
        return Ok(());
    }
    if call.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms)
        || meta.is_text_plain
        || (!meta.xhr && !ctx.english(call).await?)
    {
        return Err(Fallback::UNKNOWN_FORMAT);
    }
    Ok(())
}

/// `ActionController::RoutingError` raised from an API action (every
/// grading period route is under /api/v1): the generic `not_found` body.
pub fn routing_not_found(call: &Call) -> Outcome {
    Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)))
}

/// `ActiveRecord::RecordNotFound`: the API's JSON 404. Off the API Rails
/// renders its error page in `ctx` (or an XHR error with a report id).
pub fn not_found(call: &Call, ctx: &Context) -> Outcome {
    not_found_in_tab(call, ctx, None)
}

/// `require_context`'s `RecordNotFound`: [`not_found`] with no `@context`.
pub fn missing_context(call: &Call) -> Outcome {
    if !call.ctx.api {
        return Err(Fallback::NOT_FOUND);
    }
    Ok(call.error(ApiError::NotFound))
}

/// [`not_found`] under the controller's `active_tab`.
pub fn not_found_in_tab(call: &Call, ctx: &Context, tab: Option<&'static str>) -> Outcome {
    if !call.ctx.api {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(ctx.type_name(), ctx.id(), tab)));
    }
    Ok(call.error(ApiError::NotFound))
}
