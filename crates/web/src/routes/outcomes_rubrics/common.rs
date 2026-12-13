//! Shared helpers, context loading, policy wrapper, YAML rubric/outcome codecs,
//! and JSON serializers for the `outcomes-rubrics` route group.

use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows::{
    self as db, AccountRow, ContentTagRow, CourseRow, LearningOutcomeGroupRow, LearningOutcomeRow,
    OutcomeCalculationMethodRow, OutcomeProficiencyRatingRow, OutcomeProficiencyRow,
};
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::{OutcomesRubricsScope, load as load_or};
use canvas_policy::Policy;
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, View};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::{ApiError, Call, Fallback, Page, Params};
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
            ContextObj::Account(a) => format!("accounts/{}", a.id),
            ContextObj::Course(c) => format!("courses/{}", c.id),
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

#[derive(Clone)]
pub(super) struct Rejection(pub String);

/// `reject!(cause, status)` (`lib/request_error.rb`).
pub fn reject(call: &Call, status: StatusCode, message: impl Into<String>) -> Response {
    let status_str = match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::UNAUTHORIZED => "unauthorized",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::UNPROCESSABLE_ENTITY => "unprocessable_entity",
        _ => "internal_server_error",
    };
    let message = message.into();
    let mut response = call.error(ApiError::Json(
        status,
        json!({ "status": status_str, "message": message }),
    ));
    response.extensions_mut().insert(Rejection(message));
    response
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

pub fn opt_time(dt: Option<NaiveDateTime>) -> Value {
    match dt {
        Some(v) => Value::String(iso8601_utc(v)),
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
            if course.workflow_state == "deleted" {
                crate::api::find::deleted_course(&call.ctx)?;
                return Err(Fallback::NOT_FOUND);
            }
            Ok(Ok(ContextObj::Course(course)))
        }
    }
}

/// `Perm`: one request's policy facts + lazy feature-flag loader.
pub struct Perm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    now: NaiveDateTime,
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

/// `Api.jsonapi_meta(collection, self, base_url)`.
pub fn jsonapi_meta(page: &Page, base_url: &str, params: &Params) -> Value {
    let links = page.links(base_url, params);
    let mut meta = Map::new();
    meta.insert("per_page".into(), json!(page.per_page));
    let mut current_url = String::new();
    for (rel, url) in links {
        if rel == "current" {
            current_url = url.clone();
        }
        meta.insert(rel.into(), Value::String(url));
    }
    meta.insert("page".into(), json!(page.current as i64));
    let template = replace_page_param(&current_url);
    meta.insert("template".into(), Value::String(template));
    meta.insert("count".into(), json!(page.total));
    meta.insert("page_count".into(), json!(page.last() as i64));
    json!({ "pagination": Value::Object(meta) })
}

fn replace_page_param(url: &str) -> String {
    if let Some(idx) = url.find("page=") {
        let start = idx + 5;
        let end = url[start..]
            .find(|c: char| !c.is_ascii_digit())
            .map(|o| start + o)
            .unwrap_or(url.len());
        format!("{}page={{page}}{}", &url[..idx], &url[end..])
    } else {
        url.to_string()
    }
}

/// `Array(params[name])`: a `name[]` list, else the scalar as one item.
pub fn ruby_array(params: &Params, name: &str) -> Option<Vec<String>> {
    let list = params.list(name);
    if !list.is_empty() {
        return Some(list.into_iter().map(str::to_string).collect());
    }
    params.get(name).map(|v| vec![v.to_string()])
}

