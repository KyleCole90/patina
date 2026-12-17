//! The part of `routes::outcomes_rubrics::common` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics/common.rs.

use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows as db;
use canvas_db::outcomes_rubrics_rows::{AccountRow, CourseRow, OutcomeProficiencyRatingRow, OutcomeProficiencyRow};
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::{OutcomesRubricsScope, load as load_or};
use canvas_policy::Policy;
use canvas_serializers::{Need, Rows, View};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use crate::api::{ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub type Outcome = Result<Response, Fallback>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Account,
    Course,
    Global,
}

#[derive(Clone, Debug)]
pub enum ContextObj {
    Account(AccountRow),
    Course(CourseRow),
    Global,
}

impl ContextObj {
    pub fn context_pair(&self) -> Option<(&'static str, i64)> {
        match self {
            ContextObj::Account(a) => Some(("Account", a.id)),
            ContextObj::Course(c) => Some(("Course", c.id)),
            ContextObj::Global => None,
        }
    }

    pub fn root_account_id(&self, default_root: i64) -> i64 {
        match self {
            ContextObj::Account(a) => a.root_account_id.filter(|&r| r != 0).unwrap_or(a.id),
            ContextObj::Course(c) => c.root_account_id,
            ContextObj::Global => default_root,
        }
    }

    pub fn api_segment(&self) -> String {
        match self {
            ContextObj::Account(a) => format!("accounts/{}", canvas_core::id::GlobalId(a.id).to_param()),
            ContextObj::Course(c) => format!("courses/{}", canvas_core::id::GlobalId(c.id).to_param()),
            ContextObj::Global => "global".to_string(),
        }
    }

    pub fn course(&self) -> Option<&CourseRow> {
        match self {
            ContextObj::Course(c) => Some(c),
            _ => None,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            ContextObj::Account(a) => a.name.as_deref().unwrap_or("ROOT"),
            ContextObj::Course(c) => c.name.as_deref().unwrap_or("ROOT"),
            ContextObj::Global => "ROOT",
        }
    }
}

/// `ApplicationController`'s `require_user`, which runs before every other
/// filter of a controller that doesn't skip it.
pub fn require_user(call: &Call) -> Result<(), crate::api::Fallback> {
    match &call.ctx.login {
        Some(l) if l.pseudonym.is_some() => Ok(()),
        _ => Err(crate::api::Fallback::LOGIN_REQUIRED),
    }
}

/// `RecordNotFound` after `require_context`: Rails' 404 in `ctx` with `tab`.
pub fn not_found_in(ctx: &ContextObj, tab: Option<&'static str>) -> crate::api::Fallback {
    match ctx.context_pair() {
        Some((kind, id)) => crate::api::Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(kind, id, tab)),
        None => crate::api::Fallback::NOT_FOUND,
    }
}

/// `render_unauthorized_action` on a page route: Rails' 401 page (or the
/// login redirect) in `ctx` with `tab`.
pub fn unauthorized_in(ctx: &ContextObj, tab: Option<&'static str>) -> crate::api::Fallback {
    match ctx.context_pair() {
        Some((kind, id)) => crate::api::Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(kind, id, tab)),
        None => crate::api::Fallback::UNAUTHORIZED,
    }
}

pub fn unauthorized(call: &Call) -> Response {
    call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    })
}

pub fn iso8601_utc(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn opt_str(s: Option<String>) -> Value {
    match s {
        Some(v) => Value::String(v),
        None => Value::Null,
    }
}

pub fn opt_i64(n: Option<i64>) -> Value {
    match n {
        Some(v) => json!(v),
        None => Value::Null,
    }
}

pub fn parse_id(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(raw)?.unwrap_or(crate::api::find::NO_ROW))
}

