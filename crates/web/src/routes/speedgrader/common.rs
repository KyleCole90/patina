//! Shared helpers for the `speedgrader` route group:
//! - Policy loading + `Course#account_membership_allows`
//! - Moderated & anonymous grading predicates (every identity-hiding rule)
//! - `gradebook_settings` user preference read/write
//! - `anonymous_moderated_submission_comments_json` & `provisional_grade_json`
//! - `students_visible_to` & `sections_visible_to`

use std::collections::{BTreeSet, HashMap, HashSet};

use axum::response::Response;
use canvas_core::yaml::{self, RubyValue, Value as Yaml};
use canvas_db::speedgrader_rows::{
    self as db, ModerationGraderRow, ProvisionalGradeRow, SgAssignment, SgCommentRow, SgCourse,
    SgEnrollmentRow, SgRubricAssessment, SgSubmission, SgUserRow,
};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{Course, Facts, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::{PermContext, Policy};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};

use crate::api::{ApiError, Call, Fallback, Param, Params};
use crate::policy_flags::PolicyFlags;

pub(crate) type Outcome = Result<Response, Fallback>;

pub(crate) const DEFAULT_AVATAR_FALLBACK: &str = "/images/messages/avatar-50.png";

// ============================================================================
// Parsing, time, and response helpers
// ============================================================================

pub(crate) fn parse_id_or_404(raw: &str) -> Option<i64> {
    let s = raw.split('.').next().unwrap_or(raw);
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

pub(crate) fn value_to_boolean(p: &Param) -> bool {
    match p {
        Param::Bool(b) => *b,
        Param::Null | Param::List(_) | Param::Hash(_) => false,
        Param::Str(s) | Param::Num(s) => {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "true" | "t" | "1" | "yes" | "y" | "on"
            )
        }
    }
}

pub(crate) fn str_to_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "t" | "1" | "yes" | "y" | "on"
    )
}

pub(crate) fn fmt_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(fmt_time(dt)))
}

/// Parse Ruby `Time.zone.parse(str)` formats seen in check-suite traffic.
pub(crate) fn parse_ruby_time(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc).naive_utc());
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S %Z",
        "%Y-%m-%d %H:%M:%S%.f %Z",
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S%.f %z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
            return Some(dt.with_timezone(&Utc).naive_utc());
        }
    }
    // Strip trailing " UTC", " Z", or "Z" if present
    let stripped = s
        .strip_suffix(" UTC")
        .or_else(|| s.strip_suffix(" Z"))
        .or_else(|| s.strip_suffix('Z'))
        .unwrap_or(s);
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(stripped, fmt) {
            return Some(ndt);
        }
    }
    None
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    call.error(ApiError::Unauthorized)
}

pub(crate) fn not_found(call: &Call) -> Response {
    call.error(ApiError::NotFound)
}

pub(crate) fn require_user(call: &Call) -> Result<i64, Response> {
    match call.ctx.login.as_ref() {
        Some(l) => Ok(l.user.id),
        None => Err(call.error(ApiError::Unauthenticated)),
    }
}

