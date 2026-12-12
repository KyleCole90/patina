//! Shared helpers for the `quizzes` route group: policy evaluation for
//! `Quizzes::Quiz` and `Quizzes::QuizSubmission`, date overrides & visibility
//! (`DatesOverridable`, `DifferentiableAssignment`), YAML <-> JSON codecs, and
//! API serializers (`QuizSerializer`, `QuizQuestion`, `QuizGroup`,
//! `QuizSubmission`).

use std::collections::{HashMap, HashSet};

use axum::http::HeaderMap;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YamlValue};
use canvas_db::quizzes_store::{
    self as qdb, GradingPeriodRow, NewQuizFullRow, QuizAssignmentMeta, QuizGroupRow,
    QuizOverrideRow, QuizQuestionRow, QuizRow, QuizSubmissionRow,
};
use canvas_db::serializer_rows::Course;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::locked_for::{LockInfo, insert_lock_fields};
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Number, Value, json};

use super::super::courses::{Perm, strip_json};
use crate::api::{Call, Fallback};

pub const GRANULAR_MANAGE_ASSIGNMENT_PERMISSIONS: &[&str] = &[
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
];

/// Whether the client requested JSON-API (`Accept: application/vnd.api+json`).
pub fn accepts_jsonapi(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/vnd.api+json"))
}

pub fn parse_id(raw: &str) -> Result<Option<i64>, Fallback> {
    let s = strip_json(raw);
    let Some(gid) = GlobalId::parse(s) else {
        return Ok(None);
    };
    Ok(Some(gid.0))
}

pub fn fmt_time(dt: Option<NaiveDateTime>) -> Value {
    match dt {
        Some(t) => Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        None => Value::Null,
    }
}

pub fn fmt_opt_str(s: Option<&str>) -> Value {
    match s {
        Some(v) => Value::String(v.to_string()),
        None => Value::Null,
    }
}

pub fn fmt_opt_f64(v: Option<f64>) -> Value {
    match v {
        Some(f) => Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}

/// Parse an ISO-8601 timestamp string into naive UTC.
pub fn parse_iso8601_utc(s: &str) -> Option<NaiveDateTime> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        return Some(ndt);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(ndt);
    }
    None
}

/// Load `Perm` for a course and optional viewer user.
pub async fn load_course_perm<'a>(
    call: &'a Call,
    course_id: i64,
    extra_users: &[i64],
) -> Result<Perm<'a>, Fallback> {
    let mut users = Vec::new();
    if let Some(l) = &call.ctx.login {
        users.push(UserId(l.user.id));
    }
    for &uid in extra_users {
        if !users.contains(&UserId(uid)) {
            users.push(UserId(uid));
        }
    }
    let scope = GroupScope {
        users,
        accounts: vec![AccountId(call.ctx.domain_root_account.id)],
        courses: vec![CourseId(course_id)],
        ..GroupScope::default()
    };
    Perm::load(call, &scope).await
}

/// Evaluate a feature flag on a course or account via `canvas_flags`.
/// `AssignmentUtil.due_date_required_for_account?(course)`: SIS syncing that
/// requires due dates, under `new_sis_integrations`.
pub async fn due_date_required_for_account(call: &Call, account_id: i64) -> Result<bool, Fallback> {
    if !feature_enabled(call, ContextRef::Account(account_id), "new_sis_integrations").await? {
        return Ok(false);
    }
    let chain = canvas_db::page_env_store::account_chain_settings(call.ctx.app.db.default_pool(), account_id).await?;
    Ok(crate::page::env_helpers::account_inherited_bool(&chain, "sis_syncing", false)
        && crate::page::env_helpers::account_inherited_bool(&chain, "sis_require_assignment_due_date", false))
}

pub async fn feature_enabled(
    call: &Call,
    ctx: ContextRef,
    flag: &str,
) -> Result<bool, Fallback> {
    flag_enabled(&call.ctx, ctx, flag).await
}

pub(super) async fn flag_enabled(
    request: &crate::ctx::Ctx, ctx: ContextRef, flag: &str,
) -> Result<bool, Fallback> {
    let app = &request.app;
    let pool = app.db.default_pool();
    let site_admin_id = Some(crate::site_admin::id_at(app, request.clock.now_naive()).await?);
    let env = Env {
        pool, registry: &app.flags, site_admin_id,
        domain_root_account_id: Some(request.domain_root_account.id), local: app.test_mode,
    };
    let Some(target) = Target::load(&env, ctx).await? else {
        return Ok(false);
    };
    env.feature_enabled(&target, flag).await.map_err(crate::api::raised::db_err)
}

pub async fn site_admin_feature_enabled(call: &Call, flag: &str) -> Result<bool, Fallback> {
    let id = crate::site_admin::id_at(&call.ctx.app, call.ctx.clock.now_naive()).await?;
    feature_enabled(call, ContextRef::Account(id), flag).await
}