/// Serialize one user using the shared `canvas_serializers::View::user_json`.
pub async fn serialize_user_json(
    call: &Call,
    user_id: i64,
    viewer_override: Option<i64>,
    course_id: Option<i64>,
    includes: &[String],
    excludes: &[String],
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let need = Need {
        course: course_id,
        users: vec![user_id],
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let viewer = viewer_override.or_else(|| call.ctx.login.as_ref().map(|l| l.user.id));
    let mut perm = Perm::load(
        call,
        rows.policy_scope(viewer, call.ctx.domain_root_account.id),
        &OutcomesRubricsScope::default(),
    )
    .await?;
    let obj = perm
        .ask(|p| {
            let v = View {
                p,
                rows: &rows,
                viewer,
                domain_root: call.ctx.domain_root_account.id,
                origin: &call.origin,
            };
            v.user_json(&UserArgs {
                user: user_id,
                includes,
                course: course_id,
                enrollments: None,
                excludes,
            })
        })
        .await?
        .map_err(Fallback::from)?;
    Ok(Value::Object(obj))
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

/// `Course#students_visible_to(user, include: :priors)` when `limit_section_visibility_in_lmgb`
/// is enabled, or `Course#all_students` otherwise.
pub async fn resolve_course_students(
    call: &Call,
    perm: &mut Perm<'_>,
    ctx: &ContextObj,
    course_id: i64,
    me: Option<UserId>,
    section_id: Option<i64>,
) -> Result<Vec<db::StudentRow>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let limit_sections = perm
        .account_feature_enabled(
            call.ctx.domain_root_account.id,
            "limit_section_visibility_in_lmgb",
        )
        .await?;
    if !limit_sections || section_id.is_some() {
        return Ok(db::course_all_students(pool, course_id, section_id).await?);
    }

    let vis = match me {
        Some(u) => db::user_course_section_visibilities(pool, course_id, u.0).await?,
        None => vec![],
    };
    let vis_limited = !vis.is_empty() && vis.iter().all(|v| v.limit_privileges_to_course_section);
    let has_read_roster = perm.context_grants(ctx, me, "read_roster").await?;
    let has_admin = perm
        .context_grants_any(
            ctx,
            me,
            &[
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ],
        )
        .await?;

    enum VisLevel {
        Full,
        Limited,
        Sections,
        Restricted,
    }
    let level = if !has_read_roster && !has_admin {
        VisLevel::Restricted
    } else if vis_limited {
        VisLevel::Sections
    } else if has_admin {
        VisLevel::Full
    } else {
        VisLevel::Limited
    };

    let include_student_view = matches!(level, VisLevel::Full)
        || vis.iter().any(|v| {
            matches!(
                v.r#type.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" | "StudentViewEnrollment"
            )
        });

    match level {
        VisLevel::Full | VisLevel::Limited => {
            Ok(db::course_visible_students(pool, course_id, &[], None, include_student_view).await?)
        }
        VisLevel::Sections => {
            let sids: Vec<i64> = vis.iter().map(|v| v.course_section_id).collect();
            Ok(db::course_visible_students(pool, course_id, &sids, None, include_student_view).await?)
        }
        VisLevel::Restricted => {
            let mut uids: Vec<i64> = vis.iter().filter_map(|v| v.associated_user_id).collect();
            if let Some(u) = me {
                uids.push(u.0);
            }
            uids.sort_unstable();
            uids.dedup();
            Ok(db::course_visible_students(pool, course_id, &[], Some(&uids), include_student_view).await?)
        }
    }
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

/// `LearningOutcome#find_or_set_rating_defaults(ratings, mastery_points)`.
pub fn apply_rating_defaults(ratings: &mut [OutcomeRating], mastery_points: Option<f64>) {
    let len = ratings.len();
    if len == 0 {
        return;
    }
    let mut mastery_index = if len <= 4 { 0 } else { 1 };
    if let Some(mp) = mastery_points {
        for (i, r) in ratings.iter().enumerate() {
            if (r.points - mp).abs() < f64::EPSILON {
                mastery_index = i;
                break;
            }
        }
    }
    for (i, r) in ratings.iter_mut().enumerate() {
        r.mastery = Some(i == mastery_index);
    }
    let meets_color = match len {
        1..=3 => true,
        4 => mastery_index != 2,
        5 | 6 => mastery_index == 1,
        _ => false,
    };
    if !meets_color {
        return;
    }
    let defaults: &[&str] = match len {
        1 => &["03893D"],
        2 => &["03893D", "555555"],
        3 => {
            if mastery_index == 1 {
                &["2B7ABC", "03893D", "555555"]
            } else {
                &["03893D", "FAB901", "555555"]
            }
        }
        4 => {
            if mastery_index == 1 {
                &["2B7ABC", "03893D", "FAB901", "555555"]
            } else {
                &["03893D", "FAB901", "E62429", "555555"]
            }
        }
        5 => &["2B7ABC", "03893D", "FAB901", "E62429", "555555"],
        6 => &["2B7ABC", "03893D", "FAB901", "D97900", "E62429", "555555"],
        _ => &[],
    };
    for (r, &col) in ratings.iter_mut().zip(defaults.iter()) {
        if r.color.is_none() {
            r.color = Some(col.to_string());
        }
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
) -> Result<Option<OutcomeCalculationMethodRow>, Fallback> {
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

// ============================================================================
// `Api::V1::Outcome` JSON builders (`lib/api/v1/outcome.rb`)
// ============================================================================

#[derive(Clone, Debug, Default)]
pub struct MasteryScaleOpts {
    pub calculation_method: Option<String>,
    pub calculation_int: Option<i16>,
    pub proficiency: Option<ResolvedProficiency>,
}

pub struct OutcomeJsonOpts<'a> {
    pub abbrev: bool,
    pub add_defaults: bool,
    pub mastery_scales_enabled: bool,
    pub scale_opts: Option<&'a MasteryScaleOpts>,
    pub assessed_outcomes: Option<&'a HashSet<i64>>,
    pub updateable_rubrics: &'a HashSet<i64>,
    pub friendly_descriptions: &'a HashMap<i64, String>,
    pub rating_percents: Option<&'a [i64]>,
}

/// `outcome_json(outcome, user, session, opts)`.
pub fn outcome_json(
    outcome: &LearningOutcomeRow,
    can_edit: bool,
    assessed_fallback: bool,
    opts: &OutcomeJsonOpts<'_>,
) -> Result<Map<String, Value>, Fallback> {
    let mut h = Map::new();
    // Match ActiveRecord as_json(only: %w[id context_type context_id vendor_guid display_name], methods: [:title])
    h.insert("id".into(), json!(outcome.id));
    h.insert("context_type".into(), opt_str(outcome.context_type.clone()));
    h.insert("context_id".into(), opt_i64(outcome.context_id));
    h.insert("vendor_guid".into(), opt_str(outcome.vendor_guid.clone()));
    h.insert("display_name".into(), opt_str(outcome.display_name.clone()));
    h.insert("title".into(), Value::String(outcome.short_description.clone()));
    h.insert("url".into(), Value::String(format!("/api/v1/outcomes/{}", outcome.id)));
    h.insert("can_edit".into(), json!(can_edit));
    h.insert(
        "has_updateable_rubrics".into(),
        json!(opts.updateable_rubrics.contains(&outcome.id)),
    );

    if !opts.abbrev {
        h.insert("description".into(), opt_str(outcome.description.clone()));
        h.insert(
            "friendly_description".into(),
            opt_str(opts.friendly_descriptions.get(&outcome.id).cloned()),
        );

        if let Some(scale) = opts.scale_opts {
            h.insert(
                "calculation_method".into(),
                opt_str(scale.calculation_method.clone()),
            );
            h.insert(
                "calculation_int".into(),
                scale.calculation_int.map(|n| json!(n)).unwrap_or(Value::Null),
            );
            if let Some(prof) = &scale.proficiency {
                h.insert(
                    "points_possible".into(),
                    prof.points_possible().map(json_number_f64).unwrap_or(Value::Null),
                );
                h.insert(
                    "mastery_points".into(),
                    prof.mastery_points().map(json_number_f64).unwrap_or(Value::Null),
                );
                let mut r_json = Vec::with_capacity(prof.ratings.len());
                for (i, r) in prof.ratings.iter().enumerate() {
                    let mut rm = Map::new();
                    rm.insert("points".into(), json_number_f64(r.points));
                    rm.insert("mastery".into(), json!(r.mastery));
                    rm.insert("description".into(), Value::String(r.description.clone()));
                    rm.insert("color".into(), Value::String(r.color.clone()));
                    if let Some(pcts) = opts.rating_percents {
                        if let Some(&pct) = pcts.get(i) {
                            rm.insert("percent".into(), json!(pct));
                        }
                    }
                    r_json.push(Value::Object(rm));
                }
                h.insert("ratings".into(), Value::Array(r_json));
                h.insert(
                    "proficiency_context_type".into(),
                    Value::String(prof.row.context_type.clone()),
                );
                h.insert(
                    "proficiency_context_id".into(),
                    Value::String(prof.row.context_id.to_string()),
                );
            } else {
                h.insert("points_possible".into(), Value::Null);
                h.insert("mastery_points".into(), Value::Null);
                h.insert("ratings".into(), Value::Null);
                h.insert("proficiency_context_type".into(), Value::Null);
                h.insert("proficiency_context_id".into(), Value::Null);
            }
        } else if !opts.mastery_scales_enabled {
            let mut crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
            if opts.add_defaults {
                apply_rating_defaults(&mut crit.ratings, crit.mastery_points);
            }
            // Note: check raw YAML integer vs float for points_possible / mastery_points / ratings
            let raw_doc = outcome
                .data
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| yaml::decode(s).ok());
            let raw_crit = raw_doc.as_ref().and_then(|d| d.get("rubric_criterion"));
            let num_val = |f: Option<f64>, raw: Option<&Yaml>, default_int: bool| -> Value {
                if let Some(Yaml::Int(n)) = raw {
                    return json!(n);
                }
                if default_int {
                    if let Some(x) = f {
                        if x.fract() == 0.0 {
                            return json!(x as i64);
                        }
                    }
                }
                f.map(json_number_f64).unwrap_or(Value::Null)
            };
            let is_default = raw_crit.is_none();
            h.insert(
                "points_possible".into(),
                num_val(
                    crit.points_possible,
                    raw_crit.and_then(|c| c.get("points_possible")),
                    is_default,
                ),
            );
            h.insert(
                "mastery_points".into(),
                num_val(
                    crit.mastery_points,
                    raw_crit.and_then(|c| c.get("mastery_points")),
                    is_default,
                ),
            );
            let raw_ratings = raw_crit.and_then(|c| c.get("ratings")).and_then(Yaml::as_array);
            let ratings_arr: Vec<Value> = crit
                .ratings
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let mut rm = Map::new();
                    rm.insert("description".into(), Value::String(r.description.clone()));
                    let raw_pts = raw_ratings.and_then(|a| a.get(i)).and_then(|x| x.get("points"));
                    rm.insert("points".into(), num_val(Some(r.points), raw_pts, is_default));
                    if let Some(m) = r.mastery {
                        rm.insert("mastery".into(), json!(m));
                    }
                    if let Some(col) = &r.color {
                        rm.insert("color".into(), Value::String(col.clone()));
                    }
                    if let Some(pcts) = opts.rating_percents {
                        if let Some(&pct) = pcts.get(i) {
                            rm.insert("percent".into(), json!(pct));
                        }
                    }
                    Value::Object(rm)
                })
                .collect();
            h.insert("ratings".into(), Value::Array(ratings_arr));

            let cm = outcome.calculation_method.as_deref().unwrap_or("highest");
            h.insert("calculation_method".into(), Value::String(cm.to_string()));
            if matches!(
                outcome.calculation_method.as_deref(),
                Some("decaying_average" | "n_mastery" | "standard_decaying_average" | "weighted_average")
            ) {
                h.insert(
                    "calculation_int".into(),
                    outcome.calculation_int.map(|n| json!(n)).unwrap_or(Value::Null),
                );
            }
        }

        let assessed = match (opts.assessed_outcomes, outcome.context_type.as_deref()) {
            (Some(set), ct) if ct != Some("Account") => set.contains(&outcome.id),
            _ => assessed_fallback,
        };
        h.insert("assessed".into(), json!(assessed));
    }

    Ok(h)
}