pub(crate) async fn global_id(pool: &canvas_db::PgPool, local_id: i64) -> Result<i64, Fallback> {
    if local_id >= 10_000_000_000_000 {
        return Ok(local_id);
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    Ok(shard * 10_000_000_000_000 + local_id)
}

pub(crate) fn param_list_strings(params: &Params, key: &str) -> Vec<String> {
    let list = params.list(key);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    match params.value(key) {
        Some(Param::List(items)) => items
            .iter()
            .filter_map(|p| match p {
                Param::Str(s) | Param::Num(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        Some(Param::Str(s) | Param::Num(s)) if !s.is_empty() => vec![s.clone()],
        _ => vec![],
    }
}

pub(crate) fn param_i64_list(params: &Params, key: &str) -> Vec<i64> {
    param_list_strings(params, key)
        .into_iter()
        .map(|s| s.trim().parse::<i64>().unwrap_or(0))
        .collect()
}

pub(crate) fn json_f64(v: f64) -> Value {
    serde_json::Number::from_f64(v)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// Generate a 5-character base58 ID matching `Anonymity.generate_short_id`.
pub(crate) fn generate_anonymous_id(existing: &[String]) -> String {
    const BASE58: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut buf = [0u8; 5];
    loop {
        getrandom::fill(&mut buf).expect("OS randomness");
        let candidate: String = buf
            .iter()
            .map(|&b| BASE58[(b as usize) % BASE58.len()] as char)
            .collect();
        if !existing.iter().any(|e| e == &candidate) {
            return candidate;
        }
    }
}

// ============================================================================
// Policy wrapper + Course#account_membership_allows
// ============================================================================

pub(crate) struct SgPerm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
    pub env: FlagEnv<'a>,
    pub now: NaiveDateTime,
    pub site_admin: i64,
}

impl<'a> SgPerm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<SgPerm<'a>, Fallback> {
        Self::load_from_ctx(&call.ctx, scope).await
    }

    pub async fn load_from_ctx(
        ctx: &'a crate::ctx::Ctx,
        scope: &GroupScope,
    ) -> Result<SgPerm<'a>, Fallback> {
        let app = &ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(ctx.domain_root_account.id)]);
        Ok(SgPerm {
            facts: load_groups(pool, &scope).await?,
            flags: PolicyFlags::new(&app.flags),
            env: FlagEnv {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: ctx.clock.now_naive(),
            site_admin,
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn site_admin_flag(&self, flag: &str) -> Result<bool, Fallback> {
        let Some(t) = Target::load(
            &self.env,
            canvas_db::feature_flags::ContextRef::Account(self.site_admin),
        )
        .await?
        else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }

    pub async fn course_flag(&self, course_id: i64, flag: &str) -> Result<bool, Fallback> {
        let Some(t) = Target::load(
            &self.env,
            canvas_db::feature_flags::ContextRef::Course(course_id),
        )
        .await?
        else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }

    pub async fn account_flag(&self, account_id: i64, flag: &str) -> Result<bool, Fallback> {
        let Some(t) = Target::load(
            &self.env,
            canvas_db::feature_flags::ContextRef::Account(account_id),
        )
        .await?
        else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }
}

/// `Course#account_membership_allows(user, permission = nil)` using `Policy`'s public API.
pub(crate) fn course_account_membership_allows(
    p: &Policy,
    course: &Course,
    user: UserId,
    permission: Option<&str>,
) -> bool {
    let mut accounts: Vec<AccountId> = p
        .facts
        .course_accounts
        .iter()
        .filter(|(cid, _)| *cid == course.id)
        .map(|(_, aid)| *aid)
        .collect();
    accounts.extend(p.chain_with_site_admin(course.root_account));
    accounts.retain(|a| p.account(*a).active);

    let admin_rows = p
        .facts
        .account_users
        .iter()
        .filter(|au| au.active && au.user == user && accounts.contains(&au.account));

    match permission {
        None => admin_rows.count() > 0,
        Some(perm_name) => {
            let Some(perm_def) = canvas_policy::registry::get(perm_name) else {
                return false;
            };
            admin_rows.into_iter().any(|au| {
                p.role_allows(
                    PermContext::Course(course.id),
                    perm_def,
                    au.role,
                    Some(au.account),
                )
            })
        }
    }
}

pub(crate) fn course_grants(p: &Policy, course_id: i64, user_id: i64, right: &str) -> bool {
    let Some(c) = p.facts.courses.get(&CourseId(course_id)) else {
        return false;
    };
    p.grants(c, Some(UserId(user_id)), right)
}

pub(crate) fn course_grants_any(
    p: &Policy,
    course_id: i64,
    user_id: i64,
    rights: &[&str],
) -> bool {
    rights.iter().any(|r| course_grants(p, course_id, user_id, r))
}

/// `Account#service_enabled?` (`:avatars` is off by default unless enabled on account chain).
pub(crate) async fn account_service_enabled(
    pool: &canvas_db::PgPool,
    account_id: i64,
    service: &str,
) -> Result<bool, Fallback> {
    let accounts = canvas_db::serializer_rows::accounts_with_chain(pool, &[account_id]).await?;
    let by_id: HashMap<i64, &canvas_db::serializer_rows::Account> =
        accounts.iter().map(|a| (a.id, a)).collect();
    let mut chain = vec![account_id];
    while let Some(parent) = by_id.get(chain.last().unwrap()).and_then(|a| a.parent_account_id) {
        if chain.contains(&parent) {
            break;
        }
        chain.push(parent);
    }
    let mut on = false;
    for id in chain.into_iter().rev() {
        let Some(allowed) = by_id.get(&id).and_then(|a| a.allowed_services.as_deref()) else {
            continue;
        };
        for (i, switch) in allowed.split(',').filter(|s| !s.is_empty()).enumerate() {
            let (flag, name) = match switch.as_bytes()[0] {
                b'+' | b'-' => (&switch[..1], &switch[1..]),
                _ => ("", switch),
            };
            if i == 0 && flag.is_empty() {
                on = false;
            }
            if name == service {
                on = flag != "-";
            }
        }
    }
    Ok(on)
}

// ============================================================================
// Moderated & anonymous grading rules (every identity-hiding predicate)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GradingRole {
    Moderator,
    ProvisionalGrader,
    Grader,
}

impl GradingRole {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            GradingRole::Moderator => "moderator",
            GradingRole::ProvisionalGrader => "provisional_grader",
            GradingRole::Grader => "grader",
        }
    }
}

/// `AbstractAssignment#grades_published?`
pub(crate) fn grades_published(a: &SgAssignment) -> bool {
    !a.moderated_grading || a.grades_published_at.is_some()
}

/// `AbstractAssignment#moderated_grading_enabled_and_no_grades_published?`
pub(crate) fn moderated_and_unpublished(a: &SgAssignment) -> bool {
    a.moderated_grading && a.grades_published_at.is_none()
}

/// `AbstractAssignment#grade_as_group?`
pub(crate) fn grade_as_group(a: &SgAssignment) -> bool {
    a.group_category_id.is_some() && !a.grade_group_students_individually.unwrap_or(false)
}

/// `AbstractAssignment#permits_moderation?(user)`
pub(crate) fn permits_moderation(p: &Policy, a: &SgAssignment, user_id: i64) -> bool {
    if a.final_grader_id == Some(user_id) {
        return true;
    }
    let Some(course) = p.facts.courses.get(&CourseId(a.context_id)) else {
        return false;
    };
    course_account_membership_allows(p, course, UserId(user_id), Some("select_final_grade"))
}

/// `AbstractAssignment#grading_role(current_user)`
pub(crate) fn grading_role(p: &Policy, a: &SgAssignment, user_id: i64) -> GradingRole {
    if moderated_and_unpublished(a) {
        if permits_moderation(p, a, user_id) {
            GradingRole::Moderator
        } else {
            GradingRole::ProvisionalGrader
        }
    } else {
        GradingRole::Grader
    }
}

/// `AbstractAssignment#can_view_other_grader_identities?(user)`
pub(crate) fn can_view_other_grader_identities(p: &Policy, a: &SgAssignment, user_id: i64) -> bool {
    if !course_grants_any(p, a.context_id, user_id, &["manage_grades", "view_all_grades"]) {
        return false;
    }
    if !moderated_and_unpublished(a) {
        return true;
    }
    if a.final_grader_id == Some(user_id) {
        return a.grader_names_visible_to_final_grader;
    }
    if let Some(course) = p.facts.courses.get(&CourseId(a.context_id)) {
        if course_account_membership_allows(p, course, UserId(user_id), Some("select_final_grade")) {
            return true;
        }
    }
    if !a.grader_comments_visible_to_graders {
        return false;
    }
    !a.graders_anonymous_to_graders
}

/// `AbstractAssignment#can_view_other_grader_comments?(user)`
pub(crate) fn can_view_other_grader_comments(p: &Policy, a: &SgAssignment, user_id: i64) -> bool {
    if !course_grants_any(p, a.context_id, user_id, &["manage_grades", "view_all_grades"]) {
        return false;
    }
    if !a.moderated_grading {
        return true;
    }
    if permits_moderation(p, a, user_id) {
        return true;
    }
    a.grader_comments_visible_to_graders
}

/// `AbstractAssignment#anonymize_students?`
pub(crate) async fn anonymize_students(
    pool: &canvas_db::PgPool,
    a: &SgAssignment,
) -> Result<bool, Fallback> {
    if !a.anonymous_grading {
        return Ok(false);
    }
    if a.moderated_grading {
        return Ok(!grades_published(a));
    }
    Ok(db::unposted_anonymous_submissions_exists(pool, a.id, a.context_id).await?)
}

/// `AbstractAssignment#can_view_student_names?(user)`
pub(crate) fn can_view_student_names(
    p: &Policy,
    a: &SgAssignment,
    user_id: i64,
    anonymize_students: bool,
) -> bool {
    if anonymize_students {
        return false;
    }
    course_grants_any(p, a.context_id, user_id, &["manage_grades", "view_all_grades"])
}

/// `AbstractAssignment#moderated_grader_limit_reached?` & `can_be_moderated_grader?(user)`
pub(crate) fn can_be_moderated_grader(
    p: &Policy,
    a: &SgAssignment,
    user_id: i64,
    moderation_graders: &[ModerationGraderRow],
) -> bool {
    if !course_grants_any(p, a.context_id, user_id, &["manage_grades", "view_all_grades"]) {
        return false;
    }
    if !a.moderated_grading {
        return true;
    }
    let provisional_graders: Vec<&ModerationGraderRow> = moderation_graders
        .iter()
        .filter(|mg| mg.slot_taken && a.final_grader_id != Some(mg.user_id))
        .collect();
    if (provisional_graders.len() as i32) < a.grader_count {
        return true;
    }
    a.final_grader_id == Some(user_id)
        || provisional_graders.iter().any(|mg| mg.user_id == user_id)
}

/// `AbstractAssignment#grader_ids_to_anonymous_ids`
pub(crate) fn grader_ids_to_anonymous_ids(
    graders: &[ModerationGraderRow],
) -> HashMap<i64, String> {
    graders
        .iter()
        .map(|g| (g.user_id, g.anonymous_id.clone()))
        .collect()
}

/// `AbstractAssignment#anonymous_student_identities`:
/// returns `user_id -> (name: "Student N", position: N, anonymous_id)`
pub(crate) async fn anonymous_student_identities(
    pool: &canvas_db::PgPool,
    assignment_id: i64,
) -> Result<HashMap<i64, (String, usize, Option<String>)>, Fallback> {
    let rows = db::anonymous_student_identity_rows(pool, assignment_id).await?;
    let mut map = HashMap::with_capacity(rows.len());
    for (idx, row) in rows.into_iter().enumerate() {
        let pos = idx + 1;
        map.insert(row.user_id, (format!("Student {pos}"), pos, row.anonymous_id));
    }
    Ok(map)
}

/// `AbstractAssignment#anonymous_participants?`
pub(crate) fn anonymous_participants(a: &SgAssignment) -> bool {
    let Some(raw) = a.settings.as_deref() else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    match val.get("new_quizzes").and_then(|v| v.get("anonymous_participants")) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => str_to_bool(s),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

/// `AbstractAssignment#quiz_lti?`
pub(crate) fn is_quiz_lti(a: &SgAssignment) -> bool {
    // Checks `submission_types == 'external_tool'` and `settings` or `external_tool_tag`
    // Simplest accurate check: `a.settings` having `"new_quizzes"` or `external_tool_tag`
    a.submission_types.as_deref() == Some("external_tool")
        && a.settings
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.get("new_quizzes").cloned())
            .is_some()
}

/// `Course#allows_speed_grader?` (`!large_roster?`)
pub(crate) fn course_allows_speed_grader(
    course: &SgCourse,
    account_chain: &[canvas_db::page_env_store::AccountSettingRow],
) -> bool {
    !crate::page::env_helpers::course_large_roster(course.settings.as_deref(), account_chain)
}

/// `Course#filter_speed_grader_by_student_group?`
pub(crate) fn filter_speed_grader_by_student_group(
    course: &SgCourse,
    flag_enabled: bool,
) -> bool {
    if !flag_enabled {
        return false;
    }
    let s = Settings::parse(course.settings.as_deref());
    s.truthy("filter_speed_grader_by_student_group")
}

// ============================================================================
// Students visible to a user (`Course#students_visible_to`)
// ============================================================================

/// Returns visible student enrollments in `course` for `viewer`, honoring
/// `limit_privileges_to_course_section` on the viewer's enrollments!
pub(crate) async fn visible_student_enrollments(
    pool: &canvas_db::PgPool,
    is_account_admin: bool,
    course_id: i64,
    viewer_id: i64,
    include_inactive: bool,
    include_completed: bool,
) -> Result<Vec<SgEnrollmentRow>, Fallback> {
    let mut states = vec!["active", "invited", "creation_pending"];
    if include_inactive {
        states.push("inactive");
    }
    if include_completed {
        states.push("completed");
    }
    let all_enrollments = db::course_student_enrollments(pool, course_id, &states).await?;
    if is_account_admin {
        return Ok(all_enrollments);
    }

    let viewer_enrolls = db::user_course_enrollments(pool, course_id, viewer_id).await?;
    let active_viewer_enrolls: Vec<&SgEnrollmentRow> = viewer_enrolls
        .iter()
        .filter(|e| !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive"))
        .collect();
    if active_viewer_enrolls.is_empty() {
        return Ok(vec![]);
    }
    let all_limited = active_viewer_enrolls
        .iter()
        .all(|e| e.limit_privileges_to_course_section.unwrap_or(false));
    if !all_limited {
        return Ok(all_enrollments);
    }
    let allowed_sections: HashSet<i64> = active_viewer_enrolls
        .iter()
        .map(|e| e.course_section_id)
        .collect();
    Ok(all_enrollments
        .into_iter()
        .filter(|e| allowed_sections.contains(&e.course_section_id))
        .collect())
}

// ============================================================================
// User preferences (`gradebook_settings` with `sub_key`)
// ============================================================================

pub(crate) fn decode_user_prefs(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(s)? {
        Yaml::Nil => Ok(vec![]),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries),
        _ => Err(Fallback::raised(
            "ActiveRecord::SerializationTypeMismatch",
            "Attribute was supposed to be a Hash".into(),
        )),
    }
}

pub(crate) fn pref_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub(crate) fn pref_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    if let Some((_, v)) = entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
    {
        *v = value;
    } else {
        entries.push((Yaml::Symbol(key.to_string()), value));
    }
}