/// `get_context` for Account, Course, or Global routes.
/// Returns `Ok(Err(Response))` for 404.
pub async fn load_context(
    call: &Call,
    scope: ScopeKind,
    raw_id: Option<&str>,
) -> Result<Result<ContextObj, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match scope {
        ScopeKind::Global => Ok(Ok(ContextObj::Global)),
        ScopeKind::Account => {
            let raw = raw_id.unwrap_or_default();
            let id = crate::api::find::account_id(&call.ctx, raw)
                .await?
                .ok_or(Fallback::NOT_FOUND)?;
            let Some(acct) = db::find_account(pool, id).await? else {
                return Err(Fallback::NOT_FOUND);
            };
            if acct.workflow_state == "deleted" {
                return Err(Fallback::NOT_FOUND);
            }
            Ok(Ok(ContextObj::Account(acct)))
        }
        ScopeKind::Course => {
            let raw = raw_id.unwrap_or_default();
            let Some(id) = crate::api::find::course_id(call, raw).await? else {
                return Err(Fallback::NOT_FOUND);
            };
            let Some(course) = db::find_course(pool, id).await? else {
                return Err(Fallback::NOT_FOUND);
            };
            if course.workflow_state == "deleted" && !crate::api::find::includes_deleted_courses(&call.ctx) {
                return Err(Fallback::NOT_FOUND);
            }
            Ok(Ok(ContextObj::Course(course)))
        }
    }
}