pub fn group_path_prefix(group: &LearningOutcomeGroupRow) -> String {
    match (group.context_type.as_deref(), group.context_id) {
        (Some("Account"), Some(id)) => format!("/api/v1/accounts/{id}"),
        (Some("Course"), Some(id)) => format!("/api/v1/courses/{id}"),
        _ => "/api/v1/global".to_string(),
    }
}

/// `outcome_group_json(outcome_group, user, session, style)`.
pub fn outcome_group_json(
    group: &LearningOutcomeGroupRow,
    parent: Option<&LearningOutcomeGroupRow>,
    can_edit: bool,
    abbrev: bool,
) -> Value {
    let prefix = group_path_prefix(group);
    let mut h = Map::new();
    h.insert("id".into(), json!(group.id));
    h.insert("title".into(), Value::String(group.title.clone()));
    h.insert("vendor_guid".into(), opt_str(group.vendor_guid.clone()));
    h.insert(
        "url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}", group.id)),
    );
    h.insert(
        "subgroups_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/subgroups", group.id)),
    );
    h.insert(
        "outcomes_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/outcomes", group.id)),
    );
    h.insert("can_edit".into(), json!(can_edit));
    if !abbrev {
        h.insert(
            "import_url".into(),
            Value::String(format!("{prefix}/outcome_groups/{}/import", group.id)),
        );
        if let Some(p) = parent {
            h.insert(
                "parent_outcome_group".into(),
                outcome_group_json(p, None, can_edit, true),
            );
        }
        h.insert("context_id".into(), opt_i64(group.context_id));
        h.insert("context_type".into(), opt_str(group.context_type.clone()));
        h.insert("description".into(), opt_str(group.description.clone()));
    }
    Value::Object(h)
}

