//! `FeatureFlags#lookup_feature_flag` and what it builds on
//! (`lib/feature_flags.rb`, `lib/feature.rb`, `app/models/feature_flag.rb`).

use canvas_db::PgPool;
use canvas_db::feature_flags::{self as rows, ChainAccount, ContextRef, FlagCourse, FlagRow};
use serde_json::{Map, Value, json};

use crate::defs::{AppliesTo, Definition, Registry, State};

#[derive(Debug)]
pub enum EvalError {
    Db(canvas_db::Error),
    /// Rails would decide this with code the port doesn't have yet.
    Unported(&'static str),
}

impl From<canvas_db::Error> for EvalError {
    fn from(e: canvas_db::Error) -> EvalError {
        EvalError::Db(e)
    }
}

/// What one request evaluates flags against.
pub struct Env<'a> {
    pub pool: &'a PgPool,
    pub registry: &'a Registry,
    /// `Account.site_admin`, when it exists.
    pub site_admin_id: Option<i64>,
    pub domain_root_account_id: Option<i64>,
    /// `Rails.env.local?`: development or test.
    pub local: bool,
}

/// A context with what flag lookup reads about it, loaded once.
#[derive(Clone, Debug)]
pub struct Target {
    pub context: ContextRef,
    pub kind: Kind,
    /// `feature_flag_account_ids`: the accounts whose flags apply above this
    /// context, highest (site admin) first.
    pub flag_accounts: Vec<i64>,
    /// `account_chain` without site admin: an account and its parents, or
    /// a course's account and its parents. Empty for a user.
    pub chain: Vec<ChainAccount>,
    /// `root_account`, for an account or course.
    pub root_account: Option<ChainAccount>,
    /// Every flag on `flag_accounts` and on the context itself.
    flags: Vec<FlagRow>,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Account { account: ChainAccount, site_admin: bool },
    Course { course: FlagCourse },
    User(i64),
}

/// What `lookup_feature_flag` returns: a definition (`default?`) or a flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// The definition, or `clone_for_cache` of it.
    Default(State),
    Row(FlagRow),
    /// `feature_flags.temp_record`: an unsaved `off` flag on a root account
    /// that hasn't opted in to a `root_opt_in` feature.
    Virtual { context: ContextRef, state: State },
}

impl Resolved {
    pub fn state(&self) -> &str {
        match self {
            Resolved::Default(s) | Resolved::Virtual { state: s, .. } => s.as_str(),
            Resolved::Row(r) => &r.state,
        }
    }

    fn parsed(&self) -> Option<State> {
        State::parse(self.state())
    }

    pub fn enabled(&self) -> bool {
        self.parsed().is_some_and(State::enabled)
    }

    pub fn can_override(&self) -> bool {
        self.parsed().is_some_and(State::can_override)
    }

    pub fn default(&self) -> bool {
        matches!(self, Resolved::Default(_))
    }

    /// `Feature#hidden?`; a flag is never hidden.
    pub fn hidden(&self) -> bool {
        matches!(self, Resolved::Default(State::Hidden))
    }

    pub fn context(&self) -> Option<ContextRef> {
        match self {
            Resolved::Default(_) => None,
            Resolved::Row(r) => r.context(),
            Resolved::Virtual { context, .. } => Some(*context),
        }
    }