pub(crate) fn yaml_to_json(v: &Yaml) -> Value {
    match v {
        Yaml::Nil => Value::Null,
        Yaml::Bool(b) => Value::Bool(*b),
        Yaml::Int(n) => json!(*n),
        Yaml::Float(f) => json_f64(*f),
        Yaml::Str(s) | Yaml::Symbol(s) => Value::String(s.clone()),
        Yaml::Array(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(val));
            }
            Value::Object(m)
        }
        Yaml::BigDecimal(s) => Value::String(s.clone()),
        Yaml::Date(d) => Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        Yaml::Time(t) | Yaml::DateTime(t) => Value::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        // a serialized `ActiveSupport::TimeWithZone` (`cached_attachments`) renders its UTC time
        Yaml::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => ivars
            .iter()
            .find(|(k, _)| matches!(k, Yaml::Str(s) if s == "utc"))
            .map_or(Value::Null, |(_, utc)| yaml_to_json(utc)),
        _ => Value::Null,
    }
}

pub(crate) fn json_to_ruby_yaml(v: &Value) -> RubyValue {
    match v {
        Value::Null => RubyValue::Nil,
        Value::Bool(b) => RubyValue::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                RubyValue::Int(i)
            } else if let Some(f) = n.as_f64() {
                RubyValue::Float(f)
            } else {
                RubyValue::Nil
            }
        }
        Value::String(s) => RubyValue::Str(s.clone()),
        Value::Array(arr) => RubyValue::Array(arr.iter().map(json_to_ruby_yaml).collect()),
        Value::Object(map) => RubyValue::Hash(
            map.iter()
                .map(|(k, val)| (RubyValue::Str(k.clone()), json_to_ruby_yaml(val)))
                .collect(),
        ),
    }
}