/// `outcome_link_json(outcome_link, user, session, opts)`.
#[allow(clippy::too_many_arguments)]
pub fn outcome_link_json(
    link: &ContentTagRow,
    group: &LearningOutcomeGroupRow,
    parent_group: Option<&LearningOutcomeGroupRow>,
    outcome: &LearningOutcomeRow,
    group_can_edit: bool,
    outcome_can_edit: bool,
    can_unlink: Option<bool>,
    link_assessed: bool,
    outcome_assessed: bool,
    outcome_opts: &OutcomeJsonOpts<'_>,
    group_abbrev: bool,
) -> Result<Value, Fallback> {
    let link_prefix = match (link.context_type.as_str(), link.context_id) {
        ("Account", id) => format!("/api/v1/accounts/{id}"),
        ("Course", id) => format!("/api/v1/courses/{id}"),
        _ => "/api/v1/global".to_string(),
    };
    let mut h = Map::new();
    // ContentTag#as_json merges methods: :quiz_lti with only: %w[context_type context_id]
    // Global tags use the group as their database context.
    let global = link.context_type == "LearningOutcomeGroup";
    h.insert("context_type".into(), json!((!global).then_some(&link.context_type)));
    h.insert("context_id".into(), json!((!global).then_some(link.context_id)));
    h.insert("quiz_lti".into(), json!(false));
    h.insert(
        "url".into(),
        Value::String(format!(
            "{link_prefix}/outcome_groups/{}/outcomes/{}",
            group.id, outcome.id
        )),
    );
    h.insert(
        "outcome_group".into(),
        outcome_group_json(group, parent_group, group_can_edit, group_abbrev),
    );
    h.insert(
        "outcome".into(),
        Value::Object(outcome_json(outcome, outcome_can_edit, outcome_assessed, outcome_opts)?),
    );
    if link.workflow_state != "deleted" {
        if let Some(cu) = can_unlink {
            h.insert("can_unlink".into(), json!(cu));
        }
    }
    h.insert("assessed".into(), json!(link_assessed));
    Ok(Value::Object(h))
}

