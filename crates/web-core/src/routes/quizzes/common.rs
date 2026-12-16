//! The part of `routes::quizzes::common` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes/common.rs.

use crate::time_parse::WideTime;
use std::collections::{HashMap, HashSet};
use canvas_core::yaml::{self, Value as YamlValue};
use canvas_db::quizzes_store as qdb;
use canvas_db::quizzes_store::{GradingPeriodRow, QuizAssignmentMeta, QuizOverrideRow, QuizRow, QuizSubmissionRow};
use canvas_db::serializer_rows::Course;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::locked_for::{LockInfo, insert_lock_fields};
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Number, Value, json};

use super::super::courses::Perm;
use crate::api::{Call, Fallback};

pub fn fmt_time(dt: Option<impl Into<WideTime>>) -> Value {
    match dt {
        Some(t) => Value::String(t.into().utc_iso()),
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

pub async fn flag_enabled(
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
pub async fn module_override_visible(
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

pub fn trunc_seconds(dt: NaiveDateTime) -> NaiveDateTime {
    dt.with_second(0).and_then(|d| d.with_nanosecond(0)).unwrap_or(dt)
}

pub fn grading_period_is_closed(gp: &GradingPeriodRow, now: NaiveDateTime) -> bool {
    let close = gp.close_date.unwrap_or(gp.end_date);
    now > close
}

pub fn grading_period_in_date_range(gp: &GradingPeriodRow, date: impl Into<WideTime>) -> bool {
    let date = date.into();
    let d = date.with_clock(trunc_seconds(date.representative));
    WideTime::from(trunc_seconds(gp.start_date)) < d && d <= trunc_seconds(gp.end_date).into()
}

/// Exact port of `GradingPeriodHelper.date_in_closed_grading_period?(date, periods)`.
pub fn date_in_closed_grading_period(
    date: Option<impl Into<WideTime>>,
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
        Some(d) => {
            let d = d.into();
            periods.iter().any(|p| grading_period_in_date_range(p, d) && grading_period_is_closed(p, now))
        }
    }
}

/// `Quizzes::Quiz#due_for_any_student_in_closed_grading_period?`.
pub async fn due_for_any_student_in_closed_grading_period(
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
                        if end_at < threshold.into() {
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
    pub due_at: Option<WideTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<WideTime>,
    pub only_visible_to_overrides: bool,
}

#[derive(Clone, Debug)]
pub struct ResolvedDate {
    pub id: Option<i64>,
    pub due_at: Option<WideTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<WideTime>,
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
pub async fn load_date_groups(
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
            due_at: o.due_at.map(Into::into),
            unlock_at: o.unlock_at,
            lock_at: o.lock_at.map(Into::into),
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
        } else if !in_paced_course && eff_lock.is_some_and(|l| l <= now.into()) {
            Some(LockInfo {
                asset_string: format!("quizzes:quiz_{}", quiz.id),
                unlock_at: None,
                lock_at: eff_lock.and_then(WideTime::naive),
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
        crate::page::dates::with_lock_zone(|| {
            insert_lock_fields(&mut m, lock_info.as_ref(), "quiz", Some(course.id), origin, now);
        });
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

/// `Quizzes::Quiz#require_lockdown_browser` (and `_for_results`, `_monitor`):
/// the column, and `lockdown_browser_plugin_enabled?`, true only for a plugin
/// registered with the `:lockdown_browser` tag and `settings[:enabled]`. No
/// plugin in this tree registers that tag (`Canvas::Plugin.all_for_tag` finds
/// none; specs stub it in their own process), so every lockdown check Rails
/// makes is false whatever the columns hold.
pub fn requires_lockdown_browser(column: bool) -> bool {
    const LOCKDOWN_BROWSER_PLUGINS_REGISTERED: bool = false;
    column && LOCKDOWN_BROWSER_PLUGINS_REGISTERED
}

// ============================================================================
// Historical `Quizzes::QuizSubmission` attempt reconstruction (`versions` YAML)
// ============================================================================

pub fn yaml_opt_i32(v: Option<&YamlValue>) -> Option<i32> {
    match v? {
        YamlValue::Int(i) => i32::try_from(*i).ok(),
        YamlValue::Str(s) => s.trim().parse::<i32>().ok(),
        _ => None,
    }
}

pub fn yaml_opt_i64(v: Option<&YamlValue>) -> Option<i64> {
    match v? {
        YamlValue::Int(i) => Some(*i),
        YamlValue::Str(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub fn yaml_opt_f64(v: Option<&YamlValue>) -> Option<f64> {
    match v? {
        YamlValue::Float(f) => Some(*f),
        YamlValue::Int(i) => Some(*i as f64),
        YamlValue::BigDecimal(s) => yaml::parse_bigdecimal(s).ok(),
        YamlValue::Str(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn yaml_opt_bool(v: Option<&YamlValue>) -> Option<bool> {
    match v? {
        YamlValue::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn yaml_opt_str(v: Option<&YamlValue>) -> Option<String> {
    match v? {
        YamlValue::Str(s) | YamlValue::Symbol(s) => Some(s.clone()),
        _ => None,
    }
}

pub fn yaml_opt_dt(v: Option<&YamlValue>) -> Option<NaiveDateTime> {
    yaml_wide_dt(v)?.naive()
}

pub fn yaml_wide_dt(v: Option<&YamlValue>) -> Option<WideTime> {
    match v? {
        // (to UTC, keeping the fraction: `created_at > started_at` compares microseconds)
        YamlValue::Time(t) | YamlValue::DateTime(t) => chrono::NaiveDate::from_ymd_opt(
            WideTime::clock_year(t.year.into()),
            t.month as u32,
            t.day as u32,
        )
        .and_then(|d| d.and_hms_nano_opt(t.hour as u32, t.min as u32, t.sec as u32, t.nsec))
        .map(|dt| {
            let instant = WideTime { year: t.year.into(), representative: dt };
            if t.utc { instant } else { instant.with_clock(dt - chrono::TimeDelta::seconds(i64::from(t.utc_offset))) }
        }),
        // a `TimeWithZone` dumps its UTC time as `utc`
        YamlValue::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => ivars
            .iter()
            .find(|(k, _)| matches!(k, YamlValue::Str(s) if s == "utc"))
            .and_then(|(_, t)| yaml_wide_dt(Some(t))),
        YamlValue::Str(s) => crate::time_parse::db_cast(s).ok().flatten(),
        _ => None,
    }
}

pub fn yaml_opt_encoded(v: Option<&YamlValue>) -> Option<String> {
    match v? {
        YamlValue::Nil => None,
        YamlValue::Str(s) => Some(s.clone()),
        other => Some(yaml::encode(other)),
    }
}

/// Quiz#changed_significantly_since? ignores wording changes and rounding
/// noise. IDs must still match in order, including any question groups.
pub async fn quiz_changed_since(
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
pub fn parse_version_quiz_submission(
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
    qs.end_at = yaml_wide_dt(y.get("end_at"));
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

pub fn time_with_zone_in(zone: &crate::routes::calendar::tz::CalTz, dt: NaiveDateTime) -> YamlValue {
    let utc_t = super::take_page::take_yaml_time(dt);
    let local_t = super::take_page::take_yaml_time(zone.utc_to_local(dt));
    time_with_zone_fields(zone, utc_t, local_t)
}

pub fn wide_time_with_zone_in(
    zone: &crate::routes::calendar::tz::CalTz,
    dt: crate::time_parse::WideTime,
) -> Result<YamlValue, crate::api::Fallback> {
    let utc = crate::time_parse::yaml_time(dt, dt.representative)?;
    let local = crate::time_parse::yaml_time(dt, zone.utc_to_local(dt.representative))?;
    Ok(time_with_zone_fields(zone, YamlValue::Time(utc), YamlValue::Time(local)))
}

fn time_with_zone_fields(zone: &crate::routes::calendar::tz::CalTz, utc_t: YamlValue, local_t: YamlValue) -> YamlValue {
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
pub struct QuizTagsDestroy {
    pub course: canvas_db::modules_rows::CourseRow,
    pub tags: Vec<canvas_db::modules_rows::ContentTagRow>,
}

impl QuizTagsDestroy {
    pub async fn plan(call: &Call, course_id: i64, quiz_id: i64) -> Result<QuizTagsDestroy, Fallback> {
        Self::plan_for(call, course_id, "Quizzes::Quiz", quiz_id).await
    }

    pub async fn plan_for(call: &Call, course_id: i64, kind: &str, id: i64) -> Result<Self, Fallback> {
        use canvas_db::modules_rows as mdb;
        let pool = call.ctx.app.db.default_pool();
        let ids = qdb::quiz_delete_for_tags(pool, kind, id).await?;
        let course = mdb::find_course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let rows = mdb::content_tags_by_ids(pool, &ids).await?;
        let tags: Vec<_> = ids.iter().filter_map(|id| rows.iter().find(|t| t.id == *id).cloned()).collect();
        if !ids.is_empty() {
            // a module tag's paced override reset runs in `destroy_tag_db`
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

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    pub async fn run(&self, call: &Call, now: NaiveDateTime) -> Result<(), Fallback> {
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

/// Quiz#check_if_submissions_need_review compares the published quiz with
/// each distinct completed attempt version, once per version.
pub async fn review_after_publish(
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

/// The two Quiz#after_save callbacks that follow a change to assignment_id.
/// Run after the quiz has a version, so overrides reference that version.
pub async fn finish_assignment_link(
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
