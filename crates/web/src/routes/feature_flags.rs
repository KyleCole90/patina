//! `FeatureFlagsController`: index, show, and enabled_features for
//! accounts, courses, and users (`app/controllers/feature_flags_controller.rb`,
//! `lib/api/v1/feature_flag.rb`). The writes are in `writes`.

mod writes;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::accounts;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Definition, Env, EvalError, Kind, Lookup, Resolved, Target};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

pub use writes::routes;

#[derive(Clone, Copy)]
enum Scope {
    Account,
    Course,
    User,
}

impl Scope {
    fn segment(self) -> &'static str {
        match self {
            Scope::Account => "accounts",
            Scope::Course => "courses",
            Scope::User => "users",
        }
    }
}

macro_rules! scoped {
    ($name:ident, $scope:expr, $action:ident) => {
        pub async fn $name(
            State(app): State<AppState>,
            Path(params): Path<Vec<(String, String)>>,
            req: Request,
        ) -> Response {
            api::serve(app, req, move |call| $action(call, $scope, params)).await
        }
    };
}

scoped!(account_index, Scope::Account, index);
scoped!(course_index, Scope::Course, index);
scoped!(user_index, Scope::User, index);
scoped!(account_enabled, Scope::Account, enabled_features);
scoped!(course_enabled, Scope::Course, enabled_features);
scoped!(user_enabled, Scope::User, enabled_features);
scoped!(account_show, Scope::Account, show);
scoped!(course_show, Scope::Course, show);
scoped!(user_show, Scope::User, show);

impl From<EvalError> for Fallback {
    fn from(e: EvalError) -> Fallback {
        match e {
            EvalError::Unported(what) => Fallback(what),
            EvalError::Db(e) => {
                tracing::error!("feature flags: {e}");
                Fallback("database error")
            }
        }
    }
}

impl From<canvas_db::Error> for Fallback {
    fn from(e: canvas_db::Error) -> Fallback {
        EvalError::Db(e).into()
    }
}

/// The request after `require_user`, `get_context`, and
/// `authorized_action(@context, @current_user, :read)`.
struct Authorized<'a> {
    env: Env<'a>,
    target: Target,
    user: i64,
    /// `can_read_site_admin?`
    site_admin_reader: bool,
}

type Outcome = Result<Response, Fallback>;

/// The request after `require_user` and `get_context`.
struct Loaded<'a> {
    env: Env<'a>,
    target: Target,
    user: i64,
}

async fn load_context<'a>(
    call: &'a Call,
    scope: Scope,
    params: &[(String, String)],
) -> Result<Result<Loaded<'a>, ApiError>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(ApiError::Unauthenticated));
    };
    let user = login.user.id;
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin_id = accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let raw = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let context = match (scope, raw) {
        (Scope::Account, "self") => ContextRef::Account(call.ctx.domain_root_account.id),
        (Scope::Account, "site_admin") => match site_admin_id {
            Some(id) => ContextRef::Account(id),
            None => return Err(Fallback("Account.site_admin creation")),
        },
        (Scope::Account, "default") => {
            match accounts::special(pool, "default").await? {
                Some(a) => ContextRef::Account(a.id),
                None => return Err(Fallback("Account.default creation")),
            }
        }
        (Scope::User, "self") => ContextRef::User(user),
        (scope, raw) => {
            let Some(id) = GlobalId::parse(raw) else {
                return Err(Fallback("api_find with a non-numeric id"));
            };
            if id.shard() != 0 {
                return Err(Fallback("cross-shard id"));
            }
            match scope {
                Scope::Account => ContextRef::Account(id.0),
                Scope::Course => ContextRef::Course(id.0),
                Scope::User => ContextRef::User(id.0),
            }
        }
    };
    let Some(target) = Target::load(&env, context).await? else {
        return Ok(Err(ApiError::NotFound));
    };
    // `Account.active`, `Course.active`, `User.active`
    let deleted = match &target.kind {
        Kind::Account { account, .. } => account.workflow_state == "deleted",
        Kind::Course { course } => course.workflow_state == "deleted",
        Kind::User(_) => canvas_db::users::find(pool, context.id())
            .await?
            .is_none_or(|u| u.workflow_state == "deleted"),
    };
    if deleted {
        if matches!(target.kind, Kind::Course { .. })
            && matches!(login.source, crate::Source::Token(_))
        {
            return Err(Fallback("deleted course with a token"));
        }
        return Ok(Err(ApiError::NotFound));
    }
    Ok(Ok(Loaded { env, target, user }))
}

async fn authorize<'a>(
    call: &'a Call,
    scope: Scope,
    params: &[(String, String)],
) -> Result<Result<Authorized<'a>, ApiError>, Fallback> {
    let Loaded { env, target, user } = match load_context(call, scope, params).await? {
        Ok(l) => l,
        Err(e) => return Ok(Err(e)),
    };
    match grants_read(&env, &target, user).await? {
        Grant::Yes => {}
        Grant::No => return Ok(Err(ApiError::Unauthorized)),
        // other `given` blocks that grant :read live in Rails for now
        Grant::Unknown => return Err(Fallback("read grant not ported")),
    }
    let site_admin_reader = env.site_admin_reader(Some(user)).await?;
    Ok(Ok(Authorized {
        env,
        target,
        user,
        site_admin_reader,
    }))
}

enum Grant {
    Yes,
    No,
    /// Not granted by the blocks ported so far; Rails has more.
    Unknown,
}