/// Read `user.get_preference(:gradebook_settings, course.global_id) || {}`.
pub(crate) async fn get_gradebook_settings(
    pool: &canvas_db::PgPool,
    user_id: i64,
    user_prefs_raw: Option<&str>,
    course_global_id: i64,
) -> Result<Map<String, Value>, Fallback> {
    let prefs = decode_user_prefs(user_prefs_raw)?;
    match pref_get(&prefs, "gradebook_settings") {
        None | Some(Yaml::Nil) => Ok(Map::new()),
        Some(Yaml::Symbol(s)) if s == "external" => {
            // `sub_key` is JSON-serialized integer (e.g. "123")
            let sub_key_json = course_global_id.to_string();
            let Some(raw) = db::get_user_pref_sub_key(
                pool,
                user_id,
                "gradebook_settings",
                &sub_key_json,
            )
            .await?
            else {
                return Ok(Map::new());
            };
            if raw.trim().is_empty() {
                return Ok(Map::new());
            }
            let parsed = crate::api::raised::yaml(&raw)?;
            match yaml_to_json(&parsed) {
                Value::Object(m) => Ok(m),
                Value::Null | Value::Bool(false) => Ok(Map::new()),
                _ => Err(Fallback::raised("NoMethodError", "undefined method `dig'".into())),
            }
        }
        Some(Yaml::Hash(entries)) | Some(Yaml::HashWithIndifferentAccess(entries)) => {
            for (k, v) in entries {
                let matches = match k {
                    Yaml::Int(n) => *n == course_global_id,
                    Yaml::Str(s) | Yaml::Symbol(s) => s == &course_global_id.to_string(),
                    _ => false,
                };
                if matches {
                    return match yaml_to_json(v) {
                        Value::Object(m) => Ok(m),
                        _ => Ok(Map::new()),
                    };
                }
            }
            Ok(Map::new())
        }
        _ => Ok(Map::new()),
    }
}

/// Write `user.set_preference(:gradebook_settings, course.global_id, settings)`.
pub(crate) async fn set_gradebook_settings(
    pool: &canvas_db::PgPool,
    user_id: i64,
    user_prefs_raw: Option<&str>,
    course_global_id: i64,
    settings: &Map<String, Value>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let sub_key_json = course_global_id.to_string();
    let encoded_val = yaml::encode_ruby(&json_to_ruby_yaml(&Value::Object(settings.clone())));
    db::upsert_user_pref_sub_key(
        pool,
        user_id,
        "gradebook_settings",
        &sub_key_json,
        &encoded_val,
    )
    .await?;

    let mut prefs = decode_user_prefs(user_prefs_raw).map_err(crate::api::Fallback::after_write)?;
    let already_ext =
        matches!(pref_get(&prefs, "gradebook_settings"), Some(Yaml::Symbol(s)) if s == "external");
    if !already_ext {
        pref_set(
            &mut prefs,
            "gradebook_settings",
            Yaml::Symbol("external".into()),
        );
        let prefs_yaml = yaml::encode(&Yaml::Hash(prefs));
        db::update_user_preferences_yaml(pool, user_id, &prefs_yaml, now).await?;
    }
    Ok(())
}

/// `GradebooksController#ensure_section_view_filter_enabled(context_settings)`
pub(crate) fn ensure_section_view_filter_enabled(settings: &mut Map<String, Value>) {
    let entry = settings
        .entry("selected_view_options_filters".to_string())
        .or_insert_with(|| Value::Array(vec![]));
    if let Value::Array(arr) = entry {
        if !arr.iter().any(|v| v.as_str() == Some("sections")) {
            arr.push(Value::String("sections".to_string()));
        }
    }
}