/// Check if the `quizzes` navigation tab is enabled for this course and user.
pub async fn quizzes_tab_enabled(
    call: &Call,
    perm: &mut Perm<'_>,
    course: &Course,
    me: Option<i64>,
) -> Result<bool, Fallback> {
    // Teachers / admins can always see hidden tabs.
    let can_manage = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me.map(UserId), "manage")
                || p.grants(c, me.map(UserId), "manage_course_content_edit")
                || p.grants(c, me.map(UserId), "read_as_admin")
        })
        .await?;
    if can_manage {
        return Ok(true);
    }
    // Check course.tab_configuration for quizzes hidden flag (`Course::TAB_QUIZZES = 4`).
    let pool = call.ctx.app.db.default_pool();
    if let Some(raw_tc) = qdb::course_tab_configuration(pool, course.id).await? {
        if let Ok(YamlValue::Array(items)) = yaml::decode(&raw_tc) {
            for item in items {
                let is_quizzes_tab = match item.get("id") {
                    Some(YamlValue::Int(4)) => true,
                    Some(YamlValue::Str(s)) | Some(YamlValue::Symbol(s)) => {
                        s == "quizzes" || s == "4"
                    }
                    _ => false,
                };
                if is_quizzes_tab && item.get("hidden").and_then(YamlValue::as_bool) == Some(true) {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

// ============================================================================
// YAML <-> JSON codecs (using `canvas_core::yaml`)
// ============================================================================

pub fn yaml_to_json(v: &YamlValue) -> Value {
    match v {
        YamlValue::Nil => Value::Null,
        YamlValue::Bool(b) => Value::Bool(*b),
        YamlValue::Int(i) => Value::Number((*i).into()),
        YamlValue::Float(f) => Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        YamlValue::BigDecimal(s) => yaml::parse_bigdecimal(s)
            .ok()
            .and_then(Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(s.clone())),
        YamlValue::Str(s) | YamlValue::Symbol(s) => Value::String(s.clone()),
        YamlValue::Binary(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
        YamlValue::Date(d) => Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        YamlValue::Time(t) | YamlValue::DateTime(t) => Value::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        YamlValue::Array(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        YamlValue::Hash(entries) | YamlValue::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let key = match k {
                    YamlValue::Str(s) | YamlValue::Symbol(s) => s.clone(),
                    YamlValue::Int(i) => i.to_string(),
                    other => yaml_to_json(other).to_string(),
                };
                m.insert(key, yaml_to_json(val));
            }
            Value::Object(m)
        }
        // `TimeWithZone#as_json`: its UTC time (the zones these quizzes store are UTC)
        YamlValue::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => ivars
            .iter()
            .find(|(k, _)| matches!(k, YamlValue::Str(s) if s == "utc"))
            .map_or(Value::Null, |(_, t)| yaml_to_json(t)),
        YamlValue::Object { ivars, .. } => {
            let mut m = Map::new();
            for (k, val) in ivars {
                let key = match k {
                    YamlValue::Str(s) | YamlValue::Symbol(s) => s.clone(),
                    other => yaml_to_json(other).to_string(),
                };
                m.insert(key, yaml_to_json(val));
            }
            Value::Object(m)
        }
    }
}

pub fn json_to_yaml(v: &Value) -> YamlValue {
    match v {
        Value::Null => YamlValue::Nil,
        Value::Bool(b) => YamlValue::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                YamlValue::Int(i)
            } else {
                YamlValue::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => YamlValue::Str(s.clone()),
        Value::Array(arr) => YamlValue::Array(arr.iter().map(json_to_yaml).collect()),
        Value::Object(map) => YamlValue::HashWithIndifferentAccess(
            map.iter()
                .map(|(k, val)| (YamlValue::Str(k.clone()), json_to_yaml(val)))
                .collect(),
        ),
    }
}

pub fn decode_yaml_json(raw: Option<&str>) -> Result<Option<Value>, Fallback> {
    let Some(s) = raw else {
        return Ok(None);
    };
    if s.trim().is_empty() {
        return Ok(None);
    }
    let y = crate::api::raised::yaml(s)?;
    Ok(Some(yaml_to_json(&y)))
}

// ============================================================================
// Course & Quiz policy (`Quizzes::Quiz#set_policy` & `QuizSubmission#set_policy`)
// ============================================================================

/// Pre-evaluated course-level permissions for the current user.
#[derive(Clone, Debug, Default)]
pub struct CoursePerms {
    pub read: bool,
    pub read_as_admin: bool,
    pub manage_assignments_add: bool,
    pub manage_assignments_edit: bool,
    pub manage_assignments_delete: bool,
    pub manage_grades: bool,
    pub view_all_grades: bool,
    pub participate_as_student: bool,
    pub view_quiz_answer_audits: bool,
    pub read_sis: bool,
    pub manage_sis: bool,
    pub account_membership_allows: bool,
    pub course_is_public: bool,
    pub user_is_student: bool,
    pub user_has_been_student: bool,
    pub user_has_been_admin: bool,
    pub user_is_observer: bool,
    pub has_limited_section_visibility: bool,
    pub visible_section_ids: Vec<i64>,
    pub observer_loaded: bool,
    pub observed_student_ids: Vec<i64>,
    pub observed_active_student_ids: Vec<i64>,
    pub observed_student_sections: HashMap<i64, Vec<i64>>,
    /// `user.differentiation_tags` group ids when the account lets quizzes be
    /// assigned to them (`Some([])` when it doesn't); `None`: not loaded, so a
    /// student's Group overrides go to Rails.
    pub observed_groups: HashMap<i64, Vec<i64>>,
    pub diff_tag_group_ids: Option<Vec<i64>>,
}

impl CoursePerms {
    pub fn may_manage_assignments(&self) -> bool {
        self.manage_assignments_add
            || self.manage_assignments_edit
            || self.manage_assignments_delete
    }

    pub fn is_teacher_or_admin_for_da(&self) -> bool {
        self.read_as_admin || self.manage_grades || self.may_manage_assignments()
    }
}

/// Populate observer-specific student & section lists on `CoursePerms` when
/// the viewer is an observer (no-op for non-observers).
pub async fn load_observer_context(
    pool: &canvas_db::PgPool,
    course_id: i64,
    me: Option<i64>,
    cp: &mut CoursePerms,
) -> Result<(), Fallback> {
    if !cp.user_is_observer {
        return Ok(());
    }
    let Some(uid) = me else {
        cp.observer_loaded = true;
        return Ok(());
    };
    let obs_ids = qdb::observed_student_ids_for_observer(pool, course_id, uid).await?;
    let active_ids = qdb::observed_active_student_ids_for_observer(pool, course_id, uid).await?;
    let mut all_uids = obs_ids.clone();
    for &id in &active_ids {
        if !all_uids.contains(&id) {
            all_uids.push(id);
        }
    }
    if !all_uids.contains(&uid) {
        all_uids.push(uid);
    }
    let sec_map = qdb::user_student_section_ids_multi(pool, course_id, &all_uids).await?;
    cp.observed_student_ids = obs_ids;
    cp.observed_active_student_ids = active_ids;
    cp.observed_student_sections = sec_map;
    cp.observer_loaded = true;
    Ok(())
}

pub async fn eval_course_perms(
    perm: &mut Perm<'_>,
    course: &Course,
    me: Option<i64>,
) -> Result<CoursePerms, Fallback> {
    let u = me.map(UserId);
    let cid = CourseId(course.id);
    let cp = perm
        .ask(|p| {
            let c = &p.facts.courses[&cid];
            let mut cp = CoursePerms {
                read: p.grants(c, u, "read"),
                read_as_admin: p.grants(c, u, "read_as_admin"),
                manage_assignments_add: p.grants(c, u, "manage_assignments_add"),
                manage_assignments_edit: p.grants(c, u, "manage_assignments_edit"),
                manage_assignments_delete: p.grants(c, u, "manage_assignments_delete"),
                manage_grades: p.grants(c, u, "manage_grades"),
                view_all_grades: p.grants(c, u, "view_all_grades"),
                participate_as_student: p.grants(c, u, "participate_as_student"),
                view_quiz_answer_audits: p.grants(c, u, "view_quiz_answer_audits"),
                read_sis: p.grants(c, u, "read_sis"),
                manage_sis: p.grants(c, u, "manage_sis"),
                account_membership_allows: false,
                course_is_public: c.is_public,
                user_is_student: false,
                user_has_been_student: false,
                user_has_been_admin: false,
                user_is_observer: false,
                has_limited_section_visibility: false,
                visible_section_ids: Vec::new(),
                observer_loaded: false,
                observed_student_ids: Vec::new(),
                observed_active_student_ids: Vec::new(),
                observed_student_sections: HashMap::new(),
                observed_groups: HashMap::new(),
                diff_tag_group_ids: None,
            };

            if let Some(uid) = u {
                for e in p.facts.enrollments.iter().filter(|e| e.course == cid && e.user == uid) {
                    let is_student = matches!(
                        e.kind,
                        canvas_policy::facts::EnrollmentType::Student
                            | canvas_policy::facts::EnrollmentType::StudentView
                    );
                    let is_admin = matches!(
                        e.kind,
                        canvas_policy::facts::EnrollmentType::Teacher
                            | canvas_policy::facts::EnrollmentType::Ta
                            | canvas_policy::facts::EnrollmentType::Designer
                    );
                    let is_obs = matches!(e.kind, canvas_policy::facts::EnrollmentType::Observer);
                    let not_inactive = !matches!(
                        e.workflow_state.as_str(),
                        "deleted" | "rejected" | "inactive"
                    );
                    if is_student && e.workflow_state == "active" {
                        cp.user_is_student = true;
                    }
                    if is_student && not_inactive {
                        cp.user_has_been_student = true;
                    }
                    if is_admin && not_inactive {
                        cp.user_has_been_admin = true;
                    }
                    if is_obs && not_inactive {
                        cp.user_is_observer = true;
                    }
                }
                let chain = p.chain_with_site_admin(c.account);
                cp.account_membership_allows = p
                    .facts
                    .account_users
                    .iter()
                    .any(|a| a.user == uid && a.active && chain.contains(&a.account));
            }
            cp
        })
        .await?;

    Ok(cp)
}

/// Helper: check if `overrides` grant visibility to a specific student user `uid`
/// with student section IDs `secs`.
pub fn overrides_grant_visibility_to_user(
    uid: i64,
    overrides: &[&QuizOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    secs: &[i64],
) -> Result<bool, Fallback> {
    let mut unassigned_section = false;
    let mut unassigned_adhoc = false;
    let mut matched_section = false;
    let mut matched_adhoc = false;
    let mut matched_course = false;
    for o in overrides {
        match o.set_type.as_str() {
            "Course" => {
                if !o.unassign_item {
                    matched_course = true;
                }
            }
            "CourseSection" => {
                if let Some(sid) = o.set_id {
                    if secs.contains(&sid) {
                        if o.unassign_item {
                            unassigned_section = true;
                        } else {
                            matched_section = true;
                        }
                    }
                }
            }
            "ADHOC" => {
                if override_students
                    .get(&o.id)
                    .is_some_and(|uids| uids.contains(&uid))
                {
                    if o.unassign_item {
                        unassigned_adhoc = true;
                    } else {
                        matched_adhoc = true;
                    }
                }
            }
            // Group membership and module overrides are handled by
            // the visibility service before evaluating the simple sets.
            "Noop" => {}
            _ => {}
        }
    }
    Ok(matched_course
        || (matched_section && !unassigned_section)
        || (matched_adhoc && !unassigned_adhoc))
}

/// `visible_to_user?` when the item's modules carry overrides: `visible_to_everyone`
/// (`course_overrides? || (!only_visible_to_overrides && modules_without_overrides?)`),
/// else `DifferentiableAssignment.filter` over the visibility service's SQL.
pub(super) async fn module_override_visible(
    pool: &canvas_db::PgPool,
    cp: &CoursePerms,
    me: Option<i64>,
    overrides: &[&QuizOverrideRow],
    only_visible_to_overrides: bool,
    item: (&str, i64),
    course_id: i64,
) -> Result<bool, Fallback> {
    let course_override = overrides.iter().any(|o| o.context_module_id.is_none() && o.set_type == "Course");
    if course_override
        || (!only_visible_to_overrides
            && qdb::in_module_without_overrides(pool, item.0, item.1).await.map_err(crate::api::raised::db_err)?)
    {
        return Ok(true);
    }
    let Some(uid) = me else {
        return Ok(false);
    };
    let mut user_ids = vec![uid];
    if cp.user_is_observer {
        if cp.observed_student_ids.is_empty() {
            return Ok(true);
        }
        user_ids.extend(&cp.observed_student_ids);
    }
    let visible = if item.0 == "Quizzes::Quiz" {
        canvas_db::modules_rows::visible_quiz_ids_for_students(pool, course_id, &user_ids).await
    } else {
        canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course_id, &user_ids).await
    };
    Ok(visible.map_err(crate::api::raised::db_err)?.contains(&item.1))
}

/// Evaluate `Quizzes::Quiz#visible_to_user?(user)` for a single quiz.
pub async fn quiz_visible_to_user(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    cp: &CoursePerms,
    me: Option<i64>,
    overrides: &[&QuizOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    student_section_ids: &[i64],
) -> Result<bool, Fallback> {
    if cp.is_teacher_or_admin_for_da() {
        return Ok(true);
    }
    if overrides.iter().any(|o| o.context_module_id.is_some() || o.set_type == "Group") {
        let item = ("Quizzes::Quiz", quiz.id);
        return module_override_visible(pool, cp, me, overrides, quiz.only_visible_to_overrides, item, quiz.context_id)
            .await;
    }
    if !quiz.only_visible_to_overrides {
        return Ok(true);
    }
    let Some(uid) = me else {
        return Ok(false);
    };
    if !quiz.is_published() {
        return Ok(false);
    }
    if cp.user_is_observer {
        // Observer following no students -> DifferentiableAssignment.filter does not filter.
        if cp.observed_student_ids.is_empty() {
            return Ok(true);
        }
        // Observer following students -> visible if visible to observer OR any observed student.
        if overrides_grant_visibility_to_user(uid, overrides, override_students, student_section_ids)? {
            return Ok(true);
        }
        for &obs_stu in &cp.observed_student_ids {
            let secs = cp
                .observed_student_sections
                .get(&obs_stu)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if overrides_grant_visibility_to_user(obs_stu, overrides, override_students, secs)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    overrides_grant_visibility_to_user(uid, overrides, override_students, student_section_ids)
}

/// Evaluate `Assignment#visible_to_user?(user)` for a New Quiz assignment.
pub async fn new_quiz_visible_to_user(
    pool: &canvas_db::PgPool,
    asg: &NewQuizFullRow,
    cp: &CoursePerms,
    me: Option<i64>,
    overrides: &[&QuizOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    student_section_ids: &[i64],
) -> Result<bool, Fallback> {
    if cp.is_teacher_or_admin_for_da() {
        return Ok(true);
    }
    if overrides.iter().any(|o| o.context_module_id.is_some() || o.set_type == "Group") {
        let item = ("Assignment", asg.id);
        return module_override_visible(pool, cp, me, overrides, asg.only_visible_to_overrides, item, asg.context_id)
            .await;
    }
    if !asg.only_visible_to_overrides {
        return Ok(true);
    }
    let Some(uid) = me else {
        return Ok(false);
    };
    if asg.workflow_state != "published" {
        return Ok(false);
    }
    if cp.user_is_observer {
        if cp.observed_student_ids.is_empty() {
            return Ok(true);
        }
        if overrides_grant_visibility_to_user(uid, overrides, override_students, student_section_ids)? {
            return Ok(true);
        }
        for &obs_stu in &cp.observed_student_ids {
            let secs = cp
                .observed_student_sections
                .get(&obs_stu)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if overrides_grant_visibility_to_user(obs_stu, overrides, override_students, secs)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    overrides_grant_visibility_to_user(uid, overrides, override_students, student_section_ids)
}

/// Exact port of `Quizzes::Quiz#set_policy` (`app/models/quizzes/quiz.rb:1135-1189`).
#[derive(Clone, Debug)]
pub struct QuizRights {
    pub read: bool,
    pub create: bool,
    pub manage: bool,
    pub update: bool,
    pub delete: bool,
    pub submit: bool,
    pub preview: bool,
    pub read_statistics: bool,
    pub grade: bool,
    pub review_grades: bool,
    pub view_answer_audits: bool,
    pub manage_assign_to: bool,
}

impl QuizRights {
    pub fn grants(&self, right: &str) -> bool {
        match right {
            "read" => self.read,
            "create" => self.create,
            "manage" => self.manage,
            "update" => self.update,
            "delete" => self.delete,
            "submit" => self.submit,
            "preview" => self.preview,
            "read_statistics" => self.read_statistics,
            "grade" => self.grade,
            "review_grades" => self.review_grades,
            "view_answer_audits" => self.view_answer_audits,
            "manage_assign_to" => self.manage_assign_to,
            _ => false,
        }
    }

    /// `quiz.rights_status(current_user, session)` — exact keys for `PermissionsSerializer`.
    pub fn to_json(&self) -> Value {
        json!({
            "read": self.read,
            "create": self.create,
            "manage": self.manage,
            "update": self.update,
            "submit": self.submit,
            "preview": self.preview,
            "delete": self.delete,
            "read_statistics": self.read_statistics,
            "grade": self.grade,
            "review_grades": self.review_grades,
            "view_answer_audits": self.view_answer_audits,
            "manage_assign_to": self.manage_assign_to,
        })
    }
}

fn trunc_seconds(dt: NaiveDateTime) -> NaiveDateTime {
    dt.with_second(0).and_then(|d| d.with_nanosecond(0)).unwrap_or(dt)
}

pub fn grading_period_is_closed(gp: &GradingPeriodRow, now: NaiveDateTime) -> bool {
    let close = gp.close_date.unwrap_or(gp.end_date);
    now > close
}

pub fn grading_period_in_date_range(gp: &GradingPeriodRow, date: NaiveDateTime) -> bool {
    let d = trunc_seconds(date);
    trunc_seconds(gp.start_date) < d && d <= trunc_seconds(gp.end_date)
}

/// Exact port of `GradingPeriodHelper.date_in_closed_grading_period?(date, periods)`.
pub fn date_in_closed_grading_period(
    date: Option<NaiveDateTime>,
    periods: &[GradingPeriodRow],
    now: NaiveDateTime,
) -> bool {
    if periods.is_empty() {
        return false;
    }
    match date {
        None => periods
            .iter()
            .max_by_key(|p| p.end_date)
            .is_some_and(|p| grading_period_is_closed(p, now)),
        Some(d) => periods
            .iter()
            .any(|p| grading_period_in_date_range(p, d) && grading_period_is_closed(p, now)),
    }
}

/// `Quizzes::Quiz#due_for_any_student_in_closed_grading_period?`.
async fn due_for_any_student_in_closed_grading_period(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let overrides = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &[]).await?;
    let has_overrides = !overrides.is_empty()
        || qdb::quiz_has_module_overrides(pool, course_id, quiz.id).await?;
    if quiz.due_at.is_none() && !has_overrides {
        return Ok(false);
    }
    let periods = qdb::course_grading_periods(pool, course_id).await?;
    Ok((!quiz.only_visible_to_overrides
        && date_in_closed_grading_period(quiz.due_at, &periods, now))
        || overrides
            .iter()
            .any(|o| date_in_closed_grading_period(o.due_at, &periods, now)))
}

pub async fn eval_quiz_rights(
    pool: &canvas_db::PgPool,
    _course: &Course,
    quiz: &QuizRow,
    cp: &CoursePerms,
    me: Option<i64>,
    visible_to_user: bool,
    course_has_grading_periods: bool,
    now: NaiveDateTime,
) -> Result<QuizRights, Fallback> {
    let available = quiz.is_published();
    let excused = if available && cp.participate_as_student && visible_to_user {
        if let (Some(aid), Some(uid)) = (quiz.assignment_id, me) {
            qdb::submission_excused_for_student(pool, aid, uid).await?
        } else {
            false
        }
    } else {
        false
    };

    let delete = if cp.manage_assignments_delete {
        cp.account_membership_allows
            || !course_has_grading_periods
            || !due_for_any_student_in_closed_grading_period(pool, _course.id, quiz, now).await?
    } else {
        false
    };

    let read = cp.manage_assignments_add
        || cp.manage_assignments_edit
        || cp.manage_grades
        || cp.read_as_admin
        || (available && cp.read)
        || (available && cp.participate_as_student && visible_to_user);

    let submit = cp.manage_assignments_edit
        || cp.manage_grades
        || (available && cp.course_is_public && !quiz.is_graded() && visible_to_user)
        || cp.read_as_admin
        || (available && cp.participate_as_student && visible_to_user && !excused);

    Ok(QuizRights {
        read,
        create: cp.manage_assignments_add,
        manage: cp.manage_assignments_edit,
        update: cp.manage_assignments_edit,
        delete,
        submit,
        preview: cp.manage_assignments_edit || cp.read_as_admin,
        read_statistics: cp.manage_grades || cp.view_all_grades,
        grade: cp.manage_grades,
        review_grades: cp.manage_grades || cp.view_all_grades,
        view_answer_audits: cp.view_quiz_answer_audits,
        manage_assign_to: me.is_some() && cp.manage_assignments_edit,
    })
}

/// Exact port of `Quizzes::QuizSubmission#set_policy` (`app/models/quizzes/quiz_submission.rb:160-185`).
pub async fn quiz_submission_grants_right(
    pool: &canvas_db::PgPool,
    course: &Course,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    quiz_rights: &QuizRights,
    cp: &CoursePerms,
    me: Option<i64>,
    now: NaiveDateTime,
    timer_autosubmit_disabled: bool,
    right: &str,
) -> Result<bool, Fallback> {
    let is_owner = me.is_some() && me == qs.user_id;
    match right {
        "read" => {
            if is_owner || quiz_rights.review_grades {
                return Ok(true);
            }
            if let (Some(obs), Some(stu)) = (me, qs.user_id) {
                if qdb::has_active_observer_enrollment(pool, course.id, obs, stu).await? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        "update" => Ok(is_owner && qs.is_untaken()),
        "record_events" => {
            if !quiz.is_graded() && cp.course_is_public {
                return Ok(true);
            }
            if is_owner {
                // `end_date_is_valid?`:
                // quiz.grants_right?(user, :submit) && !overdue_and_needs_submission?(strict: true) && !end_date_needs_recalculated?
                let end_date_needs_recalc = qs.end_at.is_none() && quiz.time_limit.is_some();
                let overdue_strict = if qs.is_untaken() {
                    if let Some(end_at) = qs.end_at {
                        let threshold = now - chrono::TimeDelta::minutes(1);
                        if end_at < threshold {
                            !timer_autosubmit_disabled
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if quiz_rights.submit && !overdue_strict && !end_date_needs_recalc {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        "update_scores" | "add_attempts" | "view_log" => Ok(cp.manage_grades),
        _ => Ok(false),
    }
}

// ============================================================================
// DatesOverridable (`dates_hash_visible_to`) for Quizzes & New Quizzes
// ============================================================================

pub struct BaseDates {
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

#[derive(Clone, Debug)]
pub struct ResolvedDate {
    pub id: Option<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub title: String,
    pub base: bool,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    /// `as_hash_for(user)` drops the title of a Group the user can't read.
    pub hide_title: bool,
}

impl ResolvedDate {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        if let Some(id) = self.id {
            m.insert("id".into(), Value::Number(id.into()));
        }
        m.insert("due_at".into(), fmt_time(self.due_at));
        m.insert("unlock_at".into(), fmt_time(self.unlock_at));
        m.insert("lock_at".into(), fmt_time(self.lock_at));
        if !self.hide_title {
            m.insert("title".into(), Value::String(self.title.clone()));
        }
        if self.base {
            m.insert("base".into(), Value::Bool(true));
        }
        if let Some(st) = &self.set_type {
            m.insert("set_type".into(), Value::String(st.clone()));
            m.insert("set_id".into(), json!(self.set_id));
        }
        Value::Object(m)
    }
}

/// Port of `DatesOverridable#dates_hash_visible_to(user, include_all_dates:)`.
/// Group overrides on a quiz target non-collaborative groups. Resolve
/// memberships for the viewer and any active observed students separately.
pub(super) async fn load_date_groups(
    pool: &canvas_db::PgPool, account_id: i64, me: Option<i64>, cp: &mut CoursePerms,
) -> Result<(), Fallback> {
    if cp.diff_tag_group_ids.is_some() { return Ok(()); }
    let Some(uid) = me else { return Ok(()) };
    let chain = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
    if crate::page::env_helpers::account_inherited_bool(&chain, "allow_assign_to_differentiation_tags", false) {
        cp.diff_tag_group_ids = Some(qdb::user_differentiation_tag_ids(pool, uid).await?);
        for &student in &cp.observed_active_student_ids {
            cp.observed_groups.insert(student, qdb::user_differentiation_tag_ids(pool, student).await?);
        }
    } else {
        cp.diff_tag_group_ids = Some(Vec::new());
    }
    Ok(())
}

pub fn resolve_dates_visible_to(
    base: &BaseDates,
    all_ovs: &[&QuizOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    cp: &CoursePerms,
    me: Option<i64>,
    student_section_ids: &[i64],
    active_sections_count: i64,
    include_all_dates: bool,
) -> Result<Vec<ResolvedDate>, Fallback> {
    let is_admin = include_all_dates
        || me.is_none()
        || cp.user_has_been_admin
        || (!cp.user_has_been_student && !cp.user_is_observer);
    let module_ovs = all_ovs.iter().any(|o| o.context_module_id.is_some());

    // Observer with active observed students (not admin): union of each observed student's dates.
    if !include_all_dates && cp.user_is_observer && !cp.user_has_been_admin {
        if !cp.observed_active_student_ids.is_empty() {
            let mut combined: Vec<ResolvedDate> = Vec::new();
            let mut seen_ids: HashSet<Option<i64>> = HashSet::new();
            for &stu_id in &cp.observed_active_student_ids {
                let secs = cp
                    .observed_student_sections
                    .get(&stu_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut stu_cp = CoursePerms {
                    user_has_been_student: true,
                    user_is_student: true,
                    ..CoursePerms::default()
                };
                stu_cp.observer_loaded = true;
                stu_cp.diff_tag_group_ids = cp.observed_groups.get(&stu_id).cloned();
                let dates = resolve_dates_visible_to(
                    base,
                    all_ovs,
                    override_students,
                    &stu_cp,
                    Some(stu_id),
                    secs,
                    active_sections_count,
                    false,
                )?;
                for d in dates {
                    let key = if d.base { None } else { d.id };
                    if seen_ids.insert(key) {
                        combined.push(d);
                    }
                }
            }
            combined.sort_by(|a, b| match (a.due_at, b.due_at) {
                (Some(da), Some(db)) => da.cmp(&db),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
            return Ok(combined);
        }
    }

    let selected_ovs: Vec<&QuizOverrideRow> = if include_all_dates || cp.user_has_been_admin || me.is_none() {
        all_ovs.to_vec()
    } else if cp.user_has_been_student || cp.user_is_observer {
        let uid = me.unwrap();
        let mut matched = Vec::new();
        for &o in all_ovs {
            if o.unassign_item {
                continue;
            }
            let applies = match o.set_type.as_str() {
                "Course" => true,
                "CourseSection" => o.set_id.is_some_and(|sid| student_section_ids.contains(&sid)),
                "ADHOC" => override_students
                    .get(&o.id)
                    .is_some_and(|uids| uids.contains(&uid)),
                // `differentiation_tag_overrides`
                "Group" => cp
                    .diff_tag_group_ids
                    .as_ref()
                    .is_some_and(|g| o.set_id.is_some_and(|sid| g.contains(&sid))),
                _ => false,
            };
            if applies {
                matched.push(o);
            }
        }
        matched
    } else {
        all_ovs.to_vec()
    };

    let include_base = !base.only_visible_to_overrides && (selected_ovs.is_empty() || is_admin);

    // `get_overridden_assignees`: sets more than one override targets, whose
    // module overrides give way
    let (dup_sections, dup_groups, dup_students) = if module_ovs {
        let mut secs: HashMap<i64, usize> = HashMap::new();
        let mut groups: HashMap<i64, usize> = HashMap::new();
        let mut studs: HashMap<i64, usize> = HashMap::new();
        for o in &selected_ovs {
            match (o.set_type.as_str(), o.set_id) {
                ("CourseSection", Some(id)) => *secs.entry(id).or_default() += 1,
                ("Group", Some(id)) => *groups.entry(id).or_default() += 1,
                ("ADHOC", _) => {
                    for &u in override_students.get(&o.id).map(Vec::as_slice).unwrap_or(&[]) {
                        *studs.entry(u).or_default() += 1;
                    }
                }
                _ => {}
            }
        }
        let dups = |m: HashMap<i64, usize>| -> HashSet<i64> {
            m.into_iter().filter(|(_, n)| *n > 1).map(|(k, _)| k).collect()
        };
        (dups(secs), dups(groups), dups(studs))
    } else {
        Default::default()
    };

    let mut result: Vec<ResolvedDate> = Vec::new();
    let mut section_override_ids: Vec<i64> = Vec::new();
    let mut everyone_overrides: Vec<ResolvedDate> = Vec::new();

    if include_base {
        everyone_overrides.push(ResolvedDate {
            id: None,
            due_at: base.due_at,
            unlock_at: base.unlock_at,
            lock_at: base.lock_at,
            title: "Everyone".into(),
            base: true,
            set_type: None,
            set_id: None,
            hide_title: false,
        });
    }

    for &o in &selected_ovs {
        if o.unassign_item {
            continue;
        }
        let mut title = o.title.clone().unwrap_or_default();
        if o.context_module_id.is_some() {
            match (o.set_type.as_str(), o.set_id) {
                ("CourseSection", Some(id)) if dup_sections.contains(&id) => continue,
                ("Group", Some(id)) if dup_groups.contains(&id) => continue,
                ("ADHOC", _) => {
                    let mut ids = override_students.get(&o.id).cloned().unwrap_or_default();
                    if !dup_students.is_empty() {
                        ids.retain(|u| !dup_students.contains(u));
                        if ids.is_empty() {
                            continue;
                        }
                    }
                    if !ids.is_empty() {
                        title = format!("{} students", ids.len());
                    }
                }
                _ => {}
            }
        }
        let rd = ResolvedDate {
            id: Some(o.id),
            due_at: o.due_at,
            unlock_at: o.unlock_at,
            lock_at: o.lock_at,
            title,
            base: false,
            set_type: Some(o.set_type.clone()),
            set_id: o.set_id,
            // a student can't read a differentiation tag
            hide_title: !is_admin && o.set_type == "Group",
        };
        if o.set_type == "CourseSection" {
            if let Some(sid) = o.set_id {
                section_override_ids.push(sid);
            }
        }
        if o.set_type == "Course" {
            everyone_overrides.push(rd);
        } else {
            result.push(rd);
        }
    }

    let include_everyone = if active_sections_count > 0 {
        !everyone_overrides.is_empty()
            && (section_override_ids.len() as i64) != active_sections_count
    } else {
        !everyone_overrides.is_empty()
    };

    if include_everyone {
        if everyone_overrides.len() > 1 {
            everyone_overrides.retain(|o| !o.base);
        }
        if let Some(mut ev) = everyone_overrides.into_iter().next() {
            ev.title = if result.is_empty() {
                "Everyone".into()
            } else {
                "Everyone else".into()
            };
            result.push(ev);
        }
    }

    // Sort: non-null due_at ascending first, then null due_at
    result.sort_by(|a, b| match (a.due_at, b.due_at) {
        (Some(da), Some(db)) => da.cmp(&db),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });

    Ok(result)
}

// ============================================================================
// Serializers
// ============================================================================

/// A quiz's dates once `context_module_overrides` join its own overrides.
pub struct ModuleDates {
    /// `overrides_for(user)` (`dates_hash_visible_to`)
    pub visible: Vec<QuizOverrideRow>,
    /// `all_due_dates`: every active override, by id
    pub all: Vec<QuizOverrideRow>,
    /// ADHOC students among the viewer's visible enrollments
    pub students: HashMap<i64, Vec<i64>>,
    pub visible_to_everyone: bool,
}

/// Options for `serialize_quiz_json`.
#[derive(Clone)]
pub struct QuizJsonOpts {
    pub include_question_types: bool,
    pub jsonapi: bool,
    pub skip_date_overrides: bool,
    pub skip_lock_tests: bool,
    pub skip_description: bool,
    pub skip_permissions: bool,
    /// The module lock the caller already evaluated (`Some(None)`: none).
    pub module_lock: Option<Option<LockInfo>>,
    /// Module overrides reach the quiz: the date lists the caller built.
    pub module_dates: Option<std::sync::Arc<ModuleDates>>,
}

impl Default for QuizJsonOpts {
    fn default() -> Self {
        Self {
            include_question_types: false,
            jsonapi: false,
            skip_date_overrides: false,
            skip_lock_tests: false,
            skip_description: false,
            module_lock: None,
            module_dates: None,
            skip_permissions: false,
        }
    }
}

/// Port of `Quizzes::QuizSerializer` / `Quizzes::QuizApiSerializer`.
#[allow(clippy::too_many_arguments)]
pub async fn serialize_quiz_json(
    call: &Call,
    pool: &canvas_db::PgPool,
    course: &Course,
    quiz: &QuizRow,
    asg_meta: Option<&QuizAssignmentMeta>,
    cp: &CoursePerms,
    rights: &QuizRights,
    overrides: &[&QuizOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    student_section_ids: &[i64],
    active_sections_count: i64,
    version_number: i64,
    can_unpublish: bool,
    in_module: bool,
    in_paced_course: bool,
    opts: &QuizJsonOpts,
) -> Result<Value, Fallback> {
    let origin = &call.origin;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let timer_autosubmit_flag = if quiz.disable_timer_autosubmission {
        feature_enabled(
            call,
            ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?
    } else {
        false
    };
    let mut v = serialize_quiz_json_parts(
        &call.ctx,
        origin,
        me,
        now,
        timer_autosubmit_flag,
        pool,
        course,
        quiz,
        asg_meta,
        cp,
        rights,
        overrides,
        override_students,
        student_section_ids,
        active_sections_count,
        version_number,
        can_unpublish,
        in_module,
        in_paced_course,
        opts,
    )
    .await?;
    if let Some(desc) = api_description(&crate::user_content::Req::from(call), quiz, course.id, me, cp.course_is_public).await? {
        set_api_description(&mut v, desc);
    }
    Ok(v)
}

/// `QuizSerializer#description`'s `api_user_content(description, context, user)`,
/// for a caller to run before its first write. The serializer writes the
/// stored HTML, so every caller puts this in with [`set_api_description`].
pub async fn api_description(
    req: &crate::user_content::Req<'_>,
    quiz: &QuizRow,
    course_id: i64,
    me: Option<i64>,
    course_is_public: bool,
) -> Result<Option<String>, Fallback> {
    let Some(desc) = quiz.description.as_deref() else {
        return Ok(None);
    };
    let c = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: None,
        location: None,
        viewer: me,
        is_public: course_is_public,
    };
    Ok(Some(crate::user_content::rewrite_in(req, desc, &c).await?))
}

/// Puts [`api_description`]'s HTML into serialized quiz JSON, unless the
/// serializer hid the description (a locked quiz shows a student "").
pub fn set_api_description(v: &mut Value, rendered: String) {
    if let Some(Value::String(desc)) = v.get_mut("description").filter(|d| d.as_str().is_some_and(|s| !s.is_empty())) {
        *desc = rendered;
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn serialize_quiz_json_parts(
    ctx: &crate::ctx::Ctx,
    origin: &str,
    me: Option<i64>,
    now: NaiveDateTime,
    timer_autosubmit_flag: bool,
    pool: &canvas_db::PgPool,
    course: &Course,
    quiz: &QuizRow,
    asg_meta: Option<&QuizAssignmentMeta>,
    cp: &CoursePerms,
    rights: &QuizRights,
    overrides: &[&QuizOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    student_section_ids: &[i64],
    active_sections_count: i64,
    version_number: i64,
    can_unpublish: bool,
    in_module: bool,
    in_paced_course: bool,
    opts: &QuizJsonOpts,
) -> Result<Value, Fallback> {


    // `locked_for?`'s module lock, when the caller didn't evaluate it
    let with_lock;
    let opts = match me {
        Some(uid) if !opts.skip_lock_tests && opts.module_lock.is_none() && in_module && !cp.read_as_admin => {
            let (_, lock) =
                super::module_action::load_with_lock(ctx, course.id, quiz.id, quiz.assignment_id, uid, now, false).await?;
            with_lock = QuizJsonOpts { module_lock: Some(lock), ..opts.clone() };
            &with_lock
        }
        _ => opts,
    };
    let md = opts.module_dates.as_deref();
    let visible_to_everyone = md.map_or(!quiz.only_visible_to_overrides, |m| m.visible_to_everyone);
    let base_dates = BaseDates {
        due_at: quiz.due_at,
        unlock_at: quiz.unlock_at,
        lock_at: quiz.lock_at,
        only_visible_to_overrides: !visible_to_everyone,
    };
    let md_visible: Option<Vec<&QuizOverrideRow>> = md.map(|m| m.visible.iter().collect());
    let md_all: Option<Vec<&QuizOverrideRow>> = md.map(|m| m.all.iter().collect());
    let date_students = md.map_or(override_students, |m| &m.students);
    let mut group_cp;
    let cp = if cp.diff_tag_group_ids.is_none() && md_visible.as_deref().unwrap_or(overrides)
        .iter().any(|o| o.set_type == "Group")
    {
        group_cp = cp.clone();
        load_date_groups(pool, course.account_id, me, &mut group_cp).await?;
        &group_cp
    } else { cp };
    let due_dates = if opts.skip_date_overrides {
        Vec::new()
    } else {
        resolve_dates_visible_to(
            &base_dates,
            md_visible.as_deref().unwrap_or(overrides),
            date_students,
            cp,
            me,
            student_section_ids,
            active_sections_count,
            false,
        )?
    };
    let all_dates = if opts.skip_date_overrides {
        Vec::new()
    } else {
        resolve_dates_visible_to(
            &base_dates,
            md_all.as_deref().unwrap_or(overrides),
            date_students,
            cp,
            me,
            student_section_ids,
            active_sections_count,
            true,
        )?
    };

    let (eff_due, eff_lock, eff_unlock) = if !opts.skip_date_overrides
        && cp.user_has_been_student
        && !due_dates.is_empty()
    {
        (due_dates[0].due_at, due_dates[0].lock_at, due_dates[0].unlock_at)
    } else {
        (quiz.due_at, quiz.lock_at, quiz.unlock_at)
    };

    // Lock check (`Quizzes::Quiz#low_level_locked_for?` via `LockedFor#locked_for?`)
    let lock_info: Option<LockInfo> = if opts.skip_lock_tests || me.is_none() {
        None
    } else {
        let unlocked_manually = if let Some(uid) = me {
            qdb::find_quiz_submission_for_user(pool, quiz.id, uid, false)
                .await?
                .and_then(|qs| qs.manually_unlocked)
                .unwrap_or(false)
        } else {
            false
        };
        if unlocked_manually {
            None
        } else if !in_paced_course && eff_unlock.is_some_and(|u| u > now) {
            Some(LockInfo {
                asset_string: format!("quizzes:quiz_{}", quiz.id),
                unlock_at: eff_unlock,
                lock_at: None,
                can_view: None,
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            })
        } else if !in_paced_course && eff_lock.is_some_and(|l| l <= now) {
            Some(LockInfo {
                asset_string: format!("quizzes:quiz_{}", quiz.id),
                unlock_at: None,
                lock_at: eff_lock,
                can_view: Some(true),
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            })
        } else if let Some(lock) = opts.module_lock.clone().flatten().filter(|_| in_module && !cp.read_as_admin) {
            Some(lock)
        } else if in_module && !cp.read_as_admin {
            if !cp.course_is_public && !cp.participate_as_student && !cp.user_is_observer {
                Some(LockInfo {
                    asset_string: format!("quizzes:quiz_{}", quiz.id),
                    unlock_at: None,
                    lock_at: None,
                    can_view: None,
                    context_module: None,
                    manually_locked: None,
                    missing_permission: Some("participate_as_student".to_string()),
                })
            } else {
                None
            }
        } else if !cp.course_is_public && !cp.participate_as_student && !cp.user_is_observer {
            Some(LockInfo {
                asset_string: format!("quizzes:quiz_{}", quiz.id),
                unlock_at: None,
                lock_at: None,
                can_view: None,
                context_module: None,
                manually_locked: None,
                missing_permission: Some("participate_as_student".to_string()),
            })
        } else {
            None
        }
    };

    let user_may_grade = cp.manage_grades;
    let user_may_manage = cp.may_manage_assignments();
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission && timer_autosubmit_flag;

    let id_val = |id: i64| -> Value {
        if opts.jsonapi {
            Value::String(id.to_string())
        } else {
            Value::Number(id.into())
        }
    };

    let mut m = Map::new();
    m.insert("id".into(), id_val(quiz.id));
    m.insert("title".into(), fmt_opt_str(quiz.title.as_deref()));
    m.insert(
        "html_url".into(),
        Value::String(format!("{origin}/courses/{}/quizzes/{}", course.id, quiz.id)),
    );
    m.insert(
        "mobile_url".into(),
        Value::String(format!(
            "{origin}/courses/{}/quizzes/{}?force_user=1&persist_headless=1",
            course.id, quiz.id
        )),
    );
    if !opts.skip_description {
        let hide_desc = cp.user_is_student && lock_info.is_some();
        let desc = if hide_desc {
            Value::String(String::new())
        } else {
            fmt_opt_str(quiz.description.as_deref())
        };
        m.insert("description".into(), desc);
    }
    m.insert("quiz_type".into(), fmt_opt_str(quiz.quiz_type.as_deref()));
    m.insert(
        "time_limit".into(),
        quiz.time_limit
            .map(|t| Value::Number(t.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "timer_autosubmit_disabled".into(),
        Value::Bool(timer_autosubmit_disabled),
    );
    m.insert("shuffle_answers".into(), Value::Bool(quiz.shuffle_answers));
    m.insert(
        "show_correct_answers".into(),
        Value::Bool(quiz.show_correct_answers),
    );
    m.insert(
        "scoring_policy".into(),
        fmt_opt_str(quiz.scoring_policy.as_deref()),
    );
    m.insert(
        "allowed_attempts".into(),
        quiz.allowed_attempts
            .map(|a| Value::Number(a.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "one_question_at_a_time".into(),
        Value::Bool(quiz.one_question_at_a_time),
    );
    m.insert(
        "question_count".into(),
        Value::Number(quiz.available_question_count().into()),
    );
    m.insert("points_possible".into(), fmt_opt_f64(quiz.points_possible));
    m.insert("cant_go_back".into(), Value::Bool(quiz.cant_go_back));
    if user_may_grade || user_may_manage {
        m.insert("access_code".into(), fmt_opt_str(quiz.access_code.as_deref()));
    }
    m.insert("ip_filter".into(), fmt_opt_str(quiz.ip_filter.as_deref()));
    m.insert("due_at".into(), fmt_time(eff_due));
    m.insert("lock_at".into(), fmt_time(eff_lock));
    m.insert("unlock_at".into(), fmt_time(eff_unlock));
    m.insert("published".into(), Value::Bool(quiz.is_published()));
    if opts.jsonapi && user_may_manage {
        m.insert("deleted".into(), Value::Bool(quiz.is_deleted()));
    }
    if user_may_manage {
        m.insert("unpublishable".into(), Value::Bool(can_unpublish));
    }
    if !opts.skip_lock_tests {
        insert_lock_fields(&mut m, lock_info.as_ref(), "quiz", Some(course.id), origin, now);
        // `LockedSerializer#lock_explanation` passes `include_js: false`
        if let Some(Value::String(e)) = m.get_mut("lock_explanation") {
            *e = e.replace(
                "<a style='display: none;' class='module_prerequisites_fallback'",
                "<a  class='module_prerequisites_fallback'",
            );
        }
    }
    m.insert("hide_results".into(), fmt_opt_str(quiz.hide_results.as_deref()));
    m.insert(
        "show_correct_answers_at".into(),
        fmt_time(quiz.show_correct_answers_at),
    );
    m.insert(
        "hide_correct_answers_at".into(),
        fmt_time(quiz.hide_correct_answers_at),
    );

    // `include_all_dates?`: `!skip_date_overrides && due_dates == all_dates`
    if !opts.skip_date_overrides {
        let due_json: Vec<Value> = due_dates.iter().map(ResolvedDate::to_json).collect();
        let all_json: Vec<Value> = all_dates.iter().map(ResolvedDate::to_json).collect();
        if due_json == all_json {
            m.insert("all_dates".into(), Value::Array(all_json));
        }
    }

    if user_may_manage {
        m.insert("can_unpublish".into(), Value::Bool(can_unpublish));
    }
    m.insert("can_update".into(), Value::Bool(rights.update));
    m.insert(
        "require_lockdown_browser".into(),
        Value::Bool(requires_lockdown_browser(quiz.require_lockdown_browser)),
    );
    m.insert(
        "require_lockdown_browser_for_results".into(),
        Value::Bool(requires_lockdown_browser(quiz.require_lockdown_browser_for_results)),
    );
    m.insert(
        "require_lockdown_browser_monitor".into(),
        Value::Bool(requires_lockdown_browser(quiz.require_lockdown_browser_monitor)),
    );
    m.insert(
        "lockdown_browser_monitor_data".into(),
        fmt_opt_str(quiz.lockdown_browser_monitor_data.as_deref()),
    );
    if user_may_grade {
        let sg_url = match asg_meta {
            Some(a) if quiz.is_published() && (cp.manage_grades || cp.view_all_grades) => {
                Value::String(format!(
                    "{origin}/courses/{}/gradebook/speed_grader?assignment_id={}",
                    course.id, a.id
                ))
            }
            _ => Value::Null,
        };
        m.insert("speed_grader_url".into(), sg_url);
    }
    if !opts.skip_permissions {
        m.insert("permissions".into(), rights.to_json());
    }
    let reports_url = format!("{origin}/api/v1/courses/{}/quizzes/{}/reports", course.id, quiz.id);
    let stats_url = format!(
        "{origin}/api/v1/courses/{}/quizzes/{}/statistics",
        course.id, quiz.id
    );
    if !opts.jsonapi {
        m.insert("quiz_reports_url".into(), Value::String(reports_url.clone()));
        m.insert("quiz_statistics_url".into(), Value::String(stats_url.clone()));
    }
    if user_may_grade {
        m.insert(
            "message_students_url".into(),
            Value::String(format!(
                "{origin}/api/v1/courses/{}/quizzes/{}/submission_users/message",
                course.id, quiz.id
            )),
        );
    }
    if opts.jsonapi {
        m.insert(
            "quiz_submission_html_url".into(),
            Value::String(format!(
                "{origin}/courses/{}/quizzes/{}/submission_html",
                course.id, quiz.id
            )),
        );
    }
    if user_may_grade {
        m.insert(
            "section_count".into(),
            Value::Number(active_sections_count.into()),
        );
    }
    if opts.jsonapi && user_may_manage {
        m.insert(
            "moderate_url".into(),
            Value::String(format!(
                "{origin}/courses/{}/quizzes/{}/moderate",
                course.id, quiz.id
            )),
        );
    }
    if opts.jsonapi {
        if let Some(uid) = me {
            m.insert(
                "take_quiz_url".into(),
                Value::String(format!(
                    "{origin}/courses/{}/quizzes/{}/take?user_id={uid}",
                    course.id, quiz.id
                )),
            );
        }
    }
    if opts.jsonapi && user_may_manage {
        m.insert(
            "quiz_extensions_url".into(),
            Value::String(format!(
                "{origin}/api/v1/courses/{}/quizzes/{}/extensions",
                course.id, quiz.id
            )),
        );
    }
    m.insert(
        "important_dates".into(),
        Value::Bool(asg_meta.is_some_and(|a| a.important_dates)),
    );

    let parsed_qd = decode_yaml_json(quiz.quiz_data.as_deref())?;
    let has_file_uploads = parsed_qd
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .any(|d| d.get("question_type").and_then(Value::as_str) == Some("file_upload_question"))
        });

    if opts.jsonapi && user_may_grade && has_file_uploads {
        m.insert(
            "quiz_submissions_zip_url".into(),
            Value::String(format!(
                "{origin}/courses/{}/quizzes/{}/submissions?zip=1",
                course.id, quiz.id
            )),
        );
    }
    if opts.jsonapi && user_may_grade && user_may_manage {
        m.insert(
            "preview_url".into(),
            Value::String(format!(
                "{origin}/courses/{}/quizzes/{}/take?preview=1",
                course.id, quiz.id
            )),
        );
    }
    m.insert(
        "quiz_submission_versions_html_url".into(),
        Value::String(format!(
            "{origin}/courses/{}/quizzes/{}/submission_versions",
            course.id, quiz.id
        )),
    );
    m.insert(
        "assignment_id".into(),
        quiz.assignment_id.map(id_val).unwrap_or(Value::Null),
    );
    m.insert("one_time_results".into(), Value::Bool(quiz.one_time_results));
    if user_may_grade {
        m.insert(
            "only_visible_to_overrides".into(),
            Value::Bool(quiz.only_visible_to_overrides),
        );
    }
    m.insert(
        "visible_to_everyone".into(),
        Value::Bool(visible_to_everyone),
    );
    m.insert(
        "assignment_group_id".into(),
        quiz.assignment_group_id.map(id_val).unwrap_or(Value::Null),
    );
    m.insert(
        "show_correct_answers_last_attempt".into(),
        Value::Bool(quiz.show_correct_answers_last_attempt),
    );
    m.insert("version_number".into(), Value::Number(version_number.into()));
    m.insert(
        "has_access_code".into(),
        Value::Bool(quiz.access_code.as_deref().is_some_and(|s| !s.trim().is_empty())),
    );
    m.insert(
        "post_to_sis".into(),
        match asg_meta.and_then(|a| a.post_to_sis) {
            Some(b) => Value::Bool(b),
            None => Value::Null,
        },
    );
    if quiz.is_survey() {
        m.insert(
            "anonymous_submissions".into(),
            Value::Bool(quiz.anonymous_submissions),
        );
    }
    m.insert("migration_id".into(), fmt_opt_str(quiz.migration_id.as_deref()));
    m.insert("in_paced_course".into(), Value::Bool(in_paced_course));

    if opts.include_question_types {
        let mut qtypes: Vec<String> = Vec::new();
        if let Some(arr) = parsed_qd.as_ref().and_then(Value::as_array) {
            for datum in arr {
                if datum.get("entry_type").and_then(Value::as_str) == Some("quiz_group") {
                    if let Some(bank_id) = datum.get("assessment_question_bank_id").and_then(Value::as_i64) {
                        for raw_aq in qdb::bank_assessment_question_data(pool, bank_id).await? {
                            if let Some(v) = decode_yaml_json(raw_aq.as_deref())? {
                                if let Some(qt) = v.get("question_type").and_then(Value::as_str) {
                                    if !qtypes.iter().any(|x| x == qt) {
                                        qtypes.push(qt.to_string());
                                    }
                                }
                            }
                        }
                    } else if let Some(qs) = datum.get("questions").and_then(Value::as_array) {
                        for q in qs {
                            if let Some(qt) = q.get("question_type").and_then(Value::as_str) {
                                if !qtypes.iter().any(|x| x == qt) {
                                    qtypes.push(qt.to_string());
                                }
                            }
                        }
                    }
                } else if let Some(qt) = datum.get("question_type").and_then(Value::as_str) {
                    if !qtypes.iter().any(|x| x == qt) {
                        qtypes.push(qt.to_string());
                    }
                }
            }
        }
        m.insert(
            "question_types".into(),
            Value::Array(qtypes.into_iter().map(Value::String).collect()),
        );
    }

    if opts.jsonapi {
        let mut links = Map::new();
        links.insert("quiz_statistics".into(), Value::String(stats_url));
        links.insert("quiz_reports".into(), Value::String(reports_url));
        m.insert("links".into(), Value::Object(links));
    }

    Ok(Value::Object(m))
}

/// Port of `Api::V1::QuizGroup#quiz_group_json`.
pub fn serialize_quiz_group_json(g: &QuizGroupRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), Value::Number(g.id.into()));
    m.insert("quiz_id".into(), Value::Number(g.quiz_id.into()));
    m.insert("name".into(), fmt_opt_str(g.name.as_deref()));
    m.insert(
        "pick_count".into(),
        g.pick_count.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    m.insert("question_points".into(), fmt_opt_f64(g.question_points));
    m.insert(
        "assessment_question_bank_id".into(),
        g.assessment_question_bank_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "position".into(),
        g.position.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    Value::Object(m)
}

pub(super) const QUESTION_DATA_OUTPUT_FIELDS: &[&str] = &[
    "question_name",
    "question_type",
    "question_text",
    "position",
    "points_possible",
    "correct_comments",
    "incorrect_comments",
    "neutral_comments",
    "correct_comments_html",
    "incorrect_comments_html",
    "neutral_comments_html",
    "answers",
    "variables",
    "formulas",
    "answer_tolerance",
    "formula_decimal_places",
    "matches",
    "matching_answer_incorrect_matches",
];

const CENSOR_ATTR_ALLOWLIST: &[&str] = &[
    "id",
    "position",
    "quiz_group_id",
    "quiz_id",
    "assessment_question_id",
    "assessment_question",
    "question_name",
    "question_type",
    "question_text",
    "answers",
    "matches",
    "formulas",
    "variables",
    "answer_tolerance",
    "formula_decimal_places",
];

const CENSOR_QUESTION_TYPE_ANSWERS_ALLOWLIST: &[&str] = &[
    "multiple_choice_question",
    "true_false_question",
    "multiple_answers_question",
    "matching_question",
    "multiple_dropdowns_question",
    "calculated_question",
];

const CENSOR_ANSWER_ATTRS_ALLOWLIST: &[&str] = &["id", "text", "html", "blank_id", "variables"];

pub(super) const QUESTION_HTML_FIELDS: &[&str] = &[
    "question_text",
    "comments_html",
    "correct_comments_html",
    "incorrect_comments_html",
    "neutral_comments_html",
    "text_after_answers",
];

/// `handle_question_html_content(hash, @context, user, location)`: each present
/// question and answer HTML field through `api_user_content`.
pub async fn rewrite_question_html(
    call: &crate::api::Call,
    v: &mut Value,
    course_id: i64,
    location: &str,
) -> Result<(), Fallback> {
    rewrite_question_html_in(call, v, "Course", course_id, location).await
}

/// [`rewrite_question_html`] in a course or account context (a question
/// bank's); media comment links are supported in a course only.
pub async fn rewrite_question_html_in(
    call: &crate::api::Call,
    v: &mut Value,
    ctx_type: &str,
    ctx_id: i64,
    location: &str,
) -> Result<(), Fallback> {
    let c = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx: (ctx_type == "Course").then_some(("courses", ctx_id)),
        location: Some(location),
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        is_public: false,
    };
    let present = |x: &Value| x.as_str().is_some_and(|s| !s.trim().is_empty());
    let Some(obj) = v.as_object_mut() else {
        return Ok(());
    };
    for &field in QUESTION_HTML_FIELDS {
        if let Some(f) = obj.get_mut(field).filter(|f| present(f)) {
            let out = crate::user_content::rewrite(call, f.as_str().unwrap_or_default(), &c).await?;
            *f = Value::String(out);
        }
    }
    if let Some(Value::Array(answers)) = obj.get_mut("answers") {
        for a in answers {
            for af in ["html", "comments_html"] {
                if let Some(f) = a.get_mut(af).filter(|f| present(f)) {
                    let out = crate::user_content::rewrite(call, f.as_str().unwrap_or_default(), &c).await?;
                    *f = Value::String(out);
                }
            }
        }
    }
    Ok(())
}

/// `quiz.ip_filter && !quiz.valid_ip?(ip)`: a filter covering the address
/// (`IPAddr.new(filter).include?`) lets it through, one Ruby can't parse is
/// skipped (`rescue IPAddr::InvalidAddressError`), and a `nil` address
/// (`None`) never passes.
pub(super) fn ip_denied(ip_filter: Option<&str>, ip: Option<std::net::IpAddr>) -> Result<bool, Fallback> {
    let Some(filter) = ip_filter.filter(|s| !s.trim().is_empty()) else {
        return Ok(false);
    };
    let Some(ip) = ip else {
        return Ok(true);
    };
    for f in filter.split(',') {
        if f == f.trim() && crate::remote_ip::ip_filter_includes(f, ip) == Some(true) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `quiz_client_ip` (the web quiz controllers): `request.remote_ip`, or with
/// the site admin `classic_quizzes_client_ip` flag the first `X-Forwarded-For`
/// entry (`None`, which no filter passes, when it is missing or not an address).
pub(super) async fn quiz_client_ip(
    call: &Call,
    headers: &axum::http::HeaderMap,
    remote_ip: Option<std::net::IpAddr>,
) -> Result<Option<std::net::IpAddr>, Fallback> {
    if !site_admin_feature_enabled(call, "classic_quizzes_client_ip").await? {
        return Ok(remote_ip);
    }
    let first = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    Ok(first.and_then(|s| s.parse().ok()))
}

/// `Quizzes::Quiz.shuffleable_question_type?` + `hsh["answers"].shuffle!`.
pub(super) fn shuffle_question_answers(v: &mut Value) {
    let Some(obj) = v.as_object_mut() else {
        return;
    };
    let qtype = obj.get("question_type").and_then(Value::as_str).unwrap_or("");
    if matches!(
        qtype,
        "true_false_question" | "matching_question" | "fill_in_multiple_blanks_question"
    ) {
        return;
    }
    let Some(Value::Array(arr)) = obj.get_mut("answers") else {
        return;
    };
    if arr.len() < 2 {
        return;
    }
    let mut rnd = [0u8; 8];
    for i in (1..arr.len()).rev() {
        let _ = getrandom::fill(&mut rnd);
        let j = (u64::from_le_bytes(rnd) as usize) % (i + 1);
        arr.swap(i, j);
    }
}

/// `Api::V1::QuizQuestion#question_json`'s `includes.include?(:assessment_question)` block.
pub(super) async fn attach_assessment_question_json(
    call: &Call,
    v: &mut Value,
    aq: Option<&qdb::AssessmentQuestionRow>,
    course_id: i64,
    censored: bool,
    plain_html: bool,
) -> Result<(), Fallback> {
    let Some(aq) = aq else {
        if let Some(obj) = v.as_object_mut() {
            obj.insert("assessment_question".into(), Value::Null);
        }
        return Ok(());
    };
    let mut qdata = decode_yaml_json(aq.question_data.as_deref())?.unwrap_or_else(|| json!({}));
    if censored {
        if let Value::Object(m) = qdata {
            qdata = Value::Object(censor_question_map(m));
        }
    }
    if !plain_html {
        let loc = format!("assessment_question_{}", aq.id);
        rewrite_question_html(call, &mut qdata, course_id, &loc).await?;
    }
    let mut m = Map::new();
    m.insert("id".into(), json!(aq.id));
    m.insert("name".into(), fmt_opt_str(aq.name.as_deref()));
    m.insert("question_data".into(), qdata);
    m.insert("context_id".into(), json!(aq.context_id));
    m.insert("context_type".into(), fmt_opt_str(aq.context_type.as_deref()));
    m.insert("workflow_state".into(), fmt_opt_str(aq.workflow_state.as_deref()));
    m.insert("created_at".into(), fmt_time(aq.created_at));
    m.insert("updated_at".into(), fmt_time(aq.updated_at));
    m.insert("assessment_question_bank_id".into(), json!(aq.assessment_question_bank_id));
    m.insert("deleted_at".into(), fmt_time(aq.deleted_at));
    m.insert("migration_id".into(), fmt_opt_str(aq.migration_id.as_deref()));
    m.insert("position".into(), json!(aq.position));
    m.insert("root_account_id".into(), json!(aq.root_account_id));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("assessment_question".into(), Value::Object(m));
    }
    Ok(())
}

/// `Quizzes::Quiz#build_submission_end_at(submission, with_time_limit: false)`.
pub(super) async fn end_at_without_time_limit(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    user_can_grade: bool,
) -> Result<Option<NaiveDateTime>, Fallback> {
    if user_can_grade {
        return Ok(None);
    }
    if let Some(lock) = quiz.lock_at {
        if !sub.manually_unlocked.unwrap_or(false) {
            return Ok(Some(lock));
        }
    }
    let Some(uid) = sub.user_id else {
        return Ok(None);
    };
    Ok(qdb::course_user_active_enrollment_valid_until(pool, course_id, uid).await?)
}

/// Exact `QuizSubmission#needs_grading?(strict:)` including `timer_without_autosubmission`.
pub(super) async fn submission_needs_grading_full(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    now: NaiveDateTime,
    timer_autosubmit_disabled: bool,
    user_can_grade: bool,
    strict: bool,
) -> Result<bool, Fallback> {
    if sub.is_completed() {
        let is_graded = sub
            .submission_data
            .as_deref()
            .is_some_and(|s| s.trim_start().starts_with("---\n-") || s.trim_start().starts_with("--- []"));
        if !is_graded {
            return Ok(true);
        }
    }
    if !sub.is_untaken() {
        return Ok(false);
    }
    let Some(end_at) = sub.end_at else {
        return Ok(false);
    };
    let threshold = if strict {
        now - chrono::TimeDelta::minutes(1)
    } else {
        now
    };
    let check_time = if strict {
        end_at < threshold || end_at < now
    } else {
        end_at < now
    };
    if !check_time {
        return Ok(false);
    }
    if !timer_autosubmit_disabled {
        return Ok(true);
    }
    let fallback_end = end_at_without_time_limit(pool, course_id, quiz, sub, user_can_grade).await?;
    Ok(fallback_end.is_some_and(|e| e < now || (strict && e < threshold)))
}

/// `Quizzes::Quiz#require_lockdown_browser` (and `_for_results`, `_monitor`):
/// the column, and `lockdown_browser_plugin_enabled?`, true only for a plugin
/// registered with the `:lockdown_browser` tag and `settings[:enabled]`. No
/// plugin in this tree registers that tag (`Canvas::Plugin.all_for_tag` finds
/// none; specs stub it in their own process), so every lockdown check Rails
/// makes is false whatever the columns hold.
pub(super) fn requires_lockdown_browser(column: bool) -> bool {
    const LOCKDOWN_BROWSER_PLUGINS_REGISTERED: bool = false;
    column && LOCKDOWN_BROWSER_PLUGINS_REGISTERED
}

/// Port of `Api::V1::QuizQuestion#question_json` including strict student censoring.
/// HTML fields come back raw; callers run [`rewrite_question_html`] unless `plain_html`.
pub fn serialize_question_json(
    q: &QuizQuestionRow,
    override_qdata: Option<&Value>,
    censored: bool,
    include_bank_id: bool,
    bank_id: Option<i64>,
) -> Result<Value, Fallback> {
    let qdata = match override_qdata {
        Some(v) => v.clone(),
        None => decode_yaml_json(q.question_data.as_deref())?.unwrap_or_else(|| json!({})),
    };

    let mut m = Map::new();
    m.insert("id".into(), Value::Number(q.id.into()));
    m.insert(
        "quiz_id".into(),
        q.quiz_id.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    // `api_json(question, ..., only: API_ALLOWED_QUESTION_OUTPUT_FIELDS)`: the `only` order
    m.insert(
        "position".into(),
        q.position.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    m.insert(
        "assessment_question_id".into(),
        q.assessment_question_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "quiz_group_id".into(),
        q.quiz_group_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert("created_at".into(), fmt_time(q.created_at));

    let qobj = qdata.as_object();
    for &field in QUESTION_DATA_OUTPUT_FIELDS {
        let val = qobj.and_then(|o| o.get(field)).cloned().unwrap_or(Value::Null);
        m.insert(field.into(), val);
    }

    if include_bank_id {
        m.insert(
            "assessment_question_bank_id".into(),
            bank_id.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
        );
    }

    if censored {
        Ok(Value::Object(censor_question_map(m)))
    } else {
        Ok(Value::Object(m))
    }
}

/// Strictly censor sensitive question fields (answer weights, comments, correct answers)
/// so students NEVER see answers (`Api::V1::QuizQuestion#censor`).
pub fn censor_question_map(mut m: Map<String, Value>) -> Map<String, Value> {
    m.retain(|k, _| CENSOR_ATTR_ALLOWLIST.contains(&k.as_str()));
    let qtype = m
        .get("question_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !CENSOR_QUESTION_TYPE_ANSWERS_ALLOWLIST.contains(&qtype.as_str()) {
        m.remove("answers");
    } else if let Some(Value::Array(arr)) = m.get_mut("answers") {
        for rec in arr.iter_mut() {
            if let Some(obj) = rec.as_object_mut() {
                obj.retain(|k, _| CENSOR_ANSWER_ATTRS_ALLOWLIST.contains(&k.as_str()));
            }
        }
    }
    m
}

/// Port of `Api::V1::QuizSubmission#quiz_submission_json`.
pub fn serialize_quiz_submission_json(
    origin: &str,
    course_id: i64,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    excused: bool,
    version_number: i64,
    now: NaiveDateTime,
    timer_autosubmit_disabled: bool,
) -> Value {
    let time_spent: Value = match (qs.started_at, qs.finished_at) {
        (Some(st), Some(fin)) => {
            let secs_f = (fin - st).num_microseconds().unwrap_or(0) as f64 / 1_000_000.0
                + f64::from(qs.extra_time.unwrap_or(0));
            Value::Number((secs_f.round() as i64).into())
        }
        _ => Value::Null,
    };

    let allowed = quiz.allowed_attempts.unwrap_or(1);
    let attempts_left = if allowed < 0 {
        -1
    } else {
        (allowed - qs.attempt.unwrap_or(0) + qs.extra_attempts.unwrap_or(0)).max(0)
    };

    let overdue_and_needs = if qs.is_untaken() {
        qs.end_at.is_some_and(|e| e < now) && !timer_autosubmit_disabled
    } else {
        false
    };

    let mut m = Map::new();
    // `Quizzes::QuizSubmissionSerializer` attribute order
    m.insert("id".into(), Value::Number(qs.id.into()));
    m.insert(
        "user_id".into(),
        qs.user_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "submission_id".into(),
        qs.submission_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "quiz_id".into(),
        Value::Number(qs.quiz_id.into()),
    );
    m.insert(
        "quiz_points_possible".into(),
        fmt_opt_f64(qs.quiz_points_possible),
    );
    m.insert(
        "quiz_version".into(),
        qs.quiz_version
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "attempt".into(),
        qs.attempt
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "extra_attempts".into(),
        qs.extra_attempts
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "extra_time".into(),
        qs.extra_time
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "manually_unlocked".into(),
        qs.manually_unlocked
            .map(Value::Bool)
            .unwrap_or(Value::Null),
    );
    m.insert("started_at".into(), fmt_time(qs.started_at));
    m.insert("finished_at".into(), fmt_time(qs.finished_at));
    m.insert("end_at".into(), fmt_time(qs.end_at));
    m.insert("fudge_points".into(), fmt_opt_f64(qs.fudge_points));
    m.insert("kept_score".into(), fmt_opt_f64(qs.kept_score));
    m.insert("score".into(), fmt_opt_f64(qs.score));
    m.insert(
        "score_before_regrade".into(),
        fmt_opt_f64(qs.score_before_regrade),
    );
    m.insert(
        "has_seen_results".into(),
        qs.has_seen_results.map(Value::Bool).unwrap_or(Value::Null),
    );
    m.insert(
        "validation_token".into(),
        fmt_opt_str(qs.validation_token.as_deref()),
    );
    m.insert(
        "workflow_state".into(),
        Value::String(qs.workflow_state.clone()),
    );
    m.insert("time_spent".into(), time_spent);
    m.insert("attempts_left".into(), Value::Number(attempts_left.into()));
    m.insert(
        "overdue_and_needs_submission".into(),
        Value::Bool(overdue_and_needs),
    );
    m.insert(
        "excused?".into(),
        if qs.submission_id.is_some() {
            Value::Bool(excused)
        } else {
            Value::Null
        },
    );
    m.insert(
        "html_url".into(),
        Value::String(format!(
            "{origin}/courses/{course_id}/quizzes/{}/submissions/{}",
            quiz.id, qs.id
        )),
    );
    if qs.is_completed() || overdue_and_needs {
        m.insert(
            "result_url".into(),
            Value::String(format!(
                "{origin}/courses/{course_id}/quizzes/{}/history?quiz_submission_id={}&version={version_number}",
                quiz.id, qs.id
            )),
        );
    }
    Value::Object(m)
}

/// Group overrides by `quiz_id` or `assignment_id` for batch serialization.
pub fn group_overrides_by_quiz(
    quizzes: &[QuizRow],
    overrides: &[QuizOverrideRow],
) -> HashMap<i64, Vec<usize>> {
    let mut asg_to_quiz: HashMap<i64, i64> = HashMap::new();
    let mut quiz_ids: HashSet<i64> = HashSet::new();
    for q in quizzes {
        quiz_ids.insert(q.id);
        if let Some(aid) = q.assignment_id {
            asg_to_quiz.insert(aid, q.id);
        }
    }
    let mut map: HashMap<i64, Vec<usize>> = HashMap::new();
    for (idx, o) in overrides.iter().enumerate() {
        let mut target_qid = None;
        if let Some(qid) = o.quiz_id {
            if quiz_ids.contains(&qid) {
                target_qid = Some(qid);
            }
        }
        if target_qid.is_none() {
            if let Some(aid) = o.assignment_id {
                if let Some(&qid) = asg_to_quiz.get(&aid) {
                    target_qid = Some(qid);
                }
            }
        }
        if let Some(qid) = target_qid {
            map.entry(qid).or_default().push(idx);
        }
    }
    map
}

// ============================================================================
// Historical `Quizzes::QuizSubmission` attempt reconstruction (`versions` YAML)
// ============================================================================

fn yaml_opt_i32(v: Option<&YamlValue>) -> Option<i32> {
    match v? {
        YamlValue::Int(i) => i32::try_from(*i).ok(),
        YamlValue::Str(s) => s.trim().parse::<i32>().ok(),
        _ => None,
    }
}

fn yaml_opt_i64(v: Option<&YamlValue>) -> Option<i64> {
    match v? {
        YamlValue::Int(i) => Some(*i),
        YamlValue::Str(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn yaml_opt_f64(v: Option<&YamlValue>) -> Option<f64> {
    match v? {
        YamlValue::Float(f) => Some(*f),
        YamlValue::Int(i) => Some(*i as f64),
        YamlValue::BigDecimal(s) => yaml::parse_bigdecimal(s).ok(),
        YamlValue::Str(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn yaml_opt_bool(v: Option<&YamlValue>) -> Option<bool> {
    match v? {
        YamlValue::Bool(b) => Some(*b),
        _ => None,
    }
}

fn yaml_opt_str(v: Option<&YamlValue>) -> Option<String> {
    match v? {
        YamlValue::Str(s) | YamlValue::Symbol(s) => Some(s.clone()),
        _ => None,
    }
}

fn yaml_opt_dt(v: Option<&YamlValue>) -> Option<NaiveDateTime> {
    match v? {
        // (to UTC, keeping the fraction: `created_at > started_at` compares microseconds)
        YamlValue::Time(t) | YamlValue::DateTime(t) => chrono::NaiveDate::from_ymd_opt(
            t.year,
            t.month as u32,
            t.day as u32,
        )
        .and_then(|d| d.and_hms_nano_opt(t.hour as u32, t.min as u32, t.sec as u32, t.nsec))
        .map(|dt| if t.utc { dt } else { dt - chrono::TimeDelta::seconds(i64::from(t.utc_offset)) }),
        // a `TimeWithZone` dumps its UTC time as `utc`
        YamlValue::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => ivars
            .iter()
            .find(|(k, _)| matches!(k, YamlValue::Str(s) if s == "utc"))
            .and_then(|(_, t)| yaml_opt_dt(Some(t))),
        YamlValue::Str(s) => parse_iso8601_utc(s),
        _ => None,
    }
}

fn yaml_opt_encoded(v: Option<&YamlValue>) -> Option<String> {
    match v? {
        YamlValue::Nil => None,
        YamlValue::Str(s) => Some(s.clone()),
        other => Some(yaml::encode(other)),
    }
}

/// Quiz#changed_significantly_since? ignores wording changes and rounding
/// noise. IDs must still match in order, including any question groups.
pub(super) async fn quiz_changed_since(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    number: i32,
) -> Result<bool, Fallback> {
    let raw = qdb::quiz_version_yaml(pool, quiz.id, number).await?.ok_or_else(|| {
        Fallback::raised("NoMethodError", "undefined method 'model' for nil".into())
    })?;
    let old = crate::api::raised::yaml(&raw)?;
    let points = yaml_opt_f64(old.get("points_possible"));
    if points.is_some() != quiz.points_possible.is_some()
        || (points.unwrap_or_default() - quiz.points_possible.unwrap_or_default()).abs() > 0.0001
    {
        return Ok(true);
    }
    let before = decode_yaml_json(yaml_opt_encoded(old.get("quiz_data")).as_deref())?;
    let after = decode_yaml_json(quiz.quiz_data.as_deref())?;
    let ids = |data: Option<Value>| {
        data.as_ref().and_then(Value::as_array).into_iter().flatten()
            .map(|q| q.get("id").cloned().unwrap_or(Value::Null)).collect::<Vec<_>>()
    };
    Ok(ids(before) != ids(after))
}

/// Parse a `versions.yaml` snapshot of a `Quizzes::QuizSubmission` into a `QuizSubmissionRow`.
fn parse_version_quiz_submission(
    base: &QuizSubmissionRow,
    raw_yaml: &str,
) -> Option<QuizSubmissionRow> {
    let y = yaml::decode(raw_yaml).ok()?;
    let mut qs = base.clone();
    qs.attempt = yaml_opt_i32(y.get("attempt")).or(qs.attempt);
    qs.quiz_version = yaml_opt_i32(y.get("quiz_version")).or(qs.quiz_version);
    qs.user_id = yaml_opt_i64(y.get("user_id")).or(qs.user_id);
    qs.submission_id = yaml_opt_i64(y.get("submission_id")).or(qs.submission_id);
    qs.score = yaml_opt_f64(y.get("score"));
    qs.kept_score = yaml_opt_f64(y.get("kept_score"));
    qs.fudge_points = yaml_opt_f64(y.get("fudge_points"));
    qs.quiz_points_possible = yaml_opt_f64(y.get("quiz_points_possible")).or(qs.quiz_points_possible);
    qs.score_before_regrade = yaml_opt_f64(y.get("score_before_regrade"));
    qs.started_at = yaml_opt_dt(y.get("started_at"));
    qs.end_at = yaml_opt_dt(y.get("end_at"));
    qs.finished_at = yaml_opt_dt(y.get("finished_at"));
    if let Some(ws) = yaml_opt_str(y.get("workflow_state")) {
        qs.workflow_state = ws;
    }
    qs.extra_attempts = yaml_opt_i32(y.get("extra_attempts")).or(qs.extra_attempts);
    qs.extra_time = yaml_opt_i32(y.get("extra_time")).or(qs.extra_time);
    qs.manually_unlocked = yaml_opt_bool(y.get("manually_unlocked"));
    qs.manually_scored = yaml_opt_bool(y.get("manually_scored"));
    qs.has_seen_results = yaml_opt_bool(y.get("has_seen_results"));
    qs.was_preview = yaml_opt_bool(y.get("was_preview"));
    if let Some(tok) = yaml_opt_str(y.get("validation_token")) {
        qs.validation_token = Some(tok);
    }
    if y.get("quiz_data").is_some() {
        qs.quiz_data = yaml_opt_encoded(y.get("quiz_data"));
    }
    if y.get("submission_data").is_some() {
        qs.submission_data = yaml_opt_encoded(y.get("submission_data"));
    }
    if let Some(ca) = yaml_opt_dt(y.get("created_at")) {
        qs.created_at = ca;
    }
    if let Some(ua) = yaml_opt_dt(y.get("updated_at")) {
        qs.updated_at = ua;
    }
    Some(qs)
}

/// Port of `Quizzes::QuizSubmissionHistory#version_models` (`submitted_attempts`).
/// Returns `(version_number, QuizSubmissionRow)` for the latest version of each attempt,
/// ordered by attempt ascending.
pub async fn load_submitted_attempts(
    pool: &canvas_db::PgPool,
    current: &QuizSubmissionRow,
) -> Result<Vec<(i64, QuizSubmissionRow)>, Fallback> {
    let rows = qdb::list_quiz_submission_versions(pool, current.id).await?;
    let mut by_attempt: std::collections::BTreeMap<i32, (i64, QuizSubmissionRow)> =
        std::collections::BTreeMap::new();
    for (num, raw_yaml_opt) in rows {
        let Some(raw_yaml) = raw_yaml_opt.as_deref() else {
            continue;
        };
        let Some(model) = parse_version_quiz_submission(current, raw_yaml) else {
            continue;
        };
        let Some(att) = model.attempt else {
            continue;
        };
        let chosen = if current.attempt == Some(att) {
            current.clone()
        } else {
            model
        };
        by_attempt.insert(att, (i64::from(num), chosen));
    }
    Ok(by_attempt.into_values().collect())
}

/// Port of `Quizzes::QuizSubmission#model_for_attempt(attempt)`.
/// Returns `Ok(Some((version_number, row)))` if found, `Ok(None)` if no such attempt exists.
pub async fn load_quiz_submission_for_attempt(
    pool: &canvas_db::PgPool,
    current: &QuizSubmissionRow,
    attempt: i32,
) -> Result<Option<(i64, QuizSubmissionRow)>, Fallback> {
    if current.attempt == Some(attempt) {
        let ver = qdb::version_number(pool, "Quizzes::QuizSubmission", current.id).await?;
        return Ok(Some((ver, current.clone())));
    }
    let attempts = load_submitted_attempts(pool, current).await?;
    Ok(attempts
        .into_iter()
        .find(|(_, qs)| qs.attempt == Some(attempt)))
}

/// `session[:quiz_access_code][quiz.id]` (an Integer-keyed Hash in the Rails session).
pub fn session_access_code(
    sess: &crate::routes::auth::session_cookie::SessionHash,
    quiz_id: i64,
) -> Option<String> {
    use crate::routes::auth::session_cookie::SessionVal;
    let Some(SessionVal::Hash(entries, _)) = sess.get("quiz_access_code") else {
        return None;
    };
    entries
        .iter()
        .find(|(k, _)| k.as_i64() == Some(quiz_id))
        .and_then(|(_, v)| v.as_str())
}

/// `QuizEligibility#store_session_access_code`.
pub fn store_session_access_code(
    sess: &mut crate::routes::auth::session_cookie::SessionHash,
    quiz_id: i64,
    code: &str,
) {
    use crate::routes::auth::session_cookie::SessionVal;
    let mut entries = match sess.get("quiz_access_code") {
        Some(SessionVal::Hash(e, _)) => e.clone(),
        _ => Vec::new(),
    };
    entries.retain(|(k, _)| k.as_i64() != Some(quiz_id));
    entries.push((SessionVal::Int(quiz_id), SessionVal::str_utf8(code)));
    sess.set("quiz_access_code", SessionVal::Hash(entries, None));
}

/// `QuizSubmissionsController#delete_session_access_key!`.
pub fn delete_session_access_code(
    sess: &mut crate::routes::auth::session_cookie::SessionHash,
    quiz_id: i64,
) {
    use crate::routes::auth::session_cookie::SessionVal;
    if let Some(SessionVal::Hash(e, d)) = sess.get("quiz_access_code") {
        let mut e = e.clone();
        let d = d.clone();
        e.retain(|(k, _)| k.as_i64() != Some(quiz_id));
        sess.set("quiz_access_code", SessionVal::Hash(e, d));
    }
}

/// `temporary_user_code(generate: false)`: `session[:temporary_user_code]`.
pub fn temporary_user_code(sess: &crate::routes::auth::session_cookie::SessionHash) -> Option<String> {
    sess.get_str("temporary_user_code").filter(|s| !s.is_empty())
}

/// `temporary_user_code`: `session[:temporary_user_code] ||= "tmp_#{sha256}"`.
pub fn ensure_temporary_user_code(
    sess: &mut crate::routes::auth::session_cookie::SessionHash,
) -> (String, bool) {
    if let Some(c) = temporary_user_code(sess) {
        return (c, false);
    }
    let mut buf = [0u8; 32];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read as _;
        let _ = f.read_exact(&mut buf);
    }
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    let code = format!("tmp_{hex}");
    sess.set_str("temporary_user_code", &code);
    (code, true)
}

/// `set_master_course_js_env_data(@quiz, @context)`: `ENV.MASTER_COURSE_DATA`,
/// or `None` when Rails sets nothing (not a blueprint course, or no `read_as_admin`).
pub async fn quiz_master_course_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    can_read_as_admin: bool,
) -> Result<Option<Value>, Fallback> {
    use canvas_db::page_env_store::{self as pedb, BlueprintStatus};
    use crate::routes::discussions::edit_page::{default_restrictions_for_type, parse_mc_restrictions};
    if !can_read_as_admin {
        return Ok(None);
    }
    let status = pedb::course_blueprint_status(pool, course_id).await?;
    let mut m = Map::new();
    match status {
        BlueprintStatus::None => return Ok(None),
        BlueprintStatus::Master => {
            let Some(tpl) = canvas_db::discussions_store::find_full_master_template(pool, course_id).await?
            else {
                return Ok(None);
            };
            let raw = canvas_db::discussions_store::master_content_tag_restrictions_by_content(
                pool,
                tpl.id,
                "Quizzes::Quiz",
                &[quiz.id],
            )
            .await?
            .into_iter()
            .next()
            .and_then(|(_, r)| r);
            let restrictions = parse_mc_restrictions(raw.as_deref());
            let is_restricted = restrictions.values().any(|v| v.as_bool() == Some(true));
            m.insert("is_master_course_master_content".into(), json!(true));
            m.insert("restricted_by_master_course".into(), json!(is_restricted));
            if is_restricted {
                m.insert("master_course_restrictions".into(), Value::Object(restrictions));
            }
            m.insert(
                "default_restrictions".into(),
                Value::Object(default_restrictions_for_type(&tpl, "Quizzes::Quiz")),
            );
        }
        BlueprintStatus::Child => {
            if let Some(mid) = quiz.migration_id.as_deref().filter(|m| m.starts_with("mastercourse_")) {
                let raw = canvas_db::assignments_store::master_course_restrictions_by_migration_id(pool, mid)
                    .await?;
                let restrictions = parse_mc_restrictions(raw.as_deref());
                let on = |k: &str| restrictions.get(k).and_then(Value::as_bool) == Some(true);
                let is_restricted = !restrictions.is_empty()
                    && (on("all")
                        || ["content", "settings", "due_dates", "availability_dates", "points", "state"]
                            .iter()
                            .any(|k| on(k)));
                m.insert("is_master_course_child_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(is_restricted));
                if is_restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(restrictions));
                }
            }
        }
    }
    Ok(Some(Value::Object(m)))
}

/// Psych's object identity for `generate_quiz_data`'s one `published_at`
/// time shared by every root entry: the first repeated
/// `published_at: !ruby/object:ActiveSupport::TimeWithZone` block becomes
/// `&1` and the identical ones after it `*1`. A time used once stays plain.
pub fn psych_anchor_published_at(yaml: &str) -> String {
    const HEAD: &str = "published_at: !ruby/object:ActiveSupport::TimeWithZone";
    let lines: Vec<&str> = yaml.split('\n').collect();
    // (line index, block line count, block text)
    let mut blocks: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if l.trim_start() == HEAD {
            let indent = l.len() - l.trim_start().len();
            let mut j = i + 1;
            while j < lines.len() && !lines[j].is_empty() && lines[j].len() - lines[j].trim_start().len() > indent {
                j += 1;
            }
            blocks.push((i, j - i, lines[i..j].join("\n")));
            i = j;
        } else {
            i += 1;
        }
    }
    let Some(first) = blocks.first() else { return yaml.to_string() };
    if blocks.len() < 2 || blocks.iter().any(|b| b.2 != first.2) {
        return yaml.to_string();
    }
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    let mut seen = false;
    while i < lines.len() {
        if let Some(b) = blocks.iter().find(|b| b.0 == i) {
            let l = lines[i];
            let prefix = &l[..l.len() - l.trim_start().len()];
            if seen {
                out.push(format!("{prefix}published_at: *1"));
                i += b.1;
                continue;
            }
            seen = true;
            out.push(format!("{prefix}published_at: &1 !ruby/object:ActiveSupport::TimeWithZone"));
            i += 1;
            continue;
        }
        out.push(lines[i].to_string());
        i += 1;
    }
    out.join("\n")
}

/// `Time.zone.now` (a UTC zone) as Psych dumps an `ActiveSupport::TimeWithZone`.
pub fn time_with_zone_utc(dt: NaiveDateTime) -> YamlValue {
    time_with_zone_in(&crate::routes::calendar::tz::CalTz::utc(), dt)
}

pub fn time_with_zone_in(zone: &crate::routes::calendar::tz::CalTz, dt: NaiveDateTime) -> YamlValue {
    let utc_t = super::take_page::take_yaml_time(dt);
    let local_t = super::take_page::take_yaml_time(zone.utc_to_local(dt));
    YamlValue::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![
            (YamlValue::Str("utc".into()), utc_t),
            (
                YamlValue::Str("zone".into()),
                YamlValue::Object {
                    class: "ActiveSupport::TimeZone".into(),
                    ivars: vec![(YamlValue::Str("name".into()), YamlValue::Str(zone.iana.clone()))],
                },
            ),
            (YamlValue::Str("time".into()), local_t),
        ],
    }
}

/// `Quizzes::Quiz#destroy`'s `ContentTag.delete_for(self)`, checked before
/// any write: both sides of the quiz's tags, each destroyed like
/// `ContentTag#destroy` (`destroy_tag_db`).
pub(super) struct QuizTagsDestroy {
    course: canvas_db::modules_rows::CourseRow,
    tags: Vec<canvas_db::modules_rows::ContentTagRow>,
}

impl QuizTagsDestroy {
    pub(super) async fn plan(call: &Call, course_id: i64, quiz_id: i64) -> Result<QuizTagsDestroy, Fallback> {
        Self::plan_for(call, course_id, "Quizzes::Quiz", quiz_id).await
    }

    async fn plan_for(call: &Call, course_id: i64, kind: &str, id: i64) -> Result<Self, Fallback> {
        use canvas_db::modules_rows as mdb;
        let pool = call.ctx.app.db.default_pool();
        let ids = qdb::quiz_delete_for_tags(pool, kind, id).await?;
        let course = mdb::find_course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let rows = mdb::content_tags_by_ids(pool, &ids).await?;
        let tags: Vec<_> = ids.iter().filter_map(|id| rows.iter().find(|t| t.id == *id).cloned()).collect();
        if !ids.is_empty() {
            if crate::routes::modules::deletes_need_rails(pool, &course, &ids).await? {
                return Err(Fallback("content_tag destroy paced assignment overrides"));
            }
            let cm_ids: Vec<i64> = tags.iter().filter_map(|t| t.context_module_id).collect();
            let mods = mdb::context_modules_by_ids(pool, &cm_ids).await?;
            for t in tags.iter().filter(|t| t.context_module_id.is_some()) {
                let cm = t.context_module_id.and_then(|id| mods.iter().find(|m| m.id == id)).ok_or(Fallback::NOT_FOUND)?;
                mdb::parse_completion_requirements(cm.completion_requirements.as_deref())
                    .map_err(crate::api::raised::stored_yaml)?;
            }
        }
        Ok(QuizTagsDestroy { course, tags })
    }

    pub(super) async fn run(&self, call: &Call, now: NaiveDateTime) -> Result<(), Fallback> {
        let me = call.ctx.login.as_ref().map(|l| l.user.id);
        for (i, tag) in self.tags.iter().enumerate() {
            let Some(cm_id) = tag.context_module_id else {
                if tag.workflow_state != "deleted" {
                    let pool = call.ctx.app.db.default_pool();
                    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
                    canvas_db::modules_rows::soft_delete_content_tag(&mut conn, tag.id, now)
                        .await.map_err(Fallback::after_write)?;
                    drop(conn);
                    if tag.tag_type.as_deref() == Some("learning_outcome") && tag.context_type == "Course" {
                        canvas_db::assignments_store::touch_course(pool, tag.context_id, now)
                            .await.map_err(Fallback::after_write)?;
                    }
                }
                continue;
            };
            crate::routes::modules::destroy_tag_db(call, &self.course, cm_id, tag, me, now)
                .await
                .map_err(|f| if i == 0 { f } else { Fallback::after_write(f) })?;
        }
        Ok(())
    }
}

pub(super) struct AssignmentDestroy {
    id: i64,
    group: Option<i64>,
    tags: QuizTagsDestroy,
    rubric: Option<crate::routes::outcomes_rubrics::rubrics_writes::AssociationDestroy>,
}

/// Assignment#destroy calls the rubric and module callbacks after the quiz
/// has been saved. Check their prerequisites before deleting either record.
pub(super) async fn plan_assignment_destroy(
    call: &Call, course: i64, quiz_id: i64, assignment: Option<(i64, Option<i64>)>,
) -> Result<Option<AssignmentDestroy>, Fallback> {
    use canvas_db::outcomes_rubrics_writes as writes;
    use crate::routes::outcomes_rubrics::rubrics_writes::AssociationDestroy;
    let Some((id, group)) = assignment else {return Ok(None)};
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::assignments_store::assignment_has_other_links(pool, id, quiz_id, false).await? {
        return Err(Fallback("quiz assignment owns other submission types"));
    }
    let tags = QuizTagsDestroy::plan_for(call,course,"Assignment",id).await?;
    let mut rubric = None;
    if let Some(link) = canvas_db::rubric_assessments_extra::assignment_grading_rubric_association(pool,id)
        .await?.filter(|r| r.workflow_state == "active") {
        let assoc = writes::find_rubric_association_in_context(pool,&link.context_type,link.context_id,link.id)
            .await?.ok_or(Fallback::NOT_FOUND)?;
        let row = writes::find_rubric_full(pool,assoc.rubric_id).await?.ok_or(Fallback::NOT_FOUND)?;
        rubric = Some(AssociationDestroy::prepare(pool,&assoc,&row).await?);
    }
    canvas_db::assignment_versions::load_attrs(pool, id).await?;
    Ok(Some(AssignmentDestroy { id, group, tags, rubric }))
}

/// `Quizzes::Quiz#destroy`'s `assignment.destroy`, after the quiz's save.
/// Its score recompute runs outside the request's other saves, so the
/// inline statistics see the recomputed scores.
pub(super) async fn destroy_quiz_assignment(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    plan: AssignmentDestroy,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignments_store as adb;
    let pool = call.ctx.app.db.default_pool();
    let AssignmentDestroy { id: aid, group: group_id, tags, rubric } = plan;
    tags.run(call,now).await.map_err(Fallback::after_write)?;
    if let Some(rubric) = rubric {
        rubric.apply(call,root_account_id).await.map_err(Fallback::after_write)?;
    }
    adb::destroy_assignment_conditional_release(pool, aid, now).await.map_err(Fallback::after_write)?;
    adb::destroy_assignment_extra_cascades(pool, aid, now).await.map_err(Fallback::after_write)?;
    crate::routes::assignments::api_crud::destroy_assignment_saves(
        call,
        course_id,
        root_account_id,
        aid,
        group_id,
        super::index_page::QUIZ_ASSIGNMENT_VERSION_LEAD,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    if call.ctx.app.test_mode && adb::course_has_student_enrollments(pool, course_id).await.map_err(Fallback::after_write)? {
        canvas_db::score_statistics::update(pool, course_id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}


/// Quiz#check_if_submissions_need_review compares the published quiz with
/// each distinct completed attempt version, once per version.
pub(super) async fn review_after_publish(
    pool: &canvas_db::PgPool, course_id: i64, quiz_id: i64, now: NaiveDateTime,
) -> Result<(), Fallback> {
    let Some(quiz) = qdb::find_course_quiz(pool, course_id, quiz_id).await? else { return Ok(()) };
    if quiz.is_survey() { return Ok(()); }
    let current = qdb::version_number(pool, "Quizzes::Quiz", quiz_id).await?;
    let mut changed = Vec::new();
    for version in qdb::completed_attempt_versions(pool, quiz_id, current).await? {
        if quiz_changed_since(pool, &quiz, version).await? { changed.push(version); }
    }
    if !changed.is_empty() {
        qdb::mark_quiz_attempts_pending_review(pool, quiz_id, &changed, now).await?;
    }
    Ok(())
}

/// Quiz#build_assignment and the ungraded branch of Quiz#update_assignment.
/// The controllers have already validated the incoming quiz and snapshotted
/// its old assignment id. A new assignment must exist before saving the quiz,
/// but its students' submissions must see the final quiz dates and points.
pub(super) enum AssignmentChange {
    Unchanged,
    Add(i64, crate::routes::assignments::NewAssignmentSave, bool),
    Remove(i64),
}

impl AssignmentChange {
    pub(super) async fn prepare(
        call: &Call, course: &Course, quiz: &mut QuizRow, graded: bool, now: NaiveDateTime,
    ) -> Result<Self, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        if graded == quiz.assignment_id.is_some() || quiz.is_deleted() {
            return Ok(Self::Unchanged);
        }
        if let Some(id) = quiz.assignment_id {
            quiz.assignment_id = None;
            quiz.last_assignment_id = Some(id);
            return Ok(Self::Remove(id));
        }
        let save = crate::routes::assignments::NewAssignmentSave::plan(
            call, course.id, "quiz assignment creation with late policy",
        ).await?;
        let group = match quiz.assignment_group_id {
            Some(id) => id,
            None => qdb::ensure_default_assignment_group_id(pool, course.id, course.root_account_id).await?,
        };
        let id = qdb::insert_quiz_linked_assignment(
            pool, course.id, course.root_account_id, group,
            quiz.title.as_deref().unwrap_or_default(), None, quiz.due_at, None, None, None,
            if quiz.is_published() { "published" } else { "unpublished" },
            quiz.only_visible_to_overrides, None, now,
        ).await?;
        quiz.assignment_id = Some(id);
        quiz.assignment_group_id = Some(group);
        Ok(Self::Add(id, save, quiz.is_published()))
    }

    pub(super) async fn refresh_students(&self, call: &Call, course: &Course, now: NaiveDateTime) -> Result<(), Fallback> {
        let Self::Add(id, save, published) = self else { return Ok(()); };
        save.after_create_with_state(
            &call.ctx.app, course.id, course.root_account_id, *id,
            call.ctx.login.as_ref().map(|l| l.user.id), "rust:quizzes#update", now, *published,
        ).await
    }

    pub(super) fn version_order(&self) -> &'static [&'static str] {
        match self {
            Self::Unchanged => &[],
            Self::Add(..) => &[
                "context_id", "points_possible", "quiz_type", "title", "workflow_state", "ip_filter",
                "time_limit", "hide_results", "show_correct_answers_at", "hide_correct_answers_at",
                "context_type", "description", "assignment_id", "cant_go_back",
                "show_correct_answers_last_attempt", "require_lockdown_browser_for_results",
                "assignment_group_id", "question_count", "due_at", "lock_at", "unlock_at",
            ],
            Self::Remove(_) => &[
                "context_id", "only_visible_to_overrides", "due_at", "points_possible", "quiz_type",
                "title", "workflow_state", "ip_filter", "time_limit", "hide_results",
                "show_correct_answers_at", "hide_correct_answers_at", "context_type", "description",
                "cant_go_back", "show_correct_answers_last_attempt", "assignment_id", "last_assignment_id",
                "require_lockdown_browser_for_results", "question_count", "lock_at", "unlock_at",
            ],
        }
    }

    // Quiz#update_assignment saves existing attempts before versioning the
    // quiz and relinking its overrides. Both the version IDs and dates depend
    // on that order.
    pub(super) async fn update_assignment(
        &self, call: &Call, course: &Course, quiz_id: i64, title: Option<&str>, now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        use crate::routes::assignments::{self, RecomputeFrom, recompute_student_scores};
        let pool = call.ctx.app.db.default_pool();
        canvas_db::assignments_store::touch_course(pool, course.id, now).await?;
        if let Some(title) = title {
            let modules = canvas_db::modules_rows::sync_content_tags_title(pool, "Quizzes::Quiz", quiz_id, title, now).await?;
            canvas_db::modules_rows::touch_context_modules(pool, &modules, now).await?;
        }
        match *self {
            Self::Unchanged => Ok(()),
            Self::Add(id, ..) => {
                update_linked_submissions(call, course, quiz_id, id, false, now).await?;
                if qdb::find_course_quiz(pool, course.id, quiz_id).await?.is_some_and(|q| q.points_possible.is_some()) {
                    assignments::sync_new_quiz_points(call, course.id, id, now).await?;
                }
                Ok(())
            },
            Self::Remove(id) => {
                let pool = call.ctx.app.db.default_pool();
                if qdb::assignment_is_online_quiz(pool, id).await? {
                    qdb::soft_delete_assignment(pool, id, now).await?;
                }
                recompute_student_scores(call.ctx.app.test_mode, pool, course.id, RecomputeFrom::AfterSave, now).await?;
                update_linked_submissions(call, course, quiz_id, id, true, now).await?;
                canvas_db::assignments_store::destroy_assignment_content_tags(pool, id, now).await?;
                Ok(())
            }
        }
    }

    pub(super) async fn finish(
        &self, call: &Call, course: &Course, quiz_id: i64, now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        let assignment = match self {
            Self::Unchanged => return Ok(()),
            Self::Add(id, ..) => Some(*id),
            Self::Remove(_) => None,
        };
        finish_assignment_link(call.ctx.app.db.default_pool(), course.id, quiz_id, assignment, now).await
    }
}

/// The two Quiz#after_save callbacks that follow a change to assignment_id.
/// Run after the quiz has a version, so overrides reference that version.
pub(crate) async fn finish_assignment_link(
    pool: &canvas_db::PgPool, course_id: i64, quiz_id: i64, assignment: Option<i64>, now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignment_versions as av;
    use crate::routes::{assignments, modules};
    let tags = qdb::quiz_module_tags(pool, quiz_id, None).await?;
    if !tags.is_empty() {
        let course = canvas_db::modules_rows::find_course(pool, course_id).await?.ok_or(Fallback::AFTER_WRITE)?;
        let saved = tags.into_iter().map(|(id, _)| modules::SavedTag {
            id, deleted: false, position_changed: false,
        }).collect::<Vec<_>>();
        modules::after_tag_saves(pool, &course, &saved, now).await?;
    }
    let ids = qdb::linked_override_ids(pool, quiz_id, assignment).await?;
    if ids.is_empty() {
        return Ok(());
    }
    let mut before = Vec::with_capacity(ids.len());
    for id in ids {
        before.push(av::load_override_attrs(pool, id).await.map_err(Fallback::after_write)?);
    }
    let quiz_version = av::max_version_number(pool, "Quizzes::Quiz", quiz_id).await?;
    let assignment_version = match assignment {
        Some(id) => Some(av::max_version_number(pool, "Assignment", id).await?),
        None => None,
    };
    qdb::link_quiz_overrides(pool, quiz_id, assignment, quiz_version, assignment_version, now).await?;
    let zone = crate::routes::calendar::tz::CalTz::utc();
    let lead = &["quiz_id", "assignment_version", "assignment_id", "quiz_version", "workflow_state"];
    for old in before {
        assignments::version_override(pool, old.id, Some((&old, lead)), &zone, &[], now).await?;
    }
    if let Some(id) = assignment {
        canvas_db::assignments_store::touch_assignment(pool, id, now).await?;
    }
    Ok(())
}

async fn update_linked_submissions(
    call: &Call, course: &Course, quiz_id: i64, assignment_id: i64, remove: bool, now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions};
    let pool = call.ctx.app.db.default_pool();
    if !call.ctx.app.test_mode {
        let mut opts = RubyOptions::default();
        let method = if remove {
            opts.priority = canvas_jobs::queue::priority::HIGH;
            "destroy_related_submissions"
        } else {
            "update_existing_submissions"
        };
        let job = PerformableMethod::on_record("Quizzes::Quiz", quiz_id, method);
        let mut conn = pool.acquire().await?;
        canvas_jobs::ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, now)
            .await.map_err(Fallback::after_write)?;
    } else if remove {
        use canvas_db::submissions_rows as sdb;
        let manual = canvas_db::assignments_store::assignment_post_manually(pool, course.id, assignment_id).await?;
        let affected = qdb::destroy_related_submissions(pool, quiz_id, assignment_id, now).await?;
        for (id, user, posted, destroyed) in affected {
            if !destroyed {
                sdb::refresh_submission_comments_count(pool, id).await?;
            }
            let unread = !destroyed && sdb::submission_has_unread_comments(pool, id, user).await?;
            sdb::participate_submission(
                pool, id, course.id, user, course.root_account_id, "comment",
                if unread { "unread" } else { "read" }, !manual || posted, now,
            ).await?;
        }
    } else {
        let quiz = qdb::find_course_quiz(pool, course.id, quiz_id).await?.ok_or(Fallback::AFTER_WRITE)?;
        for row in qdb::submissions_to_relink(pool, quiz_id).await? {
            let Some(user) = row.user_id else { continue };
            let new_link = row.submission_id.is_none().then_some(row.id);
            if matches!(row.workflow_state.as_str(), "complete" | "pending_review") {
                super::submit::save_assignment_grade(&call.ctx, course, &quiz, row, false, now).await?;
            } else if row.submission_id.is_none() {
                let sub = canvas_db::submissions_grading::find_or_create_submission_full(
                    pool, course.id, assignment_id, user, course.root_account_id, now,
                ).await?;
                qdb::set_quiz_submission_submission_id(pool, row.id, sub.id).await?;
            }
            if let Some(id) = new_link {
                qdb::touch_linked_quiz_submission(pool, id, now).await?;
            }
        }
    }
    Ok(())
}