/// `nil.grants_right?`: the outcome names an owner whose row is gone. Every
/// caller scopes the owner, so a missing one isn't in the facts.
pub fn check_outcome_owner(perm: &Perm<'_>, outcome: &LearningOutcomeRow) -> Result<(), Fallback> {
    let missing = match (outcome.context_type.as_deref(), outcome.context_id) {
        (Some("Account"), Some(id)) => !perm.facts.accounts.contains_key(&AccountId(id)),
        (Some("Course"), Some(id)) => !perm.facts.courses.contains_key(&CourseId(id)),
        _ => false,
    };
    if missing { Err(Fallback::nil_method("grants_right?")) } else { Ok(()) }
}

/// `outcome.context.grants_right?(user, :manage_outcomes)` or global `manage_global_outcomes`.
pub async fn can_edit_outcome(
    perm: &mut Perm<'_>,
    outcome: &LearningOutcomeRow,
    user: Option<UserId>,
) -> Result<bool, Fallback> {
    check_outcome_owner(perm, outcome)?;
    match (outcome.context_type.as_deref(), outcome.context_id) {
        (Some("Account"), Some(id)) => {
            perm.ask(|p| p.grants(p.account(AccountId(id)), user, "manage_outcomes"))
                .await
        }
        (Some("Course"), Some(id)) => {
            perm.ask(|p| p.grants(&p.facts.courses[&CourseId(id)], user, "manage_outcomes"))
                .await
        }
        _ => {
            let sa = perm.facts.site_admin;
            perm.ask(|p| p.grants(p.account(sa), user, "manage_global_outcomes"))
                .await
        }
    }
}

