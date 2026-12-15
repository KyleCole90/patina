//! Shared helpers for the `speedgrader` route group:
//! - Policy loading + `Course#account_membership_allows`
//! - Moderated & anonymous grading predicates (every identity-hiding rule)
//! - `gradebook_settings` user preference read/write
//! - `anonymous_moderated_submission_comments_json` & `provisional_grade_json`
//! - `students_visible_to` & `sections_visible_to`

pub use canvas_web_core::routes::speedgrader::common::*;
use std::collections::{HashMap, HashSet};

use axum::response::Response;
use canvas_core::yaml;
use canvas_core::yaml::Value as Yaml;
use canvas_db::speedgrader_rows as db;
use canvas_db::speedgrader_rows::{ProvisionalGradeRow, SgAssignment, SgCommentRow, SgCourse, SgRubricAssessment, SgSubmission, SgUserRow};
use canvas_policy::facts::Settings;
use canvas_policy::Policy;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::{ApiError, Call, Fallback, Param, Params};

pub(crate) type Outcome = Result<Response, Fallback>;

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
