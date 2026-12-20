//! The part of `routes::speedgrader::common` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/speedgrader/common.rs.

use std::collections::{BTreeSet, HashMap, HashSet};
use canvas_core::yaml::{self, RubyValue, Value as Yaml};
use canvas_db::speedgrader_rows as db;
use canvas_db::speedgrader_rows::{ModerationGraderRow, ProvisionalGradeRow, SgAssignment, SgCommentRow, SgEnrollmentRow, SgSubmission, SgUserRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{Course, Facts};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::{PermContext, Policy};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};

use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub const DEFAULT_AVATAR_FALLBACK: &str = "/images/messages/avatar-50.png";

pub fn str_to_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "t" | "1" | "yes" | "y" | "on"
    )
}

pub fn fmt_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(fmt_time(dt)))
}

/// Parse Ruby `Time.zone.parse(str)` formats seen in check-suite traffic.
pub fn parse_ruby_time(raw: &str) -> Option<NaiveDateTime> {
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

pub async fn global_id(pool: &canvas_db::PgPool, local_id: i64) -> Result<i64, Fallback> {
    if local_id >= 10_000_000_000_000 {
        return Ok(local_id);
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    Ok(canvas_db::shards::global_id(shard, local_id))
}

pub fn json_f64(v: f64) -> Value {
    serde_json::Number::from_f64(v)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// Generate a 5-character base58 ID matching `Anonymity.generate_short_id`.
pub fn generate_anonymous_id(existing: &[String]) -> String {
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

pub struct SgPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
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
pub fn course_account_membership_allows(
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

pub fn course_grants(p: &Policy, course_id: i64, user_id: i64, right: &str) -> bool {
    let Some(c) = p.facts.courses.get(&CourseId(course_id)) else {
        return false;
    };
    p.grants(c, Some(UserId(user_id)), right)
}

pub fn course_grants_any(
    p: &Policy,
    course_id: i64,
    user_id: i64,
    rights: &[&str],
) -> bool {
    rights.iter().any(|r| course_grants(p, course_id, user_id, r))
}

/// `Account#service_enabled?` (`:avatars` is off by default unless enabled on account chain).
pub async fn account_service_enabled(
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

/// `AbstractAssignment#grades_published?`
pub fn grades_published(a: &SgAssignment) -> bool {
    !a.moderated_grading || a.grades_published_at.is_some()
}

/// `AbstractAssignment#moderated_grading_enabled_and_no_grades_published?`
pub fn moderated_and_unpublished(a: &SgAssignment) -> bool {
    a.moderated_grading && a.grades_published_at.is_none()
}

/// `AbstractAssignment#grade_as_group?`
pub fn grade_as_group(a: &SgAssignment) -> bool {
    a.group_category_id.is_some() && !a.grade_group_students_individually.unwrap_or(false)
}

/// `AbstractAssignment#permits_moderation?(user)`
pub fn permits_moderation(p: &Policy, a: &SgAssignment, user_id: i64) -> bool {
    if a.final_grader_id == Some(user_id) {
        return true;
    }
    let Some(course) = p.facts.courses.get(&CourseId(a.context_id)) else {
        return false;
    };
    course_account_membership_allows(p, course, UserId(user_id), Some("select_final_grade"))
}

/// `AbstractAssignment#can_view_other_grader_identities?(user)`
pub fn can_view_other_grader_identities(p: &Policy, a: &SgAssignment, user_id: i64) -> bool {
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

/// `AbstractAssignment#anonymize_students?`
pub async fn anonymize_students(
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
pub fn can_view_student_names(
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
pub fn can_be_moderated_grader(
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
pub fn grader_ids_to_anonymous_ids(
    graders: &[ModerationGraderRow],
) -> HashMap<i64, String> {
    graders
        .iter()
        .map(|g| (g.user_id, g.anonymous_id.clone()))
        .collect()
}

/// `AbstractAssignment#anonymous_participants?`
pub fn anonymous_participants(a: &SgAssignment) -> bool {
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
pub fn is_quiz_lti(a: &SgAssignment) -> bool {
    // Checks `submission_types == 'external_tool'` and `settings` or `external_tool_tag`
    // Simplest accurate check: `a.settings` having `"new_quizzes"` or `external_tool_tag`
    a.submission_types.as_deref() == Some("external_tool")
        && a.settings
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.get("new_quizzes").cloned())
            .is_some()
}

// ============================================================================
// Students visible to a user (`Course#students_visible_to`)
// ============================================================================

/// Returns visible student enrollments in `course` for `viewer`, honoring
/// `limit_privileges_to_course_section` on the viewer's enrollments!
pub async fn visible_student_enrollments(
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

pub fn yaml_to_json(v: &Yaml) -> Value {
    match v {
        Yaml::Nil => Value::Null,
        Yaml::Bool(b) => Value::Bool(*b),
        Yaml::Int(n) => json!(*n),
        Yaml::BigInt(n) => json!(n.number()),
        Yaml::Float(f) => json_f64(*f),
        Yaml::Str(s) | Yaml::Symbol(s) => Value::String(s.clone()),
        Yaml::Array(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    Yaml::BigInt(n) => n.to_string(),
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

pub fn json_to_ruby_yaml(v: &Value) -> RubyValue {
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

// ============================================================================
// Comment visibility & anonymous/moderated serialization
// ============================================================================

/// `SubmissionComment#can_view_comment?(user)` for SpeedGrader / ProvisionalGrades contexts.
pub fn can_view_comment(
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
pub fn provisional_grader_can_view_comment(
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
pub fn filter_visible_comments<'a>(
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
pub fn anonymous_moderated_submission_comments_json(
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

pub fn parse_cached_attachments(raw: Option<&str>) -> Value {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Value::Array(vec![]);
    };
    match yaml::decode(s) {
        Ok(Yaml::Array(items)) => Value::Array(items.iter().map(yaml_to_json).collect()),
        _ => Value::Array(vec![]),
    }
}

/// `ModeratedGrading::ProvisionalGrade#grade_attributes`
pub fn provisional_grade_attributes(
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

pub fn unique_i64s(iter: impl IntoIterator<Item = i64>) -> Vec<i64> {
    iter.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

pub fn map_by_id<T>(items: Vec<T>, id_fn: impl Fn(&T) -> i64) -> HashMap<i64, T> {
    items.into_iter().map(|x| (id_fn(&x), x)).collect()
}

/// Parse Ruby/Psych YAML (including `!ruby/object:ActiveSupport::TimeWithZone`
/// and `&1` anchors in `versions.yaml`) into a JSON object via `yaml_rust2`.
pub fn parse_yaml_object(raw: &str) -> Map<String, Value> {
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

pub fn ryaml_to_json(y: &yaml_rust2::Yaml) -> Value {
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

/// What `submission_provisional_grades_json` reads for one moderated assignment.
pub struct ApiProvisionalGrades {
    pub assignment: SgAssignment,
    pub anonymize_students: bool,
    pub graders: Vec<ModerationGraderRow>,
    pub submissions: Vec<SgSubmission>,
    pub grades: Vec<ProvisionalGradeRow>,
}

/// Loads `include[]=provisional_grades` data for the moderated assignments among `assignment_ids`.
pub async fn load_api_provisional_grades(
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
pub fn api_provisional_grades_json(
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
                            a.context_id,
                            canvas_core::id::GlobalId(a.id).to_param(),
                            sub.user_id
                        )
                    } else {
                        format!(
                            "{origin}/courses/{}/gradebook/speed_grader?anonymous_id={}&assignment_id={}",
                            a.context_id,
                            sub.anonymous_id.as_deref().unwrap_or(""),
                            canvas_core::id::GlobalId(a.id).to_param()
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

// ============================================================================
// User preferences (`gradebook_settings` with `sub_key`)
// ============================================================================

pub fn decode_user_prefs(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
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

pub fn pref_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub fn pref_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    if let Some((_, v)) = entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
    {
        *v = value;
    } else {
        entries.push((Yaml::Symbol(key.to_string()), value));
    }
}

/// Read `user.get_preference(:gradebook_settings, course.global_id) || {}`.
pub async fn get_gradebook_settings(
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
pub async fn set_gradebook_settings(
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

pub fn latest_pref_item(gb_settings: &Map<String, Value>, section: &str, key: &str) -> Value {
    match gb_settings.get(section).and_then(|v| v.get(key)) {
        Some(Value::Array(arr)) => arr.last().cloned().unwrap_or(Value::Null),
        Some(Value::String(s)) if !s.is_empty() => Value::String(s.clone()),
        Some(Value::Number(n)) => Value::Number(n.clone()),
        _ => Value::Null,
    }
}

/// `SpeedGrader::StudentGroupSelection#select_group` (read-only planning step).
pub async fn plan_speedgrader_student_group(
    pool: &canvas_db::PgPool,
    course_id: i64,
    gb_settings: &Map<String, Value>,
    requested_student_id: Option<i64>,
) -> Result<(Option<i64>, Option<i64>, Option<&'static str>), Fallback> {
    let selected_raw = latest_pref_item(gb_settings, "filter_rows_by", "student_group_ids");
    let selected_id = match &selected_raw {
        Value::String(s) if !s.trim().is_empty() => {
            let id = crate::api::paginate::ruby_to_i(s);
            (id > 0).then_some(id)
        }
        Value::Number(n) => n.as_i64().filter(|&id| id > 0),
        _ => None,
    };
    let initial_group_id = match selected_id {
        Some(gid) => canvas_db::groups_collab_store::find_group(pool, gid)
            .await?
            .map(|g| g.id),
        None => None,
    };

    let mut reason_for_change: Option<&'static str> = None;
    let mut resolved_group_id = initial_group_id;

    if let Some(sid) = requested_student_id {
        let stays_in_initial = match initial_group_id {
            Some(gid) => db::group_has_active_member(pool, gid, sid).await?,
            None => false,
        };
        resolved_group_id = if stays_in_initial {
            initial_group_id
        } else {
            db::first_course_group_for_student(pool, course_id, sid).await?
        };
        if resolved_group_id != initial_group_id {
            reason_for_change = Some(if resolved_group_id.is_none() {
                "student_in_no_groups"
            } else if initial_group_id.is_none() {
                "no_group_selected"
            } else {
                "student_not_in_selected_group"
            });
        }
    } else {
        let initial_empty = match initial_group_id {
            None => true,
            Some(gid) => !db::group_has_active_non_moderator_member(pool, gid).await?,
        };
        if initial_empty {
            resolved_group_id = db::first_course_group_with_students(pool, course_id).await?;
            if resolved_group_id != initial_group_id {
                reason_for_change = Some(if initial_group_id.is_none() {
                    "no_group_selected"
                } else {
                    "no_students_in_group"
                });
            }
        }
    }

    Ok((initial_group_id, resolved_group_id, reason_for_change))
}

pub async fn save_speedgrader_student_group(
    pool: &canvas_db::PgPool,
    course_gid: i64,
    me: i64,
    gb_settings: &Map<String, Value>,
    resolved_group_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut updated = gb_settings.clone();
    let filter_obj = updated
        .entry("filter_rows_by".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !filter_obj.is_object() {
        *filter_obj = Value::Object(Map::new());
    }
    let ids_val = match resolved_group_id {
        Some(gid) => Value::Array(vec![Value::String(gid.to_string())]),
        None => Value::Array(vec![]),
    };
    filter_obj
        .as_object_mut()
        .unwrap()
        .insert("student_group_ids".to_string(), ids_val);

    let raw = canvas_db::gradebook_rows::user_preferences(pool, me).await?;
    set_gradebook_settings(pool, me, raw.as_deref(), course_gid, &updated, now).await
}