    /// `locked?(query_context)`.
    pub fn locked(&self, query: ContextRef) -> bool {
        match self {
            Resolved::Default(_) => !self.can_override() && !self.hidden(),
            _ => !self.can_override() && self.context() != Some(query),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Lookup {
    pub override_hidden: bool,
    pub inherited_only: bool,
    /// Rails defaults this to true.
    pub hide_shadowed: bool,
}

impl Target {
    pub async fn load(env: &Env<'_>, context: ContextRef) -> Result<Option<Target>, EvalError> {
        let (kind, chain) = match context {
            ContextRef::Account(id) => {
                let chain = rows::account_chain(env.pool, id).await?;
                let Some(account) = chain.first().cloned() else {
                    return Ok(None);
                };
                let site_admin = Some(id) == env.site_admin_id;
                (Kind::Account { account, site_admin }, chain)
            }
            ContextRef::Course(id) => {
                let Some(course) = rows::course(env.pool, id).await? else {
                    return Ok(None);
                };
                let chain = rows::account_chain(env.pool, course.account_id).await?;
                (Kind::Course { course }, chain)
            }
            ContextRef::User(id) => (Kind::User(id), Vec::new()),
        };
        let root_account = chain.iter().find(|a| a.root()).cloned();
        let flag_accounts = match &kind {
            Kind::User(_) => env.site_admin_id.into_iter().collect(),
            Kind::Account { site_admin: true, .. } => Vec::new(),
            _ => {
                // account_chain(include_site_admin: true), minus an account itself, reversed
                let mut ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
                if let Some(sa) = env.site_admin_id {
                    if ids.last() != Some(&sa) {
                        ids.push(sa);
                    }
                }
                if matches!(kind, Kind::Account { .. }) {
                    ids.remove(0);
                }
                ids.reverse();
                ids
            }
        };
        let mut contexts: Vec<ContextRef> =
            flag_accounts.iter().map(|&id| ContextRef::Account(id)).collect();
        contexts.push(context);
        let flags = rows::all_for_contexts(env.pool, &contexts).await?;
        Ok(Some(Target {
            context,
            kind,
            flag_accounts,
            chain,
            root_account,
            flags,
        }))
    }

    /// An account that must exist, as a hook reaches it.
    pub async fn account(env: &Env<'_>, id: i64) -> Result<Target, EvalError> {
        Target::existing(env, ContextRef::Account(id)).await
    }

    /// A context whose row the caller already read this request. Accounts
    /// and courses are only soft-deleted and their account ids are foreign
    /// keys, so the row is gone only after a hard delete mid-request.
    pub async fn existing(env: &Env<'_>, context: ContextRef) -> Result<Target, EvalError> {
        Target::load(env, context)
            .await?
            .ok_or(EvalError::Db(canvas_db::Error::RowNotFound))
    }

    pub fn is_root_account(&self) -> bool {
        matches!(&self.kind, Kind::Account { account, .. } if account.root())
    }

    pub fn is_site_admin(&self) -> bool {
        matches!(self.kind, Kind::Account { site_admin: true, .. })
    }

    /// `Feature#applies_to_object`.
    pub fn applies(&self, to: AppliesTo) -> bool {
        let account = matches!(self.kind, Kind::Account { .. });
        match to {
            AppliesTo::SiteAdmin => self.is_site_admin(),
            AppliesTo::RootAccount => self.is_root_account(),
            AppliesTo::Account => account,
            AppliesTo::Course => account || matches!(self.kind, Kind::Course { .. }),
            AppliesTo::User => matches!(self.kind, Kind::User(_)) || self.is_site_admin(),
        }
    }

    /// `Feature.applicable_features`: the `applies_to` values listed for this context.
    pub fn applicable(&self, to: AppliesTo) -> bool {
        match self.kind {
            Kind::Account { site_admin, .. } => match to {
                AppliesTo::Account | AppliesTo::Course => true,
                AppliesTo::RootAccount => self.is_root_account(),
                AppliesTo::User | AppliesTo::SiteAdmin => site_admin,
            },
            Kind::Course { .. } => to == AppliesTo::Course,
            Kind::User(_) => to == AppliesTo::User,
        }
    }

    fn flag(&self, context: ContextRef, feature: &str) -> Option<&FlagRow> {
        self.flags
            .iter()
            .find(|f| f.feature == feature && f.context() == Some(context))
    }
}

impl Env<'_> {
    /// `context.lookup_feature_flag(feature, ...)`. `Ok(None)` when the
    /// feature doesn't apply or isn't visible here. Unknown features are `None`
    /// too; Rails raises for them.
    pub async fn lookup(
        &self,
        target: &Target,
        feature: &str,
        opts: Lookup,
    ) -> Result<Option<Resolved>, EvalError> {
        let Some(def) = self.registry.get(feature) else {
            return Ok(None);
        };
        if !target.applies(def.applies_to) || (def.shadow && opts.hide_shadowed) {
            return Ok(None);
        }
        if let Some(hook) = def.visible_on {
            if !hook.call(self, target).await? {
                return Ok(None);
            }
        }
        Ok(resolve(def, target, opts, self.site_admin_id))
    }

    /// `feature_enabled?`.
    pub async fn feature_enabled(&self, target: &Target, feature: &str) -> Result<bool, EvalError> {
        if target.context.id() == 0 {
            return Ok(false);
        }
        Ok(self
            .lookup(target, feature, Lookup::default())
            .await?
            .is_some_and(|f| f.enabled()))
    }

    /// `feature_allowed?`.
    pub async fn feature_allowed(&self, target: &Target, feature: &str) -> Result<bool, EvalError> {
        Ok(self
            .lookup(target, feature, Lookup::default())
            .await?
            .is_some_and(|f| f.enabled() || f.can_override()))
    }

    /// `Account.site_admin.grants_right?(user, :read)`: a non-deleted
    /// `account_users` row on site admin. TODO(policy): call policy's grant.
    pub async fn site_admin_reader(&self, user: Option<i64>) -> Result<bool, EvalError> {
        match (user, self.site_admin_id) {
            (Some(user), Some(sa)) => {
                Ok(canvas_db::grants::has_account_user(self.pool, user, &[sa]).await?)
            }
            _ => Ok(false),
        }
    }

    /// `Feature.transitions(feature, user, context, from)`.
    pub async fn transitions(
        &self,
        def: &Definition,
        user: Option<i64>,
        target: &Target,
        from: &str,
    ) -> Result<Map<String, Value>, EvalError> {
        let mut states = vec![State::Off, State::On];
        if matches!(target.kind, Kind::Account { .. }) {
            states.extend([State::Allowed, State::AllowedOn]);
        }
        let mut t = Map::new();
        for s in states.into_iter().filter(|s| s.as_str() != from) {
            let locked = s.can_override()
                && ((def.applies_to == AppliesTo::RootAccount
                    && target.is_root_account()
                    && !target.is_site_admin())
                    || def.applies_to == AppliesTo::SiteAdmin);
            t.insert(s.as_str().into(), json!({ "locked": locked }));
        }
        if let Some(hook) = def.custom_transition {
            hook.call(self, user, target, from, &mut t).await?;
        }
        Ok(t)
    }

    /// `FeatureFlag#unhides_feature?` for a flag on `flag_context`.
    pub async fn unhides_feature(
        &self,
        def: &Definition,
        flag_context: ContextRef,
    ) -> Result<bool, EvalError> {
        if !def.hidden() {
            return Ok(false);
        }
        if flag_context == ContextRef::Account(self.site_admin_id.unwrap_or(-1)) {
            return Ok(true);
        }
        let Some(ctx) = Target::load(self, flag_context).await? else {
            return Ok(false);
        };
        let Some(&parent) = ctx.flag_accounts.last() else {
            return Ok(true);
        };
        let parent = Target::account(self, parent).await?;
        let opts = Lookup {
            override_hidden: true,
            ..Lookup::default()
        };
        Ok(Box::pin(self.lookup(&parent, &def.feature, opts))
            .await?
            .is_none_or(|f| f.hidden()))
    }
}

/// The part of `lookup_feature_flag` after the applies/visible checks: walk
/// the flags from site admin down, stopping at the first that can't be
/// overridden, then apply the `root_opt_in` rule.
fn resolve(def: &Definition, target: &Target, opts: Lookup, site_admin: Option<i64>) -> Option<Resolved> {
    if !def.state.can_override() && !def.hidden() {
        return Some(Resolved::Default(def.state));
    }
    let site_admin_target = target.is_site_admin();
    let mut found = (!def.hidden() || site_admin_target || opts.override_hidden)
        .then_some(Resolved::Default(def.state));

    let mut contexts: Vec<ContextRef> =
        target.flag_accounts.iter().map(|&id| ContextRef::Account(id)).collect();
    if !contexts.contains(&target.context) {
        contexts.push(target.context);
    }
    if opts.inherited_only {
        contexts.retain(|c| *c != target.context);
    }
    for c in contexts {
        if let Some(flag) = target.flag(c, &def.feature) {
            let flag = Resolved::Row(flag.clone());
            let stop = !flag.can_override();
            found = Some(flag);
            if stop {
                break;
            }
        }
    }

    if let Some(f) = &found {
        let on_site_admin = site_admin.is_some_and(|sa| f.context() == Some(ContextRef::Account(sa)));
        if (f.state() == "allowed" || f.hidden())
            && def.root_opt_in()
            && !site_admin_target
            && (f.default() || on_site_admin)
        {
            if target.is_root_account() {
                if !f.hidden() {
                    found = Some(Resolved::Virtual {
                        context: target.context,
                        state: State::Off,
                    });
                }
            } else {
                return None;
            }
        }
    }
    found
}