/// `Perm`: one request's policy facts + lazy feature-flag loader.
pub struct Perm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(
        call: &'a Call,
        mut group_scope: GroupScope,
        or_scope: &OutcomesRubricsScope,
    ) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        if let Some(u) = call.ctx.login.as_ref().map(|l| UserId(l.user.id)) {
            if !group_scope.users.contains(&u) {
                group_scope.users.push(u);
            }
        }
        group_scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = load_groups(pool, &group_scope).await?;
        load_or(pool, &mut facts, or_scope).await?;
        Ok(Perm {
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

    pub async fn ask<T>(&mut self, mut f: impl FnMut(&Policy<'_>) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| f(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn context_grants(
        &mut self,
        ctx: &ContextObj,
        user: Option<UserId>,
        right: &str,
    ) -> Result<bool, Fallback> {
        match ctx {
            ContextObj::Account(a) => {
                let id = AccountId(a.id);
                self.ask(|p| p.grants(p.account(id), user, right)).await
            }
            ContextObj::Course(c) => {
                let id = CourseId(c.id);
                self.ask(|p| p.grants(&p.facts.courses[&id], user, right)).await
            }
            ContextObj::Global => {
                let sa = self.facts.site_admin;
                self.ask(|p| p.grants(p.account(sa), user, right)).await
            }
        }
    }

    pub async fn context_grants_any(
        &mut self,
        ctx: &ContextObj,
        user: Option<UserId>,
        rights: &[&str],
    ) -> Result<bool, Fallback> {
        for &r in rights {
            if self.context_grants(ctx, user, r).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub async fn account_feature_enabled(
        &self,
        account_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let target = Target::account(&self.env, account_id).await?;
        Ok(self.env.feature_enabled(&target, flag).await?)
    }

    pub async fn course_feature_enabled(
        &self,
        course_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let target = Target::load(&self.env, canvas_db::feature_flags::ContextRef::Course(course_id))
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        Ok(self.env.feature_enabled(&target, flag).await?)
    }

    pub async fn site_admin_feature_enabled(&self, flag: &str) -> Result<bool, Fallback> {
        self.account_feature_enabled(self.facts.site_admin.0, flag).await
    }

    pub async fn user_feature_enabled(&self, user_id: i64, flag: &str) -> Result<bool, Fallback> {
        let target = Target::load(&self.env, canvas_db::feature_flags::ContextRef::User(user_id))
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        Ok(self.env.feature_enabled(&target, flag).await?)
    }
}

pub fn scope_for_context(ctx: &ContextObj, user: Option<UserId>) -> GroupScope {
    let mut s = GroupScope::default();
    if let Some(u) = user {
        s.users.push(u);
    }
    match ctx {
        ContextObj::Account(a) => s.accounts.push(AccountId(a.id)),
        ContextObj::Course(c) => {
            s.courses.push(CourseId(c.id));
            s.accounts.push(AccountId(c.account_id));
            s.accounts.push(AccountId(c.root_account_id));
        }
        ContextObj::Global => {}
    }
    s
}

/// Serialize one user using `canvas_serializers::user::user_json_in_account` (Account context).
pub async fn serialize_user_json_in_account(
    call: &Call,
    user_id: i64,
    viewer_override: Option<i64>,
    account_id: i64,
    includes: &[String],
    excludes: &[String],
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let need = Need {
        users: vec![user_id],
        account_json: vec![account_id],
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let viewer = viewer_override.or_else(|| call.ctx.login.as_ref().map(|l| l.user.id));
    let mut scope = rows.policy_scope(viewer, call.ctx.domain_root_account.id);
    scope.accounts.push(AccountId(account_id));
    let mut perm = Perm::load(call, scope, &OutcomesRubricsScope::default()).await?;
    let obj = perm
        .ask(|p| {
            let v = View {
                p,
                rows: &rows,
                viewer,
                domain_root: call.ctx.domain_root_account.id,
                origin: &call.origin,
            };
            v.user_json_in_account(user_id, account_id, includes, excludes)
        })
        .await?
        .map_err(Fallback::from)?;
    Ok(Value::Object(obj))
}

// ============================================================================
// Outcome YAML `data[:rubric_criterion]` & rating defaults
// ============================================================================

#[derive(Clone, Debug)]
pub struct OutcomeRating {
    pub description: String,
    pub points: f64,
    pub mastery: Option<bool>,
    pub color: Option<String>,
}

#[derive(Clone, Debug)]
pub struct OutcomeCriterion {
    pub description: String,
    pub ratings: Vec<OutcomeRating>,
    pub mastery_points: Option<f64>,
    pub points_possible: Option<f64>,
}

impl OutcomeCriterion {
    pub fn default_criterion() -> Self {
        OutcomeCriterion {
            description: "No Description".into(),
            ratings: vec![
                OutcomeRating {
                    description: "Exceeds Expectations".into(),
                    points: 5.0,
                    mastery: None,
                    color: None,
                },
                OutcomeRating {
                    description: "Meets Expectations".into(),
                    points: 3.0,
                    mastery: None,
                    color: None,
                },
                OutcomeRating {
                    description: "Does Not Meet Expectations".into(),
                    points: 0.0,
                    mastery: None,
                    color: None,
                },
            ],
            mastery_points: Some(3.0),
            points_possible: Some(5.0),
        }
    }

    /// `data && data[:rubric_criterion]`: the stored criterion, without the
    /// default one [`Self::from_yaml`] falls back to.
    pub fn stored(data: Option<&str>) -> Result<Option<OutcomeCriterion>, Fallback> {
        let Some(raw) = data.filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        let doc = crate::api::raised::yaml(raw)?;
        if doc.get("rubric_criterion").is_none() {
            return Ok(None);
        }
        Self::from_yaml(data).map(Some)
    }

    pub fn from_yaml(data: Option<&str>) -> Result<OutcomeCriterion, Fallback> {
        let Some(raw) = data.filter(|s| !s.trim().is_empty()) else {
            return Ok(Self::default_criterion());
        };
        let doc = crate::api::raised::yaml(raw)?;
        let Some(crit) = doc.get("rubric_criterion") else {
            return Ok(Self::default_criterion());
        };
        let description = crit
            .get("description")
            .and_then(Yaml::as_str)
            .unwrap_or("No Description")
            .to_string();
        let mastery_points = crit.get("mastery_points").and_then(Yaml::as_f64);
        let points_possible = crit.get("points_possible").and_then(Yaml::as_f64);
        let mut ratings = Vec::new();
        if let Some(arr) = crit.get("ratings").and_then(Yaml::as_array) {
            for r in arr {
                let desc = r
                    .get("description")
                    .and_then(Yaml::as_str)
                    .unwrap_or("")
                    .to_string();
                let pts = r.get("points").and_then(Yaml::as_f64).unwrap_or(0.0);
                let mastery = r.get("mastery").and_then(Yaml::as_bool);
                let color = r.get("color").and_then(Yaml::as_str).map(str::to_string);
                ratings.push(OutcomeRating {
                    description: desc,
                    points: pts,
                    mastery,
                    color,
                });
            }
        }
        Ok(OutcomeCriterion {
            description,
            ratings,
            mastery_points,
            points_possible,
        })
    }

    pub fn to_yaml_value(&self) -> Yaml {
        let ratings: Vec<Yaml> = self
            .ratings
            .iter()
            .map(|r| {
                let mut entries = vec![
                    (Yaml::Symbol("description".into()), Yaml::Str(r.description.clone())),
                    (Yaml::Symbol("points".into()), Yaml::Float(r.points)),
                ];
                if let Some(m) = r.mastery {
                    entries.push((Yaml::Symbol("mastery".into()), Yaml::Bool(m)));
                }
                if let Some(c) = &r.color {
                    entries.push((Yaml::Symbol("color".into()), Yaml::Str(c.clone())));
                }
                Yaml::Hash(entries)
            })
            .collect();
        let mut entries = vec![
            (
                Yaml::Symbol("description".into()),
                Yaml::Str(self.description.clone()),
            ),
            (Yaml::Symbol("ratings".into()), Yaml::Array(ratings)),
        ];
        if let Some(mp) = self.mastery_points {
            entries.push((Yaml::Symbol("mastery_points".into()), Yaml::Float(mp)));
        }
        entries.push((
            Yaml::Symbol("points_possible".into()),
            self.points_possible.map_or(Yaml::Nil, Yaml::Float),
        ));
        Yaml::Hash(entries)
    }

    pub fn encode_into_data(&self, existing: Option<&str>) -> Result<String, Fallback> {
        let mut root_entries = match existing.filter(|s| !s.trim().is_empty()) {
            Some(raw) => match crate::api::raised::yaml(raw)? {
                Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => entries,
                Yaml::Nil => vec![],
                other => return Err(symbol_key_error(&other)?),
            },
            None => vec![],
        };
        let crit_val = self.to_yaml_value();
        if let Some((_, slot)) = root_entries.iter_mut().find(|(k, _)| {
            matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "rubric_criterion")
        }) {
            *slot = crit_val;
        } else {
            root_entries.push((Yaml::Symbol("rubric_criterion".into()), crit_val));
        }
        Ok(yaml::encode(&Yaml::Hash(root_entries)))
    }
}

/// Format a numeric JSON value matching Ruby: integer-like values stored as Integer in YAML
/// vs Float. For `OutcomeCriterion` defaults, Ruby stores integers `5, 3, 0`; after `rubric_criterion=`
/// it stores Floats (`5.0`). `serde_json::json!(f64)` writes `5.0`, whereas if a number came
/// from an Integer YAML node, we preserve integer formatting? Wait: `points` in `OutcomeProficiencyRating`
/// is `double precision` (`f64` -> `4.0`). In `LearningOutcome.default_rubric_criterion`, `points` is `5` (`i64`),
/// while after `rubric_criterion=` it is `5.0` (`f64`). Let's check: in JSON equality Ruby `5 == 5.0` is true,
/// and for byte-exact HTTP parity we can keep `yaml_number` if needed!
pub fn json_number_f64(v: f64) -> Value {
    serde_json::Number::from_f64(v)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

// ============================================================================
// Resolved Proficiency & Calculation Method
// ============================================================================

#[derive(Clone, Debug)]
pub struct ResolvedProficiency {
    pub row: OutcomeProficiencyRow,
    pub ratings: Vec<OutcomeProficiencyRatingRow>,
}

impl ResolvedProficiency {
    pub fn points_possible(&self) -> Option<f64> {
        self.ratings.first().map(|r| r.points)
    }

    pub fn mastery_points(&self) -> Option<f64> {
        self.ratings.iter().find(|r| r.mastery).map(|r| r.points)
    }

    pub fn ratings_as_outcome_ratings(&self) -> Vec<OutcomeRating> {
        self.ratings
            .iter()
            .map(|r| OutcomeRating {
                description: r.description.clone(),
                points: r.points,
                mastery: Some(r.mastery),
                color: Some(r.color.clone()),
            })
            .collect()
    }
}

/// `context.resolved_outcome_proficiency`.
/// If `account_level_mastery_scales` is enabled and no row exists in the chain, Rails
/// calls `OutcomeProficiency.find_or_create_default!(root)` (a write on read).
pub async fn resolved_outcome_proficiency(
    call: &Call,
    perm: &Perm<'_>,
    ctx: &ContextObj,
) -> Result<Option<ResolvedProficiency>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let chain_accounts: Vec<i64> = match ctx {
        ContextObj::Course(c) => {
            if let Some(p) = db::find_outcome_proficiency(pool, "Course", c.id, true).await? {
                let ratings = db::proficiency_ratings(pool, p.id).await?;
                return Ok(Some(ResolvedProficiency { row: p, ratings }));
            }
            db::account_chain_ids(pool, c.account_id).await?
        }
        ContextObj::Account(a) => db::account_chain_ids(pool, a.id).await?,
        ContextObj::Global => return Ok(None),
    };

    for &aid in &chain_accounts {
        if let Some(p) = db::find_outcome_proficiency(pool, "Account", aid, true).await? {
            let ratings = db::proficiency_ratings(pool, p.id).await?;
            return Ok(Some(ResolvedProficiency { row: p, ratings }));
        }
    }

    if let Some(&root_id) = chain_accounts.last() {
        if perm
            .account_feature_enabled(root_id, "account_level_mastery_scales")
            .await?
        {
            let (p, ratings) = canvas_db::outcomes_rubrics_writes::find_or_create_default_outcome_proficiency(
                pool,
                "Account",
                root_id,
                root_id,
                call.ctx.clock.now_naive(),
            )
            .await?;
            return Ok(Some(ResolvedProficiency { row: p, ratings }));
        }
    }
    Ok(None)
}

/// `context.resolved_outcome_calculation_method`.
pub async fn resolved_outcome_calculation_method(
    call: &Call,
    perm: &Perm<'_>,
    ctx: &ContextObj,
) -> Result<Option<db::OutcomeCalculationMethodRow>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let chain_accounts = match ctx {
        ContextObj::Course(c) => {
            if let Some(m) = db::find_outcome_calculation_method(pool, "Course", c.id).await? {
                return Ok(Some(m));
            }
            db::account_chain_ids(pool, c.account_id).await?
        }
        ContextObj::Account(a) => db::account_chain_ids(pool, a.id).await?,
        ContextObj::Global => return Ok(None),
    };

    for &aid in &chain_accounts {
        if let Some(m) = db::find_outcome_calculation_method(pool, "Account", aid).await? {
            return Ok(Some(m));
        }
    }

    if let Some(&root_id) = chain_accounts.last() {
        if perm
            .account_feature_enabled(root_id, "account_level_mastery_scales")
            .await?
        {
            let cm = canvas_db::outcomes_rubrics_writes::find_or_create_default_outcome_calculation_method(
                pool,
                "Account",
                root_id,
                root_id,
                call.ctx.clock.now_naive(),
            )
            .await?;
            return Ok(Some(cm));
        }
    }
    Ok(None)
}

/// A serialized attribute was indexed by a symbol, as in data[:rubric_criterion].
pub fn symbol_key_error(value: &Yaml) -> Result<Fallback, Fallback> {
    Ok(match value {
        Yaml::Array(_) | Yaml::Int(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
        Yaml::Str(_) | Yaml::Symbol(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
        other => Fallback::no_method_on("[]", &crate::api::Param::from_json(crate::api::raised::yaml_as_json(other)?)),
    })
}