/// A serialized attribute was indexed by a symbol, as in data[:rubric_criterion].
pub(super) fn symbol_key_error(value: &Yaml) -> Result<Fallback, Fallback> {
    Ok(match value {
        Yaml::Array(_) | Yaml::Int(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
        Yaml::Str(_) | Yaml::Symbol(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
        other => Fallback::no_method_on("[]", &crate::api::Param::from_json(crate::api::raised::yaml_as_json(other)?)),
    })
}

/// Attachment.create_data_attachment runs after the import was saved in its
/// initializing state. Prepare its terminal response before doing that write.
pub(super) fn invalid_upload(call: &Call, data: Option<&crate::api::Param>, api: bool) -> Outcome {
    use crate::api::Param;
    if let Some(value) = data {
        if !matches!(value, Param::Null | Param::Bool(false)) && !value.text().is_some_and(|s| s.trim().is_empty()) {
            return Err(Fallback::no_method_on("rewind", value));
        }
    }
    if !api {
        return Err(Fallback::RECORD_INVALID);
    }
    let message = "File data could not be found";
    Ok(call.error(ApiError::Json(
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({"errors":[{"field":null,"message":message,"error_code":message}]}),
    )))
}

/// Import#schedule delays its own run method. Local/test jobs preserve
/// sender identity.
pub(super) fn import_job(call: &Call, model: &str, id: i64) -> canvas_jobs::ruby::RubyJob {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, Sender};
    let sender = if call.ctx.app.test_mode {
        Sender::SelfObject
    } else {
        Sender::Bypass
    };
    RubyJob::PerformableMethod(PerformableMethod::on_record(model, id, "run").sender(sender))
}