/// Deep-merge `patch` into `base` (matching ActiveSupport `Hash#deep_merge!`).
pub(crate) fn deep_merge_map(base: &mut Map<String, Value>, patch: Map<String, Value>) {
    for (k, v) in patch {
        match (base.get_mut(&k), v) {
            (Some(Value::Object(existing)), Value::Object(incoming)) => {
                deep_merge_map(existing, incoming);
            }
            (_, incoming) => {
                base.insert(k, incoming);
            }
        }
    }
}

// ============================================================================
// Comment visibility & anonymous/moderated serialization
// ============================================================================

/// `SubmissionComment#can_view_comment?(user)` for SpeedGrader / ProvisionalGrades contexts.
pub(crate) fn can_view_comment(
    p: &Policy,
    a: &SgAssignment,
    sub: &SgSubmission,
    comment: &SgCommentRow,
    viewer_id: i64,
) -> bool {
    if comment.author_id == Some(viewer_id) {
        return true;
    }
    if a.moderated_grading {
        if permits_moderation(p, a, viewer_id) {
            return true;
        }
    } else if course_grants(p, a.context_id, viewer_id, "manage_grades") {
        // Note: `assignment.user_can_update?` is true for teachers/admins who can update/grade.
        return true;
    }
    if !a.moderated_grading {
        // Non-moderated: anyone with manage_grades / view_all_grades can read grades & comments
        if course_grants_any(p, a.context_id, viewer_id, &["manage_grades", "view_all_grades"]) {
            return true;
        }
        return false;
    }
    provisional_grader_can_view_comment(
        a.grader_comments_visible_to_graders,
        grades_published(a),
        comment.author_id,
        sub.user_id,
        a.final_grader_id,
        sub.grader_id,
    )
}

/// SubmissionComment#can_view_comment? after checking authorship,
/// moderator privileges, peer review and student/observer access.
pub(crate) fn provisional_grader_can_view_comment(
    visible_to_graders: bool,
    published: bool,
    author_id: Option<i64>,
    student_id: i64,
    final_grader_id: Option<i64>,
    grader_id: Option<i64>,
) -> bool {
    visible_to_graders || author_id == Some(student_id)
        || (published && (author_id == final_grader_id || author_id == grader_id))
}

/// `Submission#visible_submission_comments_for(current_user)`
pub(crate) fn filter_visible_comments<'a>(
    p: &Policy,
    a: &SgAssignment,
    sub: &SgSubmission,
    all_comments: &'a [SgCommentRow],
    viewer_id: i64,
) -> Vec<&'a SgCommentRow> {
    all_comments
        .iter()
        .filter(|c| {
            if a.moderated_grading && grades_published(a) {
                if c.provisional_grade_id.is_some() && c.author_id == sub.grader_id {
                    return false;
                }
            }
            can_view_comment(p, a, sub, c, viewer_id)
        })
        .collect()
}

/// `Api::V1::SubmissionComment#anonymous_moderated_submission_comments_json`
#[allow(clippy::too_many_arguments)]
pub(crate) fn anonymous_moderated_submission_comments_json(
    p: &Policy,
    a: &SgAssignment,
    comments: &[&SgCommentRow],
    viewer_id: i64,
    avatars_enabled: bool,
    anonymize_students_flag: bool,
    enc_key: &str,
    student_ids_to_anon: &HashMap<i64, Option<String>>,
    grader_ids_to_anon: &HashMap<i64, String>,
    _users_by_id: &HashMap<i64, SgUserRow>,
) -> Vec<Value> {
    let display_avatars = avatars_enabled && !grade_as_group(a);
    let anon_students = !can_view_student_names(p, a, viewer_id, anonymize_students_flag);
    let anon_graders = !can_view_other_grader_identities(p, a, viewer_id);

    comments
        .iter()
        .map(|c| {
            let mut obj = Map::new();
            obj.insert("attempt".into(), json!(c.attempt));
            obj.insert("author_id".into(), json!(c.author_id));
            obj.insert("author_name".into(), json!(c.author_name));
            obj.insert(
                "cached_attachments".into(),
                parse_cached_attachments(c.cached_attachments.as_deref()),
            );
            obj.insert("comment".into(), json!(c.comment));
            obj.insert("created_at".into(), opt_time(c.created_at));
            obj.insert("draft".into(), json!(c.draft));
            obj.insert("group_comment_id".into(), json!(c.group_comment_id));
            obj.insert("id".into(), json!(c.id));
            obj.insert("media_comment_id".into(), json!(c.media_comment_id));
            obj.insert("media_comment_type".into(), json!(c.media_comment_type));
            if display_avatars {
                let av = c
                    .author_id
                    .map(|uid| super::json::avatar_path(enc_key, uid))
                    .unwrap_or_else(|| DEFAULT_AVATAR_FALLBACK.to_string());
                obj.insert("avatar_path".into(), json!(av));
            }
            let publishable = c.draft && c.author_id == Some(viewer_id);
            obj.insert("publishable".into(), json!(publishable));

            if let Some(aid) = c.author_id {
                if anon_students && student_ids_to_anon.contains_key(&aid) && aid != viewer_id {
                    obj.shift_remove("author_id");
                    obj.shift_remove("author_name");
                    obj.insert(
                        "anonymous_id".into(),
                        json!(student_ids_to_anon.get(&aid).cloned().flatten()),
                    );
                    if display_avatars {
                        obj.insert("avatar_path".into(), json!(DEFAULT_AVATAR_FALLBACK));
                    }
                } else if anon_graders && grader_ids_to_anon.contains_key(&aid) {
                    obj.shift_remove("author_id");
                    obj.insert("anonymous_id".into(), json!(grader_ids_to_anon[&aid]));
                    if aid != viewer_id {
                        if display_avatars {
                            obj.insert("avatar_path".into(), json!(DEFAULT_AVATAR_FALLBACK));
                        }
                        obj.shift_remove("author_name");
                    }
                }
            }
            Value::Object(obj)
        })
        .collect()
}