/// `context.grants_right?(user, :read)`, from the `given` blocks ported so
/// far. Account has all of its :read blocks; Course and User only one each.
/// TODO(policy): call policy's grant.
async fn grants_read(env: &Env<'_>, target: &Target, user: i64) -> Result<Grant, Fallback> {
    let grant = |yes: bool, complete: bool| match (yes, complete) {
        (true, _) => Grant::Yes,
        (false, true) => Grant::No,
        (false, false) => Grant::Unknown,
    };
    Ok(match &target.kind {
        // an account_users row on an active account in the chain
        // (`permitted_for_account?` always succeeds), or an admin enrollment
        // in one of its courses (not on site admin)
        Kind::Account { account, site_admin } => {
            let mut ids: Vec<i64> = target
                .chain
                .iter()
                .filter(|a| a.workflow_state == "active")
                .map(|a| a.id)
                .collect();
            ids.extend(env.site_admin_id);
            let yes = canvas_db::grants::has_account_user(env.pool, user, &ids).await?
                || (!site_admin
                    && canvas_db::grants::has_admin_enrollment_in_account(env.pool, account.id, user)
                        .await?);
            grant(yes, true)
        }
        // `(available? || completed?) && has_not_inactive_enrollment`
        Kind::Course { course } => grant(
            matches!(course.workflow_state.as_str(), "available" | "completed")
                && canvas_db::grants::has_not_inactive_enrollment(env.pool, course.id, user)
                    .await?,
            false,
        ),
        // `given { |user| user == self }`
        Kind::User(id) => grant(*id == user, false),
    })
}

/// `Feature.applicable_features(context, type:)`.
fn applicable<'r>(a: &Authorized<'r>, kind: Option<&str>) -> Vec<&'r Definition> {
    a.env
        .registry
        .all()
        .iter()
        .filter(|d| a.target.applicable(d.applies_to) && kind.is_none_or(|k| d.kind == k))
        .collect()
}

async fn index(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let features = applicable(&a, call.params.get("type"));
    let Some(page) = Page::from_params(&call.params, features.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let hide_inherited = call.params.boolean("hide_inherited_enabled");
    let opts = Lookup {
        override_hidden: a.site_admin_reader,
        hide_shadowed: !a.site_admin_reader,
        ..Lookup::default()
    };
    let mut out = Vec::new();
    for def in page.slice(&features) {
        let Some(flag) = a.env.lookup(&a.target, &def.feature, opts).await? else {
            continue;
        };
        if hide_inherited && flag.enabled() && flag.locked(a.target.context) {
            continue;
        }
        let mut json = def.feature_json();
        json["feature_flag"] = flag_json(&a, def, &flag).await?;
        out.push(json);
    }
    // polymorphic_url([:api_v1, @context, :features]); site admin's to_param is "site_admin"
    let param = match a.target.is_site_admin() {
        true => "site_admin".to_string(),
        false => a.target.context.id().to_string(),
    };
    let base = format!("{}/api/v1/{}/{param}/features", call.origin, scope.segment());
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn enabled_features(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let mut names = Vec::new();
    for def in applicable(&a, None) {
        let flag = a.env.lookup(&a.target, &def.feature, Lookup::default()).await?;
        if flag.is_some_and(|f| f.enabled()) {
            names.push(Value::String(def.feature.clone()));
        }
    }
    Ok(call.json(Value::Array(names)))
}

async fn show(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let feature = params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default();
    if !a.env.registry.exists(feature) {
        return Ok(call.error(ApiError::NotFound));
    }
    let opts = Lookup {
        override_hidden: a.site_admin_reader,
        hide_shadowed: !a.site_admin_reader,
        ..Lookup::default()
    };
    let (Some(def), Some(flag)) = (
        a.env.registry.get(feature),
        a.env.lookup(&a.target, feature, opts).await?,
    ) else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(flag_json(&a, def, &flag).await?))
}

/// `feature_flag_json(flag, context, current_user, session)`.
async fn flag_json(a: &Authorized<'_>, def: &Definition, flag: &Resolved) -> Result<Value, Fallback> {
    let ctx = a.target.context;
    let mut h = Map::new();
    match flag {
        Resolved::Default(_) => {
            h.insert("feature".into(), json!(def.feature));
            h.insert("state".into(), json!(flag.state()));
        }
        _ => {
            let fc = flag.context().ok_or(Fallback("flag on an unknown context type"))?;
            h.insert("feature".into(), json!(def.feature));
            h.insert("context_id".into(), json!(fc.id()));
            h.insert("context_type".into(), json!(fc.type_name()));
            h.insert("state".into(), json!(flag.state()));
            h.insert("locking_account_id".into(), Value::Null);
        }
    }
    let transitions = a
        .env
        .transitions(def, Some(a.user), &a.target, flag.state())
        .await?;
    h.insert("transitions".into(), Value::Object(transitions));
    h.insert("locked".into(), json!(flag.locked(ctx)));
    if a.site_admin_reader {
        let hidden = flag.hidden()
            || (!flag.default()
                && flag.context() == Some(ctx)
                && a.env.unhides_feature(def, ctx).await?);
        h.insert("hidden".into(), json!(hidden));
    }
    let inherited = Lookup {
        inherited_only: true,
        ..Lookup::default()
    };
    let parent = a.env.lookup(&a.target, &def.feature, inherited).await?;
    h.insert(
        "parent_state".into(),
        parent.map_or(Value::Null, |p| json!(p.state())),
    );
    Ok(Value::Object(h))
}