fn parse_cached_attachments(raw: Option<&str>) -> Value {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Value::Array(vec![]);
    };
    match yaml::decode(s) {
        Ok(Yaml::Array(items)) => Value::Array(items.iter().map(yaml_to_json).collect()),
        _ => Value::Array(vec![]),
    }
}

/// `ModeratedGrading::ProvisionalGrade#grade_attributes`
pub(crate) fn provisional_grade_attributes(
    pg: &ProvisionalGradeRow,
    sub: &SgSubmission,
) -> Map<String, Value> {
    let matches_current = match (sub.submitted_at, pg.graded_at) {
        (None, _) | (_, None) => true,
        (Some(sub_at), Some(gr_at)) => sub_at <= gr_at,
    };
    let mut obj = Map::new();
    obj.insert("grade".into(), json!(pg.grade));
    obj.insert("score".into(), pg.score.map_or(Value::Null, json_f64));
    obj.insert("graded_at".into(), opt_time(pg.graded_at));
    obj.insert("scorer_id".into(), json!(pg.scorer_id));
    obj.insert("final".into(), json!(pg.r#final));
    obj.insert("graded_anonymously".into(), json!(pg.graded_anonymously));
    obj.insert("provisional_grade_id".into(), json!(pg.id));
    obj.insert("grade_matches_current_submission".into(), json!(matches_current));
    obj.insert("entered_score".into(), pg.score.map_or(Value::Null, json_f64));
    obj.insert("entered_grade".into(), json!(pg.grade));
    obj
}

/// `RubricAssessment#as_json(methods: [:assessor_name], include_root: false)`
pub(crate) fn rubric_assessment_as_json(
    ra: &SgRubricAssessment,
    users_by_id: &HashMap<i64, SgUserRow>,
) -> Map<String, Value> {
    let assessor_name = users_by_id
        .get(&ra.assessor_id)
        .and_then(|u| u.short_name.as_deref().or(u.name.as_deref()))
        .unwrap_or("Unknown User");
    let data_json = ra
        .data
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or(Value::Null);
    let score = ra.score.map(|s| (s * 10000.0).round() / 10000.0);

    let mut obj = Map::new();
    obj.insert("id".into(), json!(ra.id));
    obj.insert("user_id".into(), json!(ra.user_id));
    obj.insert("rubric_id".into(), json!(ra.rubric_id));
    obj.insert("rubric_association_id".into(), json!(ra.rubric_association_id));
    obj.insert("score".into(), score.map_or(Value::Null, json_f64));
    obj.insert("data".into(), data_json);
    obj.insert("created_at".into(), opt_time(ra.created_at));
    obj.insert("updated_at".into(), opt_time(ra.updated_at));
    obj.insert("artifact_id".into(), json!(ra.artifact_id));
    obj.insert("artifact_type".into(), json!(ra.artifact_type));
    obj.insert("assessment_type".into(), json!(ra.assessment_type));
    obj.insert("assessor_id".into(), json!(ra.assessor_id));
    obj.insert("artifact_attempt".into(), json!(ra.artifact_attempt));
    obj.insert("hide_points".into(), json!(ra.hide_points));
    obj.insert("root_account_id".into(), json!(ra.root_account_id));
    obj.insert("rubric_assessment_imports_id".into(), Value::Null);
    obj.insert("assessor_name".into(), json!(assessor_name));
    obj
}

/// `Api::V1::Submission#provisional_grade_json`
#[allow(clippy::too_many_arguments)]
pub(crate) fn provisional_grade_json(
    p: &Policy,
    origin: &str,
    a: &SgAssignment,
    sub: &SgSubmission,
    pg: &ProvisionalGradeRow,
    viewer_id: i64,
    avatars_enabled: bool,
    anonymize_students_flag: bool,
    enc_key: &str,
    comments: &[&SgCommentRow],
    rubric_assessments: &[SgRubricAssessment],
    student_ids_to_anon: &HashMap<i64, Option<String>>,
    grader_ids_to_anon: &HashMap<i64, String>,
    users_by_id: &HashMap<i64, SgUserRow>,
) -> Map<String, Value> {
    let mut obj = provisional_grade_attributes(pg, sub);
    let can_see_names = can_view_student_names(p, a, viewer_id, anonymize_students_flag);
    let sg_url = if can_see_names {
        format!(
            "{origin}/courses/{}/gradebook/speed_grader?assignment_id={}&student_id={}",
            a.context_id, a.id, sub.user_id
        )
    } else {
        let anon = sub.anonymous_id.as_deref().unwrap_or("");
        format!(
            "{origin}/courses/{}/gradebook/speed_grader?anonymous_id={anon}&assignment_id={}",
            a.context_id, a.id
        )
    };
    obj.insert("speedgrader_url".into(), json!(sg_url));

    let comments_json = anonymous_moderated_submission_comments_json(
        p,
        a,
        comments,
        viewer_id,
        avatars_enabled,
        anonymize_students_flag,
        enc_key,
        student_ids_to_anon,
        grader_ids_to_anon,
        users_by_id,
    );
    obj.insert("submission_comments".into(), Value::Array(comments_json));

    if can_view_other_grader_identities(p, a, viewer_id) {
        let ras: Vec<Value> = rubric_assessments
            .iter()
            .map(|ra| Value::Object(rubric_assessment_as_json(ra, users_by_id)))
            .collect();
        obj.insert("rubric_assessments".into(), Value::Array(ras));
    } else {
        obj.shift_remove("scorer_id");
        let anon = grader_ids_to_anon.get(&pg.scorer_id).cloned();
        obj.insert("anonymous_grader_id".into(), json!(anon));
    }
    obj
}

pub(crate) fn unique_i64s(iter: impl IntoIterator<Item = i64>) -> Vec<i64> {
    iter.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

pub(crate) fn map_by_id<T>(items: Vec<T>, id_fn: impl Fn(&T) -> i64) -> HashMap<i64, T> {
    items.into_iter().map(|x| (id_fn(&x), x)).collect()
}

/// Parse Ruby/Psych YAML (including `!ruby/object:ActiveSupport::TimeWithZone`
/// and `&1` anchors in `versions.yaml`) into a JSON object via `yaml_rust2`.
pub(crate) fn parse_yaml_object(raw: &str) -> Map<String, Value> {
    let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(raw) else {
        return Map::new();
    };
    let Some(doc) = docs.first() else {
        return Map::new();
    };
    match ryaml_to_json(doc) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn ryaml_to_json(y: &yaml_rust2::Yaml) -> Value {
    match y {
        yaml_rust2::Yaml::Real(s) => s.parse::<f64>().map(json_f64).unwrap_or(Value::Null),
        yaml_rust2::Yaml::Integer(i) => json!(i),
        yaml_rust2::Yaml::String(s) => json!(s),
        yaml_rust2::Yaml::Boolean(b) => json!(b),
        yaml_rust2::Yaml::Array(arr) => Value::Array(arr.iter().map(ryaml_to_json).collect()),
        yaml_rust2::Yaml::Hash(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                let key = match k {
                    yaml_rust2::Yaml::String(s) => s.clone(),
                    yaml_rust2::Yaml::Integer(i) => i.to_string(),
                    yaml_rust2::Yaml::Boolean(b) => b.to_string(),
                    _ => continue,
                };
                m.insert(key, ryaml_to_json(v));
            }
            Value::Object(m)
        }
        yaml_rust2::Yaml::Null
        | yaml_rust2::Yaml::BadValue
        | yaml_rust2::Yaml::Alias(_) => Value::Null,
    }
}

/// One `representatives` entry: the group's representative, its other visible members, and
/// the name and sortable name Rails gives the representative (`groups_and_ungrouped`).
pub(crate) struct RepGroup {
    pub rep: i64,
    pub others: Vec<i64>,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
}

/// `AbstractAssignment#representatives` for a group assignment, in group order (before the
/// ICU sort). `visible` is `visible_students_for_speed_grader`; `state` the accepted student
/// enrollment state per user; `users` each visible user's `(name, sortable_name)`.
/// `None` when a candidate isn't in `users`.
pub(crate) fn pick_representatives(
    inputs: &canvas_db::submissions_rows::RepresentativeInputs,
    visible: &[i64],
    state: &HashMap<i64, String>,
    users: &HashMap<i64, (Option<String>, Option<String>)>,
    plagiarism_users: &std::collections::HashSet<i64>,
) -> Vec<RepGroup> {
    use std::collections::HashSet;
    let mut with_submission = HashSet::new();
    let mut unexcused = HashSet::new();
    for (uid, has_sub, _, excused) in &inputs.submissions {
        if *has_sub {
            with_submission.insert(*uid);
        }
        if !excused {
            unexcused.insert(*uid);
        }
    }
    let priority = |uid: i64| match state.get(&uid).map(String::as_str) {
        Some("active") => 1,
        Some("inactive") => 2,
        _ => 100,
    };
    let visible_set: HashSet<i64> = visible.iter().copied().collect();
    let in_group: Vec<i64> = inputs.groups.iter().flat_map(|(_, _, m)| m.iter().copied()).collect();
    let in_group_set: HashSet<i64> = in_group.iter().copied().collect();
    let mut buckets: Vec<(Vec<i64>, Option<String>, Option<String>)> = inputs
        .groups
        .iter()
        .map(|(_, name, m)| (m.clone(), name.clone(), name.clone()))
        .collect();
    for u in visible.iter().filter(|u| !in_group_set.contains(u)) {
        let (name, sortable) = users.get(u).cloned().unwrap_or((None, None));
        let sortable = if in_group.is_empty() {
            Some(sortable_name_or_derived(name.as_deref(), sortable.as_deref()))
        } else {
            name.clone()
        };
        buckets.push((vec![*u], name, sortable));
    }
    let mut out = Vec::new();
    for (members, name, sortable_name) in buckets {
        let visible_members: Vec<i64> = members.into_iter().filter(|u| visible_set.contains(u)).collect();
        let mut candidates: Vec<i64> = visible_members.iter().copied().filter(|u| unexcused.contains(u)).collect();
        if candidates.is_empty() {
            candidates = visible_members.clone();
        }
        let mut keyed = Vec::with_capacity(candidates.len());
        for u in candidates {
            let (n, sn) = users.get(&u).cloned().unwrap_or((None, None));
            let sn = sortable_name_or_derived(n.as_deref(), sn.as_deref());
            keyed.push(((priority(u), sn, u), u));
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        let sorted: Vec<i64> = keyed.into_iter().map(|(_, u)| u).collect();
        let rep = sorted
            .iter()
            .find(|u| plagiarism_users.contains(u))
            .or_else(|| sorted.iter().find(|u| with_submission.contains(u)))
            .or_else(|| sorted.first())
            .copied();
        if let Some(rep) = rep {
            let others = visible_members.into_iter().filter(|u| *u != rep).collect();
            out.push(RepGroup { rep, others, name, sortable_name });
        }
    }
    out
}

/// `User::SUFFIXES`
fn is_name_suffix(s: &str) -> bool {
    matches!(
        s.to_lowercase().as_str(),
        "sr" | "sr." | "snr" | "snr." | "senior" | "jr" | "jr." | "jnr" | "jnr." | "junior" | "ii" | "iii"
            | "iv" | "v" | "vi" | "esq" | "esq." | "esquire"
    )
}

/// `User.name_parts(name)` (no prior surname, not already surname-first)
fn name_parts(name: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut pieces = name.trim().splitn(3, ',').map(|p| p.trim().to_string());
    let mut surname = pieces.next();
    let mut given = pieces.next();
    let mut suffix = pieces.next();
    if let Some(sf) = suffix.clone() {
        if !is_name_suffix(&sf) {
            given = Some(format!("{} {sf}", given.clone().unwrap_or_default()));
            suffix = None;
        }
    }
    if let Some(g) = given.clone() {
        if suffix.is_none() && surname.as_deref().is_some_and(|s| s.chars().any(char::is_whitespace)) && is_name_suffix(&g) {
            suffix = Some(g);
            given = surname.take();
        }
    } else {
        given = Some(name.trim().to_string());
        surname = None;
    }
    let mut parts: Vec<String> = given.unwrap_or_default().split_whitespace().map(str::to_string).collect();
    if suffix.is_none() && parts.len() > 1 && parts.last().is_some_and(|l| is_name_suffix(l)) {
        suffix = parts.pop();
    }
    if surname.is_none() && parts.len() > 1 {
        surname = parts.pop();
    }
    ((!parts.is_empty()).then(|| parts.join(" ")), surname, suffix)
}

/// `User#sortable_name`: the column, else `User.last_name_first(name)`.
pub(crate) fn sortable_name_or_derived(name: Option<&str>, sortable: Option<&str>) -> String {
    if let Some(s) = sortable {
        return s.to_string();
    }
    let Some(name) = name else { return String::new() };
    let (given, surname, suffix) = name_parts(name);
    let given = [given, suffix].into_iter().flatten().collect::<Vec<_>>().join(" ");
    match surname {
        Some(sn) => format!("{sn}, {given}").trim().to_string(),
        None => given,
    }
}

/// What `submission_provisional_grades_json` reads for one moderated assignment.
pub(crate) struct ApiProvisionalGrades {
    assignment: SgAssignment,
    anonymize_students: bool,
    graders: Vec<ModerationGraderRow>,
    pub(crate) submissions: Vec<SgSubmission>,
    grades: Vec<ProvisionalGradeRow>,
}

/// Loads `include[]=provisional_grades` data for the moderated assignments among `assignment_ids`.
pub(crate) async fn load_api_provisional_grades(
    pool: &canvas_db::PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    submission_users: &[(i64, i64)],
) -> Result<Vec<ApiProvisionalGrades>, Fallback> {
    let mut out = Vec::new();
    for &aid in assignment_ids {
        let Some(a) = db::assignment_in_course(pool, course_id, aid, false).await? else { continue };
        if !a.moderated_grading {
            continue;
        }
        let user_ids: Vec<i64> =
            submission_users.iter().filter(|(asg, _)| *asg == aid).map(|(_, u)| *u).collect();
        let submissions = db::submissions_for_assignment_and_users(pool, aid, &user_ids).await?;
        let sub_ids: HashSet<i64> = submissions.iter().map(|s| s.id).collect();
        let grades = db::provisional_grades_for_assignment(pool, aid)
            .await?
            .into_iter()
            .filter(|g| sub_ids.contains(&g.submission_id))
            .collect();
        out.push(ApiProvisionalGrades {
            anonymize_students: anonymize_students(pool, &a).await?,
            graders: db::moderation_graders_for_assignment(pool, aid).await?,
            assignment: a,
            submissions,
            grades,
        });
    }
    Ok(out)
}

/// `Api::V1::Submission#submission_provisional_grades_json` without the comment, rubric and
/// crocodoc includes, keyed by submission id (moderated assignments only).
pub(crate) fn api_provisional_grades_json(
    p: &Policy,
    origin: &str,
    data: &[ApiProvisionalGrades],
    viewer_id: i64,
) -> HashMap<i64, Value> {
    let mut out = HashMap::new();
    for d in data {
        let a = &d.assignment;
        let moderates = permits_moderation(p, a, viewer_id);
        let names = can_view_student_names(p, a, viewer_id, d.anonymize_students);
        let identities = can_view_other_grader_identities(p, a, viewer_id);
        let anon_graders = grader_ids_to_anonymous_ids(&d.graders);
        for sub in &d.submissions {
            let mut pgs: Vec<&ProvisionalGradeRow> = d.grades.iter().filter(|g| g.submission_id == sub.id).collect();
            if moderates {
                // `sort_by { |pg| pg.final ? CanvasSort::Last : pg.created_at }`
                pgs.sort_by_key(|g| (g.r#final, g.created_at));
            } else {
                pgs.retain(|g| g.scorer_id == viewer_id);
            }
            let list = pgs
                .into_iter()
                .map(|pg| {
                    let mut obj = provisional_grade_attributes(pg, sub);
                    let url = if names {
                        format!(
                            "{origin}/courses/{}/gradebook/speed_grader?assignment_id={}&student_id={}",
                            a.context_id, a.id, sub.user_id
                        )
                    } else {
                        format!(
                            "{origin}/courses/{}/gradebook/speed_grader?anonymous_id={}&assignment_id={}",
                            a.context_id,
                            sub.anonymous_id.as_deref().unwrap_or(""),
                            a.id
                        )
                    };
                    obj.insert("speedgrader_url".into(), json!(url));
                    if !identities {
                        obj.shift_remove("scorer_id");
                        obj.insert("anonymous_grader_id".into(), json!(anon_graders.get(&pg.scorer_id)));
                    }
                    Value::Object(obj)
                })
                .collect();
            out.insert(sub.id, Value::Array(list));
        }
    }
    out
}

/// `@assignment.create_moderation_grader(@current_user, occupy_slot: false)`
/// unless the viewer already is one: the assignment's moderation graders after.
pub(crate) async fn ensure_moderation_grader(
    pool: &canvas_db::PgPool,
    assignment: &db::SgAssignment,
    me: i64,
    now: chrono::NaiveDateTime,
) -> Result<Vec<db::ModerationGraderRow>, Fallback> {
    if !assignment.moderated_grading {
        return Ok(vec![]);
    }
    let mut mod_graders = db::moderation_graders_for_assignment(pool, assignment.id).await?;
    if !mod_graders.iter().any(|mg| mg.user_id == me) {
        let existing_anon: Vec<String> = mod_graders.iter().map(|mg| mg.anonymous_id.clone()).collect();
        let new_anon = generate_anonymous_id(&existing_anon);
        // write-safety: Rails' rerun finds the grader
        let created = db::create_moderation_grader(pool, assignment.id, me, &new_anon, false, now).await?;
        mod_graders.push(created);
    }
    Ok(mod_graders)
}
