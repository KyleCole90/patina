//! Small GraphQL mutations (wave 12, graphql-writes): `SetOverrideScore`
//! (gradebook final grade override), `CreateUserInboxLabel` and
//! `DeleteUserInboxLabel` (inbox).
//!
//! Only the success paths are served; errors fall back to Rails.

use super::raised::db_err;
use std::sync::OnceLock;
use chrono::NaiveDateTime;

use canvas_db::grading_config_rows as gcr;
use canvas_jobs::progress as jprogress;
use canvas_jobs::ruby::{self, RubyValue};
use canvas_db::graphql_w12_writes as wdb;
use canvas_db::submissions_grading as sgrading;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows as ordb;
use canvas_db::outcomes_rubrics_writes as owrites;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use crate::api::{ApiError, Fallback};
use crate::policy_flags::PolicyFlags;
use crate::routes::outcomes_rubrics::common::{ContextObj, Perm, scope_for_context};

use super::doc::doc_hash;
use super::helpers::{
    IdArg, Prepared, data_response, date_time_input, encode_relay_id, field_invalid_input, id_arg,
    prepare_relay_or_legacy_id, prepared_list_error, root_field_error, root_field_error_t,
};
use super::variables::required_variable;
use super::{GqlRequest, Outcome, flag_env};

const DOC_UPDATE_SUBMISSION_SCORE: &str = r#"
mutation UpdateSubmissionScore($submissionId: ID!, $score: Int!) {
  updateSubmissionGrade(input: {submissionId: $submissionId, score: $score}) {
    submission {
      _id
      id
      grade
      score
      user {
        _id
        id
        name
        __typename
      }
      __typename
    }
    parentAssignmentSubmission {
      _id
      id
      grade
      score
      __typename
    }
    errors {
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_SET_OVERRIDE_SCORE: &str = r#"
mutation SetOverrideScore($input: SetOverrideScoreInput!) {
  setOverrideScore(input: $input) {
    grades {
      customGradeStatusId
      overrideScore
      __typename
    }
    __typename
  }
}
"#;

const DOC_CREATE_INBOX_LABEL: &str = r#"
mutation CreateUserInboxLabel($names: [String!]!) {
  createUserInboxLabel(input: {names: $names}) {
    errors {
      message
      __typename
    }
    inboxLabels
    __typename
  }
}
"#;

const DOC_DELETE_INBOX_LABEL: &str = r#"
mutation DeleteUserInboxLabel($names: [String!]!) {
  deleteUserInboxLabel(input: {names: $names}) {
    errors {
      message
      __typename
    }
    inboxLabels
    __typename
  }
}
"#;

const DOC_POST_GRADES: &str = r#"
mutation PostAssignmentGrades($assignmentId: ID!, $gradedOnly: Boolean) {
  postAssignmentGrades(
    input: {assignmentId: $assignmentId, gradedOnly: $gradedOnly}
  ) {
    progress {
      _id
      state
      __typename
    }
    __typename
  }
}
"#;

const DOC_CREATE_ALLOCATION_RULE: &str = r#"
mutation CreateAllocationRule($input: CreateAllocationRuleInput!) {
  createAllocationRule(input: $input) {
    allocationRules {
      _id
      assessor {
        _id
        name
      }
      assessee {
        _id
        name
      }
      mustReview
      reviewPermitted
      appliesToAssessor
    }
    allocationErrors {
      message
      attribute
      attributeId
    }
  }
}
"#;

const DOC_SUBMISSIONS_READ_STATE: &str = r#"
mutation InboxUpdateSubmissionsReadState($submissionIds: [ID!]!, $read: Boolean!) {
  updateSubmissionsReadState(input: {submissionIds: $submissionIds, read: $read}) {
    submissions {
      _id
      readState
      __typename
    }
    errors {
      ...Error
      __typename
    }
    __typename
  }
}

fragment Error on ValidationError {
  attribute
  message
  __typename
}"#;

struct Hashes {
    read_state: String,
    post_grades: String,
    allocation: String,
    override_score: String,
    submission_score: String,
    create_label: String,
    delete_label: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        read_state: doc_hash(DOC_SUBMISSIONS_READ_STATE),
        post_grades: doc_hash(DOC_POST_GRADES),
        allocation: doc_hash(DOC_CREATE_ALLOCATION_RULE),
        override_score: doc_hash(DOC_SET_OVERRIDE_SCORE),
        submission_score: doc_hash(DOC_UPDATE_SUBMISSION_SCORE),
        create_label: doc_hash(DOC_CREATE_INBOX_LABEL),
        delete_label: doc_hash(DOC_DELETE_INBOX_LABEL),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let dh = req.doc_hash.as_str();
    match req.op_name.as_str() {
        "InboxUpdateSubmissionsReadState" if dh == h.read_state => Some(submissions_read_state(req).await),
        "PostAssignmentGrades" if dh == h.post_grades => Some(post_assignment_grades(req).await),
        "CreateAllocationRule" if dh == h.allocation => Some(create_allocation_rule(req).await),
        "SetOverrideScore" if dh == h.override_score => Some(set_override_score(req).await),
        "UpdateSubmissionScore" if dh == h.submission_score => Some(update_submission_score(req).await),
        "CreateUserInboxLabel" if dh == h.create_label => Some(inbox_label(req, true).await),
        "DeleteUserInboxLabel" if dh == h.delete_label => Some(inbox_label(req, false).await),
        _ => None,
    }
}

// ---- Create/DeleteUserInboxLabel ----

fn sym_key(k: &Yaml, name: &str) -> bool {
    matches!(k, Yaml::Symbol(s) if s == name)
}

fn yaml_scalar_to_string(v: &Yaml) -> String {
    match v {
        Yaml::Nil => String::new(),
        Yaml::Bool(b) => b.to_string(),
        Yaml::Int(n) => n.to_string(),
        Yaml::Float(f) => format!("{f}"),
        Yaml::Str(s) | Yaml::Symbol(s) | Yaml::BigDecimal(s) => s.clone(),
        other => format!("{other:?}"),
    }
}

fn yaml_ruby_receiver(v: &Yaml) -> &'static str {
    match v {
        Yaml::Nil => "nil",
        Yaml::Bool(true) => "true",
        Yaml::Bool(false) => "false",
        Yaml::Int(_) => "an instance of Integer",
        Yaml::Float(_) => "an instance of Float",
        Yaml::BigDecimal(_) => "an instance of BigDecimal",
        Yaml::Str(_) | Yaml::Binary(_) => "an instance of String",
        Yaml::Symbol(_) => "an instance of Symbol",
        Yaml::Date(_) => "an instance of Date",
        Yaml::Time(_) => "an instance of Time",
        Yaml::DateTime(_) => "an instance of DateTime",
        Yaml::Array(_) => "an instance of Array",
        Yaml::Hash(_) | Yaml::HashWithIndifferentAccess(_) => "an instance of Hash",
        _ => "an instance of Object",
    }
}

/// `current_user.preferences[:inbox_labels] = labels; current_user.save!`
async fn inbox_label(req: &GqlRequest, create: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    // `[String!]!`, already coerced
    let names: Vec<String> = super::helpers::list_items(req.variables.get("names"))
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let raw = ordb::user_preferences(pool, req.user_id).await.map_err(db_err)?;
    let mut prefs: Vec<(Yaml, Yaml)> = match raw.as_deref().filter(|s| !s.trim().is_empty()) {
        None => Vec::new(),
        Some(r) => match crate::api::raised::yaml(r)? {
            Yaml::Hash(h) => h,
            Yaml::Nil => Vec::new(),
            Yaml::Str(_) | Yaml::Array(_) | Yaml::Int(_) => {
                crate::after_write::note_team("vice");
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "TypeError",
                    message: "no implicit conversion of Symbol into Integer".into(),
                }));
            }
            other => {
                crate::after_write::note_team("vice");
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "NoMethodError",
                    message: format!("undefined method '[]' for {}", yaml_ruby_receiver(&other)),
                }));
            }
        },
    };
    let mut labels: Vec<Yaml> = match prefs.iter().find(|(k, _)| sym_key(k, "inbox_labels")) {
        None | Some((_, Yaml::Nil | Yaml::Bool(false))) => Vec::new(),
        Some((_, Yaml::Array(items))) => items.clone(),
        Some((_, other)) => {
            crate::after_write::note_team("vice");
            return Err(Fallback::after_write(crate::after_write::RubyError {
                class: "NoMethodError",
                message: format!("undefined method 'include?' for {}", yaml_ruby_receiver(other)),
            }));
        }
    };
    let (field, typename) = if create {
        ("createUserInboxLabel", "CreateUserInboxLabelPayload")
    } else {
        ("deleteUserInboxLabel", "DeleteUserInboxLabelPayload")
    };
    for name in &names {
        let exists = labels.iter().any(|v| matches!(v, Yaml::Str(s) if s == name));
        if name.trim().is_empty() {
            let msg = crate::i18n::t_inferred(&locale, "Invalid label name. It cannot be blank.", &[]);
            let mut body = Map::new();
            body.insert("errors".into(), json!([{ "message": msg, "__typename": "ValidationError" }]));
            body.insert("inboxLabels".into(), Value::Null);
            body.insert("__typename".into(), Value::String(typename.into()));
            let mut data = Map::new();
            data.insert(field.into(), Value::Object(body));
            return Ok(req.call.json(data_response(data)));
        }
        if create {
            if exists {
                let msg = crate::i18n::t_inferred(&locale, "Invalid label name. It already exists.", &[]);
                let mut body = Map::new();
                body.insert("errors".into(), json!([{ "message": msg, "__typename": "ValidationError" }]));
                body.insert("inboxLabels".into(), Value::Null);
                body.insert("__typename".into(), Value::String(typename.into()));
                let mut data = Map::new();
                data.insert(field.into(), Value::Object(body));
                return Ok(req.call.json(data_response(data)));
            }
            labels.push(Yaml::Str(name.clone()));
        } else {
            if !exists {
                let msg = crate::i18n::t_inferred(&locale, "Invalid label name. It doesn't exist.", &[]);
                let mut body = Map::new();
                body.insert("errors".into(), json!([{ "message": msg, "__typename": "ValidationError" }]));
                body.insert("inboxLabels".into(), Value::Null);
                body.insert("__typename".into(), Value::String(typename.into()));
                let mut data = Map::new();
                data.insert(field.into(), Value::Object(body));
                return Ok(req.call.json(data_response(data)));
            }
            labels.retain(|v| !matches!(v, Yaml::Str(s) if s == name));
        }
    }
    let out_strings: Vec<String> = labels.iter().map(yaml_scalar_to_string).collect();
    let value = Yaml::Array(labels);
    match prefs.iter_mut().find(|(k, _)| sym_key(k, "inbox_labels")) {
        Some((_, v)) => *v = value,
        None => prefs.push((Yaml::Symbol("inbox_labels".into()), value)),
    }
    let now = req.call.ctx.clock.now_naive();
    owrites::update_user_preferences(pool, req.user_id, &yaml::encode(&Yaml::Hash(prefs)), now)
        .await
        .map_err(db_err)?;
    let mut body = Map::new();
    body.insert("errors".into(), Value::Null);
    body.insert("inboxLabels".into(), json!(out_strings));
    body.insert("__typename".into(), Value::String(typename.into()));
    let mut data = Map::new();
    data.insert(field.into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}


/// An `ID` argument with `relay_or_legacy_id_prepare_func(ty)`: `Ok(None)`
/// when absent, `Err(Ok(..))` for Rails' `Invalid input` on `field`, and
/// `Ok(Some(IdArg::Null))` for an id of another type or non-numeric decoded id.
fn prepared_id_for(req: &GqlRequest, field: &str, raw: Option<&Value>, ty: &str) -> Result<Option<IdArg>, Outcome> {
    let Some(s) = raw.filter(|v| !v.is_null()).map(super::helpers::id_text) else { return Ok(None) };
    match id_arg(&s, ty) {
        Some(IdArg::InvalidInput) => {
            let body = field_invalid_input(&req.raw_query, field, &s);
            Err(Ok(req.call.json(body)))
        }
        Some(a) => Ok(Some(a)),
        None => Ok(Some(IdArg::Null)),
    }
}

/// `[ID!]` argument with `relay_or_legacy_ids_prepare_func(ty)`.
/// Returns `(raw_id_strings, parsed_i64_ids)` preserving input order.
fn prepared_id_list_for(
    req: &GqlRequest,
    field: &str,
    raw: Option<&Value>,
    ty: &str,
) -> Result<Vec<(String, Option<i64>)>, Outcome> {
    let items = super::helpers::list_items(raw);
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        let s = super::helpers::id_text(v);
        match prepare_relay_or_legacy_id(&s, ty) {
            Prepared::Id(t) => {
                let id = crate::api::find::where_id(&t);
                out.push((t, id));
            }
            Prepared::WrongType => return Err(Err(prepared_list_error())),
            Prepared::InvalidInput => {
                let body = field_invalid_input(&req.raw_query, field, &s);
                return Err(Ok(req.call.json(body)));
            }
        }
    }
    Ok(out)
}

async fn set_override_score(req: &GqlRequest) -> Outcome {
    let Some(input) = req.variables.get("input").and_then(Value::as_object) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let not_found = || root_field_error(req, "setOverrideScore", "not found");
    let enrollment = match prepared_id_for(req, "setOverrideScore", input.get("enrollmentId"), "Enrollment") {
        Err(res) => return res,
        Ok(a) => a,
    };
    let grading_period = match prepared_id_for(req, "setOverrideScore", input.get("gradingPeriodId"), "GradingPeriod") {
        Err(res) => return res,
        Ok(a) => a,
    };
    let (grading_period_id, gp_wrong_type) = match grading_period {
        None => (None, false),
        Some(IdArg::Id(id)) => (Some(id), false),
        Some(_) => (None, true),
    };
    let enrollment_id = match enrollment {
        Some(IdArg::Id(id)) => id,
        Some(_) => return not_found(),
        None => return super::variables::required_variable(req, "input"),
    };
    let override_score = input.get("overrideScore").and_then(Value::as_f64);

    let Some(requested) = wdb::active_enrollment(pool, enrollment_id).await.map_err(db_err)? else {
        return not_found();
    };
    let ids = wdb::active_student_enrollment_ids(pool, requested.course_id, requested.user_id)
        .await
        .map_err(db_err)?;
    // If `requested` isn't a StudentEnrollment and the user has no active StudentEnrollment in
    // this course, Rails' `current_enrollments.each` runs 0 times and returns nil -> data: { setOverrideScore: null }.
    if ids.is_empty() {
        let mut data = Map::new();
        data.insert("setOverrideScore".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }
    let Some(course) = ordb::find_course(pool, requested.course_id).await.map_err(db_err)? else {
        return not_found();
    };
    let Some((account_id, root_account_id, grading_standard_id)) =
        wdb::course_grading_facts(pool, course.id).await.map_err(db_err)?
    else {
        return not_found();
    };
    let scheme_info: Option<(Vec<(String, f64)>, bool, f64)> = match grading_standard_id {
        Some(0) => Some((
            gcr::DEFAULT_GRADING_SCHEME.iter().map(|(n, v)| ((*n).to_string(), *v)).collect(),
            false,
            1.0,
        )),
        _ => match wdb::effective_grading_standard(pool, account_id, grading_standard_id).await.map_err(db_err)? {
            Some((data, version, points_based, scaling_factor)) => {
                gcr::parse_standard_data(data.as_deref(), version).map(|s| (s, points_based, scaling_factor))
            }
            None => None,
        },
    };
    let to_grade = |score: Option<f64>| -> Option<String> {
        let (scheme, points_based, scaling_factor) = scheme_info.as_ref()?;
        score.and_then(|s| gcr::score_to_grade(scheme, *points_based, *scaling_factor, s))
    };
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_grades").await? {
        return not_found();
    }
    if gp_wrong_type {
        // `find_score(grading_period_id: ExecutionError)` finds no row -> RecordNotFound -> "not found"
        return not_found();
    }

    let mut scores = Vec::with_capacity(ids.len());
    for id in &ids {
        let Some(score) = wdb::find_score(pool, *id, grading_period_id).await.map_err(db_err)? else {
            return not_found();
        };
        scores.push((*id, score));
    }
    let mut result = None;
    for (id, score) in &scores {
        if score.override_score != override_score {
            wdb::set_override_score(pool, score.id, override_score, now).await.map_err(db_err)?;
            if *id == requested.id {
                let created_at = chrono::DateTime::from_timestamp(now.and_utc().timestamp(), 0)
                    .map(|d| d.naive_utc())
                    .unwrap_or(now);
                let score_root = score.root_account_id.unwrap_or(root_account_id);
                wdb::insert_override_grade_change(
                    pool,
                    account_id,
                    score_root,
                    requested.course_id,
                    requested.user_id,
                    req.user_id,
                    score.override_score,
                    override_score,
                    score.grading_period_id,
                    created_at,
                    to_grade(override_score).as_deref(),
                    to_grade(score.override_score).as_deref(),
                )
                .await
                .map_err(db_err)?;
            }
        }
        if *id == requested.id {
            result = Some(json!({
                "customGradeStatusId": score.custom_grade_status_id.map(|v| v.to_string()),
                "overrideScore": override_score,
                "__typename": "Grades",
            }));
        }
    }
    let mut data = Map::new();
    match result {
        Some(grades) => {
            let mut body = Map::new();
            body.insert("grades".into(), grades);
            body.insert("__typename".into(), Value::String("SetOverrideScorePayload".into()));
            data.insert("setOverrideScore".into(), Value::Object(body));
        }
        None => {
            data.insert("setOverrideScore".into(), Value::Null);
        }
    }
    Ok(req.call.json(data_response(data)))
}

// ---- PostAssignmentGrades ----

/// `Mutations::PostAssignmentGrades`: enqueues `Progress` + `assignment.post_submissions`.
async fn post_assignment_grades(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let graded_only = matches!(v.get("gradedOnly"), Some(Value::Bool(true)));
    let not_found = || root_field_error(req, "postAssignmentGrades", "not found");
    let aid = match prepared_id_for(req, "postAssignmentGrades", v.get("assignmentId"), "Assignment") {
        Err(res) => return res,
        Ok(Some(IdArg::Id(id))) => id,
        Ok(Some(_)) => return not_found(),
        Ok(None) => return required_variable(req, "assignmentId"),
    };
    let Some(asg) = wdb::assignment_brief(pool, aid).await.map_err(db_err)? else {
        return not_found();
    };
    let is_assignment_or_pr = asg.assignment_type == "Assignment"
        || (asg.assignment_type == "SubAssignment" && asg.sub_assignment_tag.as_deref() == Some("peer_review"));
    if !is_assignment_or_pr || asg.workflow_state == "deleted" || asg.context_type != "Course" {
        return not_found();
    }
    let Some(course) = ordb::find_course(pool, asg.context_id).await.map_err(db_err)? else {
        return not_found();
    };
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_grades").await? {
        return not_found();
    }
    if asg.moderated_grading == Some(true) && asg.grades_published_at.is_none() {
        let msg = "Assignments under moderation cannot be posted before grades are published";
        return root_field_error(req, "postAssignmentGrades", msg);
    }
    if graded_only && asg.anonymous_grading == Some(true) {
        let msg = "Anonymous assignments cannot be posted by graded only";
        return root_field_error(req, "postAssignmentGrades", msg);
    }
    let ContextObj::Course(course) = ctx else { unreachable!() };
    let vis_sections: Option<Vec<i64>> = if wdb::full_visibility_instructor(pool, course.id, req.user_id)
        .await
        .map_err(db_err)?
    {
        None
    } else {
        let vis = canvas_db::graphql_reads::user_section_visibilities(pool, course.id, req.user_id)
            .await
            .map_err(db_err)?;
        if !vis.is_empty() && vis.iter().all(|(_, limited)| *limited) {
            Some(vis.into_iter().map(|(s, _)| s).collect())
        } else {
            None
        }
    };
    let ids = wdb::postable_submission_ids_filtered(pool, asg.id, course.id, graded_only, vis_sections.as_deref())
        .await
        .map_err(db_err)?;

    let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let mut conn = pool.acquire().await.map_err(db_err)?;
    let progress = jprogress::create(&mut conn, "post_assignment_grades", "Course", course.id, None, now)
        .await
        .map_err(db_err)?;
    let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    opts.priority = canvas_jobs::queue::priority::HIGH;
    let sym = |s: &str| RubyValue::Symbol(s.into());
    let kwargs = vec![
        ("progress".to_string(), RubyValue::ActiveRecord { class: "Progress".into(), id: progress.id }),
        ("submission_ids".to_string(), RubyValue::Array(ids.into_iter().map(RubyValue::Int).collect())),
        (
            "posting_params".to_string(),
            RubyValue::Hash(vec![
                (sym("graded_only"), RubyValue::Bool(graded_only)),
                (sym("section_names"), RubyValue::Nil),
            ]),
        ),
        ("skip_content_participation_refresh".to_string(), RubyValue::Bool(false)),
    ];
    let target_class = if asg.assignment_type == "SubAssignment" { "SubAssignment" } else { "Assignment" };
    ruby::progress_process_job(
        &mut conn,
        &progress,
        ruby::Target::ActiveRecord { class: target_class.into(), id: asg.id },
        "post_submissions",
        vec![],
        kwargs,
        opts,
        true,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    let mut body = Map::new();
    body.insert(
        "progress".into(),
        json!({"_id": progress.id.to_string(), "state": "queued", "__typename": "Progress"}),
    );
    body.insert("__typename".into(), Value::String("PostAssignmentGradesPayload".into()));
    let mut data = Map::new();
    data.insert("postAssignmentGrades".into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}

// ---- UpdateSubmissionScore ----

/// `Mutations::UpdateSubmissionGrade`: `submission.update(score:)` when
/// `grants_right?(:grade)`, through the ported Submission save callbacks.
async fn update_submission_score(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let raw_sid = v.get("submissionId").filter(|x| !x.is_null()).map(super::helpers::id_text);
    let Some(s) = raw_sid else {
        return required_variable(req, "submissionId");
    };
    let Some(sid) = crate::api::find::find_id(&s)? else {
        return Ok(req.call.error(ApiError::NotFound));
    };
    let Some(score) = v.get("score").and_then(Value::as_i64).map(|n| n as f64) else {
        return required_variable(req, "score");
    };
    let Some(t) = wdb::score_target(pool, sid).await.map_err(db_err)? else {
        return Ok(req.call.error(ApiError::NotFound));
    };

    let unauth_resp = || {
        let body = json!({
            "submission": Value::Null,
            "parentAssignmentSubmission": Value::Null,
            "errors": [{ "message": "Not authorized to score Submission", "__typename": "ValidationError" }],
            "__typename": "UpdateSubmissionsGradePayload",
        });
        let mut data = Map::new();
        data.insert("updateSubmissionGrade".into(), body);
        Ok(req.call.json(data_response(data)))
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(t.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let cw = CourseworkScope { submissions: vec![sid], assignments: vec![t.assignment_id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let can_grade = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .submissions
                .get(&sid)
                .is_some_and(|sf| p.grants(sf, Some(UserId(req.user_id)), "grade"))
        })
        .await
        .map_err(db_err)?;
    if !can_grade {
        return unauth_resp();
    }

    let acct = canvas_flags::Target::account(&env, t.account_id)
        .await
        .map_err(db_err)?;
    let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
    let (_, post_manually) = wdb::assignment_due_and_post_manually(pool, t.assignment_id)
        .await
        .map_err(db_err)?
        .unwrap_or((None, false));
    if let Err(e) = sgrading::update_submission_score(pool, sid, score, post_manually, checkpoints, "MISSING", now).await {
        match e {
            sgrading::GradeError::NilMethod(method) => {
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "NoMethodError",
                    message: format!("undefined method '{method}' for nil"),
                }));
            }
            sgrading::GradeError::Db(d) => return Err(db_err(d)),
            sgrading::GradeError::NotFound => return Ok(req.call.error(ApiError::NotFound)),
            sgrading::GradeError::Forbidden(_) => return unauth_resp(),
            sgrading::GradeError::BadRequest(msg) => {
                let body = json!({
                    "submission": Value::Null,
                    "parentAssignmentSubmission": Value::Null,
                    "errors": [{ "message": msg, "__typename": "ValidationError" }],
                    "__typename": "UpdateSubmissionsGradePayload",
                });
                let mut data = Map::new();
                data.insert("updateSubmissionGrade".into(), body);
                return Ok(req.call.json(data_response(data)));
            }
        }
    }
    crate::routes::submissions::enqueue_submission_save_jobs(pool, t.course_id, &[sid], now).await?;

    let sub_json = |id: i64, grade: Option<String>, score: Option<f64>| {
        let mut m = Map::new();
        m.insert("_id".into(), json!(id.to_string()));
        m.insert("id".into(), json!(encode_relay_id("Submission", id)));
        m.insert("grade".into(), json!(grade));
        m.insert("score".into(), json!(score));
        m
    };
    let (_, grade, new_score) = wdb::submission_grade_score(pool, Some(sid), None)
        .await
        .map_err(db_err)?
        .unwrap_or((sid, None, Some(score)));
    let mut sub = sub_json(sid, grade, new_score);
    sub.insert(
        "user".into(),
        json!({"_id": t.user_id.to_string(), "id": encode_relay_id("User", t.user_id), "name": t.user_name, "__typename": "User"}),
    );
    sub.insert("__typename".into(), json!("Submission"));
    let parent = match (checkpoints, t.asg_type.as_str(), t.parent_assignment_id) {
        (true, "SubAssignment", Some(pid)) => {
            match wdb::submission_grade_score(pool, None, Some((pid, t.user_id))).await.map_err(db_err)? {
                Some((id, g, sc)) => {
                    let mut m = sub_json(id, g, sc);
                    m.insert("__typename".into(), json!("Submission"));
                    Value::Object(m)
                }
                None => Value::Null,
            }
        }
        _ => Value::Null,
    };
    let body = json!({
        "submission": Value::Object(sub),
        "parentAssignmentSubmission": parent,
        "errors": null,
        "__typename": "UpdateSubmissionsGradePayload",
    });
    let mut data = Map::new();
    data.insert("updateSubmissionGrade".into(), body);
    Ok(req.call.json(data_response(data)))
}

// ---- CreateAllocationRule ----

/// `Mutations::CreateAllocationRule`: full parity (reciprocal, prohibited,
/// `create_or_find_new_rule`, and ActiveModel validation errors).
async fn create_allocation_rule(req: &GqlRequest) -> Outcome {
    let Some(input) = req.variables.get("input").and_then(Value::as_object) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let field = "createAllocationRule";

    let aid = match prepared_id_for(req, field, input.get("assignmentId"), "Assignment") {
        Err(res) => return res,
        Ok(Some(IdArg::Id(id))) => id,
        Ok(Some(_)) => return root_field_error_t(req, field, "Assignment not found", &[]).await,
        Ok(None) => return required_variable(req, "input"),
    };
    let assessor_pairs = match prepared_id_list_for(req, field, input.get("assessorIds"), "User") {
        Err(res) => return res,
        Ok(v) => v,
    };
    let assessee_pairs = match prepared_id_list_for(req, field, input.get("assesseeIds"), "User") {
        Err(res) => return res,
        Ok(v) => v,
    };

    let must_review = input.get("mustReview").and_then(Value::as_bool).unwrap_or(true);
    let review_permitted = input.get("reviewPermitted").and_then(Value::as_bool).unwrap_or(true);
    let applies_to_assessor = input.get("appliesToAssessor").and_then(Value::as_bool).unwrap_or(true);
    let reciprocal = input.get("reciprocal").and_then(Value::as_bool).unwrap_or(false);

    let Some(asg) = wdb::assignment_brief(pool, aid)
        .await
        .map_err(db_err)?
        .filter(|a| a.assignment_type == "Assignment" && a.workflow_state != "deleted" && a.context_type == "Course")
    else {
        return root_field_error_t(req, field, "Assignment not found", &[]).await;
    };
    let Some(course) = ordb::find_course(pool, asg.context_id).await.map_err(db_err)? else {
        return root_field_error_t(req, field, "Assignment not found", &[]).await;
    };
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.course_feature_enabled(asg.context_id, "peer_review_allocation_and_grading").await? {
        return root_field_error_t(
            req,
            field,
            "peer_review_allocation_and_grading feature flag is not enabled for this course",
            &[],
        )
        .await;
    }
    if !perm.context_grants(&ctx, me, "manage_assignments_add").await? {
        return root_field_error(req, field, "not found");
    }

    // `validate_id_arrays!`
    if reciprocal {
        if assessor_pairs.len() > 1 {
            return root_field_error_t(req, field, "Only one assessor is allowed when creating reciprocal rules", &[]).await;
        }
        if assessee_pairs.len() > 1 {
            return root_field_error_t(req, field, "Only one assessee is allowed when creating reciprocal rules", &[]).await;
        }
    } else if applies_to_assessor {
        if assessor_pairs.len() > 1 {
            return root_field_error_t(req, field, "Only one assessor is allowed when rule applies to assessor", &[]).await;
        }
    } else if assessee_pairs.len() > 1 {
        return root_field_error_t(req, field, "Only one assessee is allowed when rule applies to assessee", &[]).await;
    }
    if assessor_pairs.is_empty() {
        return root_field_error_t(req, field, "At least one assessor is required", &[]).await;
    }
    if assessee_pairs.is_empty() {
        return root_field_error_t(req, field, "At least one assessee is required", &[]).await;
    }
    if assessor_pairs.len() > 50 {
        return root_field_error_t(req, field, "A maximum of 50 assessors can be provided at once", &[]).await;
    }
    if assessee_pairs.len() > 50 {
        return root_field_error_t(req, field, "A maximum of 50 assessees can be provided at once", &[]).await;
    }

    let assessors: Vec<i64> = assessor_pairs.iter().map(|(_, id)| id.unwrap_or(0)).collect();
    let assessees: Vec<i64> = assessee_pairs.iter().map(|(_, id)| id.unwrap_or(0)).collect();
    let pairs: Vec<(i64, i64)> = if reciprocal {
        vec![(assessors[0], assessees[0]), (assessees[0], assessors[0])]
    } else if applies_to_assessor {
        assessees.iter().map(|&s| (assessors[0], s)).collect()
    } else {
        assessors.iter().map(|&s| (s, assessees[0])).collect()
    };

    let ContextObj::Course(course) = ctx else { unreachable!() };
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    let only_overrides = asg.only_visible_to_overrides == Some(true);

    let mut planned: Vec<(i64, i64, Option<wdb::ExistingAllocationRule>)> = Vec::with_capacity(pairs.len());
    let mut alloc_errors: Vec<Value> = Vec::new();
    for &(assessor, assessee) in &pairs {
        let existing = wdb::find_matching_allocation_rule(pool, asg.id, assessor, assessee, must_review, review_permitted)
            .await
            .map_err(db_err)?;
        let existing_id = existing.as_ref().map(|r| r.id);
        let ar_s = assessor.to_string();
        let ae_s = assessee.to_string();

        if !wdb::student_eligible_for_allocation(pool, course.id, asg.id, only_overrides, assessor)
            .await
            .map_err(db_err)?
        {
            let msg = crate::i18n::t_inferred(
                &locale,
                "assessor (%{assessor_id}) must be a student assigned to this assignment",
                &[("assessor_id", ar_s.as_str())],
            );
            alloc_errors.push(json!({"message": msg, "attribute": "assessor_id", "attributeId": ar_s}));
        }
        if !wdb::student_has_active_enrollment(pool, course.id, assessor).await.map_err(db_err)? {
            let msg = crate::i18n::t_inferred(
                &locale,
                "assessor (%{assessor_id}) must have an active enrollment in the course",
                &[("assessor_id", ar_s.as_str())],
            );
            alloc_errors.push(json!({"message": msg, "attribute": "assessor_id", "attributeId": ar_s}));
        }
        if !wdb::student_eligible_for_allocation(pool, course.id, asg.id, only_overrides, assessee)
            .await
            .map_err(db_err)?
        {
            let msg = crate::i18n::t_inferred(
                &locale,
                "assessee (%{assessee_id}) must be a student with visibility to this assignment",
                &[("assessee_id", ae_s.as_str())],
            );
            alloc_errors.push(json!({"message": msg, "attribute": "assessee_id", "attributeId": ae_s}));
        }
        if !wdb::student_has_active_enrollment(pool, course.id, assessee).await.map_err(db_err)? {
            let msg = crate::i18n::t_inferred(
                &locale,
                "assessee (%{assessee_id}) must have an active enrollment in the course",
                &[("assessee_id", ae_s.as_str())],
            );
            alloc_errors.push(json!({"message": msg, "attribute": "assessee_id", "attributeId": ae_s}));
        }
        if assessor == assessee {
            let msg = crate::i18n::t_inferred(
                &locale,
                "assessee (%{assessee_id}) cannot be the same as the assessor",
                &[("assessee_id", ae_s.as_str())],
            );
            alloc_errors.push(json!({"message": msg, "attribute": "assessee_id", "attributeId": ae_s}));
        }
        if let Some(conflict) =
            wdb::find_conflicting_allocation_rule(pool, asg.id, assessor, assessee, existing_id)
                .await
                .map_err(db_err)?
        {
            let ar_name = wdb::user_name(pool, assessor).await.map_err(db_err)?.unwrap_or_default();
            let ae_name = wdb::user_name(pool, assessee).await.map_err(db_err)?.unwrap_or_default();
            let rule_text = match (conflict.review_permitted, conflict.applies_to_assessor) {
                (true, true) => crate::i18n::t_inferred(&locale, "%{assessor_name} will review %{assessee_name}", &[("assessor_name", ar_name.as_str()), ("assessee_name", ae_name.as_str())]),
                (true, false) => crate::i18n::t_inferred(&locale, "%{assessee_name} will be reviewed by %{assessor_name}", &[("assessor_name", ar_name.as_str()), ("assessee_name", ae_name.as_str())]),
                (false, true) => crate::i18n::t_inferred(&locale, "%{assessor_name} will not review %{assessee_name}", &[("assessor_name", ar_name.as_str()), ("assessee_name", ae_name.as_str())]),
                (false, false) => crate::i18n::t_inferred(&locale, "%{assessee_name} will not be reviewed by %{assessor_name}", &[("assessor_name", ar_name.as_str()), ("assessee_name", ae_name.as_str())]),
            };
            let enforcement = crate::i18n::t_inferred(&locale, if conflict.must_review { "strict" } else { "flexible" }, &[]);
            let msg = crate::i18n::t_inferred(
                &locale,
                "This rule conflicts with rule \"%{rule_text}\" (%{enforcement})",
                &[("rule_text", rule_text.as_str()), ("enforcement", enforcement.as_str())],
            );
            let (attr, aid_str) = if applies_to_assessor { ("assessee_id", ae_s.as_str()) } else { ("assessor_id", ar_s.as_str()) };
            alloc_errors.push(json!({"message": msg, "attribute": attr, "attributeId": aid_str}));
        }
        if !review_permitted && wdb::has_completed_peer_review(pool, asg.id, assessor, assessee).await.map_err(db_err)? {
            let ar_name = wdb::user_name(pool, assessor).await.map_err(db_err)?.unwrap_or_default();
            let ae_name = wdb::user_name(pool, assessee).await.map_err(db_err)?.unwrap_or_default();
            let msg = crate::i18n::t_inferred(
                &locale,
                "This rule conflicts with completed peer review. %{assessor_name} has already reviewed %{assessee_name}",
                &[("assessor_name", ar_name.as_str()), ("assessee_name", ae_name.as_str())],
            );
            alloc_errors.push(json!({"message": msg, "attribute": "assessee_id", "attributeId": ae_s}));
        }
        planned.push((assessor, assessee, existing));
    }

    if !alloc_errors.is_empty() {
        let mut body = Map::new();
        body.insert("allocationRules".into(), Value::Null);
        body.insert("allocationErrors".into(), Value::Array(alloc_errors));
        let mut data = Map::new();
        data.insert(field.into(), Value::Object(body));
        return Ok(req.call.json(data_response(data)));
    }

    let root = asg.root_account_id.unwrap_or(course.root_account_id);
    let mut rules = Vec::with_capacity(planned.len());
    for (assessor, assessee, existing) in planned {
        let id = match existing {
            Some(ex) => {
                if ex.applies_to_assessor != applies_to_assessor {
                    wdb::update_allocation_rule_applies(pool, ex.id, applies_to_assessor, now)
                        .await
                        .map_err(db_err)?;
                }
                ex.id
            }
            None => wdb::insert_allocation_rule(
                pool, root, course.id, asg.id, assessor, assessee, must_review, review_permitted, applies_to_assessor, now,
            )
            .await
            .map_err(db_err)?,
        };
        let ar_name = wdb::user_name(pool, assessor).await.map_err(db_err)?;
        let ae_name = wdb::user_name(pool, assessee).await.map_err(db_err)?;
        rules.push(json!({
            "_id": id.to_string(),
            "assessor": {"_id": assessor.to_string(), "name": ar_name},
            "assessee": {"_id": assessee.to_string(), "name": ae_name},
            "mustReview": must_review,
            "reviewPermitted": review_permitted,
            "appliesToAssessor": applies_to_assessor,
        }));
    }
    let mut body = Map::new();
    body.insert("allocationRules".into(), Value::Array(rules));
    body.insert("allocationErrors".into(), Value::Null);
    let mut data = Map::new();
    data.insert(field.into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}

// ---- InboxUpdateSubmissionsReadState ----

/// `Mutations::UpdateSubmissionsReadState`: handles 0, 1, or N submissions,
/// missing/unauthorized errors, and both student and instructor read/unread.
async fn submissions_read_state(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let Some(read) = super::helpers::var_bool(v, "read") else {
        return super::variables::required_variable(req, "read");
    };
    let pairs = match prepared_id_list_for(req, "updateSubmissionsReadState", v.get("submissionIds"), "Submission") {
        Err(res) => return res,
        Ok(p) => p,
    };
    let req_ids: Vec<i64> = pairs.iter().filter_map(|(_, id)| *id).collect();
    let subs = wdb::submissions_for_read_state(pool, &req_ids).await.map_err(db_err)?;
    let found_ids: std::collections::HashSet<String> = subs.iter().map(|s| s.id.to_string()).collect();

    let mut errors: Vec<Value> = Vec::new();
    let mut err_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (raw_str, _) in &pairs {
        if !found_ids.contains(raw_str) && err_seen.insert(raw_str.clone()) {
            errors.push(json!({
                "attribute": raw_str,
                "message": "Unable to find Submission",
                "__typename": "ValidationError",
            }));
        }
    }

    let mut ok_subs: Vec<Value> = Vec::new();
    if !subs.is_empty() {
        let course_ids: Vec<CourseId> = {
            let mut cs: Vec<i64> = subs.iter().map(|s| s.course_id).collect();
            cs.sort_unstable();
            cs.dedup();
            cs.into_iter().map(CourseId).collect()
        };
        let scope = GroupScope { users: vec![UserId(req.user_id)], courses: course_ids, ..Default::default() };
        let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let cw = CourseworkScope {
            submissions: subs.iter().map(|s| s.id).collect(),
            assignments: subs.iter().map(|s| s.assignment_id).collect(),
            ..Default::default()
        };
        coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let readable: std::collections::HashMap<i64, bool> = flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                subs.iter()
                    .map(|s| {
                        let ok = facts
                            .coursework
                            .submissions
                            .get(&s.id)
                            .is_some_and(|sf| p.grants(sf, Some(UserId(req.user_id)), "read"));
                        (s.id, ok)
                    })
                    .collect()
            })
            .await
            .map_err(db_err)?;

        let state = if read { "read" } else { "unread" };
        let mut authed_subs: Vec<&wdb::SubmissionReadRow> = Vec::new();
        for s in &subs {
            if !readable.get(&s.id).copied().unwrap_or(false) {
                let sid_s = s.id.to_string();
                if err_seen.insert(sid_s.clone()) {
                    errors.push(json!({
                        "attribute": sid_s,
                        "message": "Not authorized to read Submission",
                        "__typename": "ValidationError",
                    }));
                }
                continue;
            }
            canvas_db::submissions_rows::update_stream_item_instances_read_state(pool, s.id, req.user_id, state)
                .await
                .map_err(db_err)?;
            // `Mutations::UpdateSubmissionsReadState` passes `:read` / `:unread` (Ruby Symbol) to
            // `ContentParticipation.participate`, so `workflow_state == "unread"` is false -> offset 0
            // for new `:unread` rows, while marking read still decrements posted submissions.
            let content_posted = if read {
                if s.post_manually { s.posted_at.is_some() } else { true }
            } else {
                false
            };
            let root = s.assignment_root_account_id.unwrap_or(req.call.ctx.domain_root_account.id);
            canvas_db::submissions_rows::participate_submission(
                pool, s.id, s.course_id, req.user_id, root, "grade", state, content_posted, now,
            )
            .await
            .map_err(db_err)?;
            authed_subs.push(s);
        }
        for s in authed_subs {
            let states = wdb::submission_participation_states(pool, s.id, req.user_id)
                .await
                .map_err(db_err)?;
            let read_state = if states.is_empty() {
                state
            } else if states.iter().any(|st| st == "unread") {
                "unread"
            } else {
                "read"
            };
            ok_subs.push(json!({"_id": s.id.to_string(), "readState": read_state, "__typename": "Submission"}));
        }
    }

    let mut body = Map::new();
    body.insert(
        "submissions".into(),
        if ok_subs.is_empty() { Value::Null } else { Value::Array(ok_subs) },
    );
    body.insert(
        "errors".into(),
        if errors.is_empty() { Value::Null } else { Value::Array(errors) },
    );
    body.insert("__typename".into(), Value::String("UpdateSubmissionsReadStatePayload".into()));
    let mut data = Map::new();
    data.insert("updateSubmissionsReadState".into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}

// ---- UpdateDiscussionTopic with an assignment ----

/// A graded topic's `assignment` input, checked and shaped for
/// `update_api_assignment` (`Mutations::UpdateAssignment#prepare_input_params!`
/// after `set_discussion_assignment_association`).
pub(super) struct GradedTopicPlan {
    pub assignment: wdb::TopicAssignment,
    pub params: Map<String, Value>,
    /// the topic's message, which its early save makes the description
    description: Option<String>,
    checkpointed: bool,
    /// checkpoints given for a topic without them: the creator service runs
    pub converting: bool,
    /// the topic's group set after its save, which overrides validate against
    group_category: Option<i64>,
}

/// `prepare_dates!` passes the coerced DateTime to REST as an ISO string,
/// without subseconds.
fn graded_iso(v: Option<&Value>) -> Value {
    super::helpers::opt_iso8601(date_time_input(v))
}

/// AssignmentBase calls the ID parser directly. A malformed encoding
/// raises a field error, but a different type raises InvalidIDError.
/// Do this before the REST write, only for the graded mutation paths.
pub(super) fn prepare_assignment(
    req: &GqlRequest,
    input: &Map<String, Value>,
    field: &str,
) -> Result<Map<String, Value>, Outcome> {
    let decode = |v: &mut Value, kind: &str| -> Result<(), Outcome> {
        if v.is_null() {
            return Ok(());
        }
        let raw = super::helpers::id_text(v);
        match prepare_relay_or_legacy_id(&raw, kind) {
            Prepared::Id(s) => *v = Value::String(s),
            Prepared::WrongType => return Err(Err(Fallback::raised(
                "GraphQLHelpers::InvalidIDError", format!("expected an id for {kind}"),
            ))),
            Prepared::InvalidInput => return Err(super::helpers::path_invalid_input(req, &[field], &raw)),
        }
        Ok(())
    };
    let mut input = input.clone();
    if let Some(value) = input.get_mut("assignmentOverrides").filter(|v| !v.is_null()) {
        let mut rows = super::helpers::list_items(Some(value)).to_vec();
        rows.retain(|row| !row.is_null());
        for row in &mut rows {
            for (key, kind) in [("id", "AssignmentOverride"), ("groupId", "Group")] {
                if let Some(v) = row.get_mut(key).filter(|v| !v.as_str().is_some_and(|s| s.trim().is_empty())) {
                    decode(v, kind)?;
                }
            }
            if let Some(ids) = row.get_mut("studentIds").filter(|v| !v.is_null()) {
                let mut items = super::helpers::list_items(Some(ids)).to_vec();
                for v in &mut items {
                    decode(v, "User")?;
                }
                *ids = Value::Array(items);
            }
        }
        *value = Value::Array(rows);
    }
    if let Some(v) = input.get_mut("assignmentGroupId") {
        decode(v, "AssignmentGroup")?;
    }
    Ok(input)
}

/// Graded IDs have already been prepared. Ungraded overrides go
/// directly to the batch API.
fn override_params(o: &Value) -> Value {
    let Value::Object(m) = o else { return Value::Null };
    let mut out = Map::new();
    for (k, v) in m {
        let key = match k.as_str() {
            "id" => {
                if v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()) {
                    continue;
                }
                "id"
            }
            "dueAt" => "due_at",
            "lockAt" => "lock_at",
            "unlockAt" => "unlock_at",
            "unassignItem" => "unassign_item",
            "groupId" => "group_id",
            "courseSectionId" | "sectionId" => {
                if v.is_null() {
                    if !out.contains_key("course_section_id") {
                        out.insert("course_section_id".into(), Value::Null);
                    }
                    continue;
                }
                "course_section_id"
            }
            "courseId" => "course_id",
            "studentIds" => "student_ids",
            "noopId" => "noop_id",
            "title" => "title",
            _ => continue,
        };
        let v = match (key, v) {
            ("student_ids", v) if !v.is_null() => Value::Array(
                super::helpers::list_items(Some(v)).iter().map(|id| match id {
                    Value::Number(n) => Value::String(n.to_string()),
                    other => other.clone(),
                }).collect(),
            ),
            ("due_at" | "lock_at" | "unlock_at", v) => graded_iso(Some(v)),
            (_, Value::Number(n)) => Value::String(n.to_string()),
            (_, v) => v.clone(),
        };
        out.insert(key.into(), v);
    }
    Value::Object(out)
}

/// `Mutations::AssignmentBase#prepare_input_params!` for an `AssignmentCreate`
/// or `AssignmentUpdate` input, as API params.
fn map_assignment_input(input: &Map<String, Value>, create: bool) -> Map<String, Value> {
    let mut ap = Map::new();
    for (k, v) in input {
        match k.as_str() {
            // `CreateAssignment`'s own keys: the course is the topic's, the name its title
            "courseId" if create => {}
            "name" if create => {
                ap.insert("name".into(), v.clone());
            }
            // The topic mutation handles removal and checkpoint creation.
            "setAssignment" | "forCheckpoints" => {}
            // `update_api_assignment` only reads it for a new record
            "secureParams" | "intraReviews" => {}
            "abGuid" => {
                ap.insert("ab_guid".into(), v.clone());
            }
            // The discussion owns the category. The mutation checks for a
            // conflicting assignment category before removing this key.
            "groupCategoryId" => {}
            "suppressAssignment" => {
                ap.insert("suppress_from_gradebook".into(), v.clone());
            }
            "assetProcessors" if v.is_null() => {}
            "assetProcessors" => {
                ap.insert("asset_processors".into(), Value::Array(super::helpers::list_items(Some(v)).to_vec()));
            }
            "peerReviews" => match v {
                Value::Null => {
                    ap.insert("peer_reviews".into(), Value::Null);
                }
                Value::Object(pr) => {
                    let keys = [
                        ("enabled", "peer_reviews"),
                        ("count", "peer_review_count"),
                        ("anonymousReviews", "anonymous_peer_reviews"),
                        ("automaticReviews", "automatic_peer_reviews"),
                    ];
                    for (gk, rk) in keys {
                        // `present?`: false and nil are skipped
                        match pr.get(gk) {
                            None | Some(Value::Null) | Some(Value::Bool(false)) => {}
                            Some(x) => {
                                ap.insert(rk.into(), x.clone());
                            }
                        }
                    }
                    for (gk, rk) in [
                        ("intraReviews", "intra_group_peer_reviews"),
                        ("submissionRequired", "peer_review_submission_required"),
                        ("acrossSections", "peer_review_across_sections"),
                    ] {
                        if let Some(x) = pr.get(gk) {
                            ap.insert(rk.into(), x.clone());
                        }
                    }
                    ap.insert("peer_reviews_assign_at".into(), graded_iso(pr.get("dueAt")));
                }
                // GraphQL has already validated the nested input object.
                _ => continue,
            },
            "assignmentGroupId" => {
                ap.insert("assignment_group_id".into(), v.clone());
            }
            "assignmentOverrides" => {
                // `overrides = [] if !overrides && assignment_params.key?(:assignment_overrides)`
                let v = Value::Array(
                    super::helpers::list_items(Some(v)).iter().map(override_params).collect(),
                );
                ap.insert("assignment_overrides".into(), v);
            }
            "dueAt" | "lockAt" | "unlockAt" => {
                let key = match k.as_str() {
                    "dueAt" => "due_at",
                    "lockAt" => "lock_at",
                    _ => "unlock_at",
                };
                ap.insert(key.into(), graded_iso(Some(v)));
            }
            "postToSis" => {
                ap.insert("post_to_sis".into(), v.clone());
            }
            "gradingType" => {
                ap.insert("grading_type".into(), v.clone());
            }
            "importantDates" => {
                ap.insert("important_dates".into(), v.clone());
            }
            "onlyVisibleToOverrides" => {
                ap.insert("only_visible_to_overrides".into(), v.clone());
            }
            "gradingStandardId" => {
                let v = match v {
                    Value::Number(n) => Value::String(n.to_string()),
                    other => other.clone(),
                };
                ap.insert("grading_standard_id".into(), v);
            }
            "pointsPossible" => {
                ap.insert("points_possible".into(), v.clone());
            }
            // Unknown input fields are rejected by the schema coercer.
            _ => continue,
        }
    }
    ap
}

/// Check the input and shape the API params, before anything is written.
pub(super) async fn plan_graded_topic(
    req: &GqlRequest,
    input: Option<&Map<String, Value>>,
    assignment_id: i64,
    title: &str,
    message: Option<&str>,
    checkpointed: bool,
    deleting_checkpoints: bool,
    group_category: Option<i64>,
    published: bool,
) -> Result<GradedTopicPlan, Fallback> {
    let grouped = group_category.is_some();
    let pool = req.call.ctx.app.db.default_pool();
    let fb = |r: &'static str| Fallback(r);
    let assignment = wdb::topic_assignment(pool, assignment_id)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateDiscussionTopic assignment type"))?;
    // checkpoints on an unchecked assignment convert it (`DiscussionCheckpointCreatorService`)
    let converting = checkpointed && !assignment.has_sub_assignments;
    if (input.is_some() && assignment.has_sub_assignments && !checkpointed && !deleting_checkpoints)
        || (deleting_checkpoints && (checkpointed || !assignment.has_sub_assignments))
        || assignment.workflow_state == "deleted"
    {
        return Err(fb("graphql: UpdateDiscussionTopic assignment state"));
    }
    let mut ap = input.map(|v| map_assignment_input(v, false)).unwrap_or_default();
    // `set_discussion_assignment_association`
    ap.insert("published".into(), Value::Bool(published));
    ap.insert("name".into(), Value::String(title.to_string()));
    if input.is_some() && !grouped && !assignment.has_submitted_submissions {
        ap.insert("group_category_id".into(), Value::Null);
    }
    let mut params = Map::new();
    params.insert("assignment".into(), Value::Object(ap));
    let checkpointed = assignment.has_sub_assignments;
    Ok(GradedTopicPlan { assignment, params, description: message.map(str::to_string), checkpointed, converting, group_category })
}

/// `CreateAssignment(input: assignment, submittable: topic)`: API params for
/// the create (the topic's sync save then publishes it with the topic).
pub(super) fn plan_graded_create(
    input: &Map<String, Value>,
    published: bool,
    for_checkpoints: bool,
) -> Result<Map<String, Value>, Fallback> {
    let mut ap = map_assignment_input(input, true);
    if for_checkpoints {
        // a checkpointed parent has no points of its own until they aggregate
        ap.insert("points_possible".into(), json!(0));
    }
    ap.insert("submission_types".into(), json!(["discussion_topic"]));
    ap.insert("published".into(), Value::Bool(published));
    let mut params = Map::new();
    params.insert("assignment".into(), Value::Object(ap));
    Ok(params)
}

/// `create_api_assignment` through the ported REST create.
pub(super) async fn run_graded_create(
    req: &GqlRequest,
    params: Map<String, Value>,
    course_id: i64,
    description: Option<String>,
    for_checkpoints: bool,
    deferred_refreshes: usize,
) -> Result<super::ops_w12_inbox::RestResult, Fallback> {
    super::ops_w12_inbox::rest_call(req, params, |call| {
        crate::routes::assignments::create_for_topic(call, course_id, description, for_checkpoints, deferred_refreshes)
    })
    .await
}

/// `update_api_assignment` through the ported REST update.
pub(super) async fn run_graded_update(req: &GqlRequest, plan: &GradedTopicPlan, topic_id: i64) -> Result<super::ops_w12_inbox::RestResult, Fallback> {
    let (course_id, asg_id) = (plan.assignment.context_id, plan.assignment.id);
    let early_save = req.variables.contains_key("groupCategoryId")
        || !req.variables.get("assignment").is_some_and(Value::is_object);
    super::ops_w12_inbox::rest_call(req, plan.params.clone(), |call| {
        crate::routes::assignments::update_for_topic(
            call, course_id, asg_id, topic_id, plan.description.clone(), plan.checkpointed, plan.group_category, early_save,
        )
    })
    .await
}

/// The payload's `assignment` (`Types::AssignmentType` fields the edit page
/// selects); the user-dependent ones come from the API JSON.
pub(super) async fn graded_topic_assignment_json(
    req: &GqlRequest,
    asg_id: i64,
    api: &Value,
    checkpoints_enabled: bool,
    with_grading_standard: bool,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let a = wdb::topic_assignment(pool, asg_id)
        .await
        .map_err(Fallback::after_write)?
        .ok_or(Fallback::AFTER_WRITE)?;
    let api_bool = |k: &str| api.get(k).and_then(Value::as_bool);
    // The REST serializer only includes unpublishable for managers.
    // GraphQL calls Assignment#can_unpublish? for every viewer.
    let can_unpublish = match api_bool("unpublishable") {
        Some(can) => can,
        None => !canvas_db::assignments_store::assignment_has_student_submissions(pool, asg_id)
            .await.map_err(Fallback::after_write)?
            && !canvas_db::assignments_store::assignment_subs_have_student_submissions(pool, asg_id)
                .await.map_err(Fallback::after_write)?,
    };
    let description = match a.description.as_deref() {
        None => Value::Null,
        Some(d) if d.trim().is_empty() => Value::Null,
        Some(d) => {
            let location = format!("assignment_{asg_id}");
            let c = crate::user_content::Content {
                ctx_type: "Course",
                ctx_id: a.context_id,
                media_ctx: Some(("courses", a.context_id)),
                location: Some(&location),
                viewer: Some(req.user_id),
                is_public: false,
            };
            Value::String(crate::user_content::rewrite(&req.call, d, &c).await?)
        }
    };
    let iso = |t: Option<NaiveDateTime>| super::helpers::opt_iso8601(t);
    let sis_id = if a.sis_source_id.is_some() {
        let (read, manage) = super::ops_reads::course_rights_pair(req, a.context_id, "read_sis", "manage_sis").await?;
        a.sis_source_id.filter(|_| read || manage)
    } else {
        None
    };
    let grading_standard = a
        .grading_standard_id
        .map_or(Value::Null, |g| json!({"_id": g.to_string(), "__typename": "GradingStandard"}));
    let mut out = json!({
        "_id": asg_id.to_string(),
        "name": a.title,
        "pointsPossible": a.points_possible,
        "gradingType": a.grading_type,
        "importantDates": a.important_dates,
        "assignmentGroupId": a.assignment_group_id.map(|g| g.to_string()),
        "canDuplicate": api["can_duplicate"],
        "canUnpublish": can_unpublish,
        "courseId": a.context_id.to_string(),
        "description": description,
        // The mutation returns the assignment as seen by its editor. A
        // student-specific override does not change the teacher's due date.
        "dueAt": iso(a.due_at),
        "groupCategoryId": a.group_category_id,
        "id": encode_relay_id("Assignment", asg_id),
        "published": a.workflow_state == "published",
        "restrictQuantitativeData": api_bool("restrict_quantitative_data").unwrap_or(false),
        "sisId": sis_id,
        "state": a.workflow_state,
        "suppressAssignment": a.suppress_assignment,
        "peerReviews": {
            "automaticReviews": a.automatic_peer_reviews,
            "count": a.peer_review_count,
            "dueAt": iso(a.peer_reviews_due_at),
            "enabled": a.peer_reviews,
            "__typename": "PeerReviews",
        },
        "checkpoints": if checkpoints_enabled {
            let list = wdb::ordered_checkpoints(pool, asg_id).await.map_err(db_err)?;
            let mut due = Vec::new();
            for c in &list {
                let ovs = wdb::checkpoint_due_overrides(pool, c.id).await.map_err(db_err)?;
                due.push(admin_overridden_due_at(c.due_at, &ovs));
            }
            Value::Array(
                list.into_iter()
                    .zip(due)
                    .map(|(c, due_at)| {
                        json!({
                            "dueAt": iso(due_at),
                            "name": c.title,
                            "onlyVisibleToOverrides": c.only_visible_to_overrides,
                            "pointsPossible": c.points_possible,
                            "tag": c.sub_assignment_tag,
                            "__typename": "Checkpoint",
                        })
                    })
                    .collect(),
            )
        } else {
            Value::Null
        },
    });
    if with_grading_standard {
        out["gradingStandard"] = grading_standard;
    }
    out["__typename"] = json!("Assignment");
    Ok(out)
}

// ---- UpdateDiscussionTopic removing the assignment (`setAssignment: false`) ----

/// `set_discussion_assignment_association` with `set_assignment: false`: the
/// topic's early save syncs, `assignment.destroy`, then `UpdateAssignment`
/// still applies the input (including any override batch) to the deleted row.
pub(crate) struct GradedRemovePlan {
    points_before: Option<f64>,
    changes: Map<String, Value>,
    asg_id: i64,
    dates: Option<RemovedAssignmentDates>,
    course_id: i64,
    group_id: Option<i64>,
    root_account_id: Option<i64>,
    pre: canvas_db::assignment_versions::AssignmentAttrs,
    /// `DiscussionCheckpointDeleterService` runs before the destroy
    pub checkpointed: bool,
    override_plan: Option<crate::routes::assignments::PreparedOverrideSync>,
    pub(super) override_errors: Option<Value>,
}

/// UpdateAssignment still assigns the dates after DiscussionTopic has
/// destroyed its assignment. The earlier sync and destroy versions keep
/// the original dates.
struct RemovedAssignmentDates {
    due: Option<NaiveDateTime>,
    unlock: Option<NaiveDateTime>,
    lock: Option<NaiveDateTime>,
    all_day: bool,
    all_day_date: Option<chrono::NaiveDate>,
    only_visible: bool,
    zone_name: Option<String>,
    zone: crate::routes::calendar::tz::CalTz,
}

pub(crate) async fn plan_graded_remove(
    call: &crate::api::Call,
    input: &Map<String, Value>,
    assignment_id: i64,
    topic_id: i64,
) -> Result<GradedRemovePlan, Fallback> {
    use canvas_core::yaml::Value as Y;
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    let fb = |r: &'static str| Fallback(r);
    let a = wdb::topic_assignment(pool, assignment_id)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateDiscussionTopic remove assignment type"))?;
    if a.workflow_state == "deleted" {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment state"));
    }
    let checkpointed = a.has_sub_assignments;
    let mut rest = input.clone();
    rest.remove("setAssignment");
    let ap = map_assignment_input(&rest, false);
    let has_ov_batch = !checkpointed && ap.contains_key("assignment_overrides");
    let remove_blocked = if has_ov_batch {
        wdb::assignment_remove_blockers_besides_overrides(pool, assignment_id).await.map_err(db_err)?
    } else {
        wdb::assignment_remove_blockers(pool, assignment_id).await.map_err(db_err)?
    };
    if remove_blocked
        || canvas_db::assignments_store::assignment_has_submittables_besides(pool, assignment_id, topic_id, checkpointed)
            .await
            .map_err(db_err)?
    {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment cascade"));
    }
    let slm_blocked = if checkpointed {
        if wdb::topic_has_entries(pool, topic_id).await.map_err(db_err)? {
            return Err(fb("graphql: UpdateDiscussionTopic remove checkpoints with replies"));
        }
        crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, a.context_id).await?;
        wdb::slm_blockers_besides_checkpoints(pool, a.context_id, assignment_id).await.map_err(db_err)?
    } else {
        canvas_db::modules_rows::module_slm_blockers(pool, a.context_id, &[assignment_id]).await.map_err(db_err)?
    };
    if slm_blocked {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment SLM edge case"));
    }
    let pre = av::load_attrs(pool, assignment_id).await?;
    let Some(asg_meta) = canvas_db::assignments_store::find_active_assignment_meta(pool, a.context_id, assignment_id)
        .await.map_err(db_err)?
    else {
        return Err(fb("graphql: UpdateDiscussionTopic remove assignment state"));
    };
    let dates = if ["due_at", "unlock_at", "lock_at", "only_visible_to_overrides"].iter().any(|k| ap.contains_key(*k)) {
        use crate::routes::assignments::{self, api_crud};
        let (zone, name) = assignments::assignment_zone(call).await?;
        let assigned = |key: &str, current, fancy| {
            let input = ap.get(key).map_or(current, |v| date_time_input(Some(v)));
            api_crud::assigned_date(&zone, input, current, fancy)
        };
        let due = assigned("due_at", asg_meta.due_at, true);
        let unlock = assigned("unlock_at", asg_meta.unlock_at, false);
        let lock = assigned("lock_at", asg_meta.lock_at, true);
        let (all_day, all_day_date) = assignments::all_day_interpretation(
            due.map(|t| zone.utc_to_local(t)), asg_meta.due_at.map(|t| zone.utc_to_local(t)),
            asg_meta.all_day, asg_meta.all_day_date,
        );
        let only_visible = ap.get("only_visible_to_overrides").and_then(Value::as_bool)
            .unwrap_or(asg_meta.only_visible_to_overrides);
        let zone_name = (ap.contains_key("due_at") && due.is_some()).then_some(name);
        Some(RemovedAssignmentDates { due, unlock, lock, all_day, all_day_date, only_visible, zone_name, zone })
    } else {
        None
    };
    let invalid_dates = dates.as_ref().is_some_and(|d| {
        crate::routes::assignments::api_crud::due_outside_availability(d.due, d.unlock, d.lock)
    });
    for (k, v) in &ap {
        let ok = match k.as_str() {
            "points_possible" => v.as_f64().is_some_and(|n| n >= 0.0),
            "grading_type" => matches!(v.as_str(), Some("points" | "percent" | "pass_fail" | "letter_grade" | "gpa_scale")),
            "assignment_group_id" => v.as_str().and_then(|s| s.parse::<i64>().ok()) == a.assignment_group_id,
            "post_to_sis" | "important_dates" => v.is_boolean(),
            "due_at" | "lock_at" | "unlock_at" | "only_visible_to_overrides" => true,
            "suppress_from_gradebook" => v.as_bool().unwrap_or(false) == a.suppress_assignment,
            "grading_standard_id" => v.is_null() && matches!(pre.get(k), Some(Y::Nil)),
            "peer_reviews" => v.is_null() && !a.peer_reviews,
            "asset_processors" => v.as_array().is_some_and(Vec::is_empty),
            "assignment_overrides" => v.is_array() && (!checkpointed || v.as_array().is_some_and(Vec::is_empty)),
            _ => false,
        };
        if !ok || invalid_dates {
            return Err(fb("graphql: UpdateDiscussionTopic remove assignment with changes"));
        }
    }
    let (override_plan, override_errors, root_account_id) = if has_ov_batch {
        let me = call.ctx.login.as_ref().ok_or(Fallback::UNAUTHORIZED)?.user.id;
        let sec_ids = canvas_db::assignments_store::active_course_section_ids(pool, a.context_id)
            .await
            .map_err(db_err)?;
        let scope = canvas_policy::enrollment_facts::GroupScope {
            users: vec![canvas_policy::ids::UserId(me)],
            courses: vec![canvas_policy::ids::CourseId(a.context_id)],
            course_sections: sec_ids,
            ..Default::default()
        };
        let mut perm = crate::routes::assignments::CwPerm::load(
            call,
            &scope,
            &canvas_policy::coursework_facts::CourseworkScope::default(),
        )
        .await?;
        let mut ov_map = Map::new();
        ov_map.insert("assignment_overrides".into(), ap.get("assignment_overrides").cloned().unwrap_or(Value::Array(vec![])));
        let ov_params = crate::api::Params::from_query("").with_json(ov_map);
        let plan = crate::routes::assignments::prepare_sync_assignment_overrides(
            pool,
            a.context_id,
            &asg_meta,
            asg_meta.group_category_id,
            false,
            ov_params.value("assignment_overrides"),
            &mut perm,
            me,
            &crate::routes::assignments::ZoneNow::of(&call.ctx).await?,
        )
        .await?;
        match plan {
            Ok(plan) => (Some(plan), None, asg_meta.root_account_id),
            Err(errors) => (None, Some(errors), asg_meta.root_account_id),
        }
    } else {
        (None, None, None)
    };
    Ok(GradedRemovePlan {
        override_errors,
        points_before: a.points_possible,
        changes: ap,
        dates,
        asg_id: assignment_id,
        course_id: a.context_id,
        group_id: a.assignment_group_id,
        root_account_id,
        pre,
        checkpointed,
        override_plan,
    })
}

/// The mutation returns the reloaded, deleted assignment.
pub(super) async fn removed_assignment_json(req: &GqlRequest, plan: &GradedRemovePlan, checkpoints_enabled: bool) -> Result<Value, Fallback> {
    let api = json!({"can_duplicate": true, "restrict_quantitative_data": false});
    graded_topic_assignment_json(req, plan.asg_id, &api, checkpoints_enabled, false).await
}

/// `update_assignment_version`: GraphQL's `UpdateAssignment` saves the
/// deleted row again (and applies any override batch to it); REST's
/// `apply_assignment_parameters` does not.
pub(crate) async fn finish_graded_remove(
    call: &crate::api::Call,
    plan: &GradedRemovePlan,
    topic_id: i64,
    root_account_id: i64,
    title: &str,
    message: Option<&str>,
    update_assignment_version: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::Value as Y;
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    // On validation failure Rails only destroyed the assignment.
    // The topic's unlink and sync are still dirty in memory.
    if plan.override_errors.is_none() {
        wdb::unlink_topic_assignment(pool, topic_id).await.map_err(db_err)?;
        wdb::sync_removed_topic_assignment(pool, plan.asg_id, title, message, now).await.map_err(db_err)?;
        let mut synced = plan.pre.clone();
        let mut changed = false;
        for (k, v) in [("title", Y::Str(title.to_string())), ("description", message.map_or(Y::Nil, |m| Y::Str(m.to_string())))] {
            if synced.get(k) != Some(&v) {
                changed = true;
                synced.set(k, v);
            }
        }
        if changed {
            synced.set("updated_at", av::yaml_time(now));
            av::insert_version_now(pool, plan.asg_id, &synced.version_yaml(&[]), now).await.map_err(db_err)?;
        }
    }
    // the deleter runs after the topic's sync save
    if plan.checkpointed {
        crate::routes::assignments::checkpoints::delete_discussion_checkpoints(
            call,
            plan.course_id,
            root_account_id,
            plan.asg_id,
            topic_id,
            &[],
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }
    crate::routes::assignments::destroy_assignment_saves(
        call,
        plan.course_id,
        root_account_id,
        plan.asg_id,
        plan.group_id,
        &[],
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    if !update_assignment_version {
        return Ok(());
    }
    // `UpdateAssignment`'s save of the deleted row
    let changes = &plan.changes;
    if ["points_possible", "grading_type", "important_dates", "post_to_sis"].iter().any(|k| changes.contains_key(*k)) {
        wdb::removed_assignment_grading(
            pool, plan.asg_id, changes.get("points_possible").and_then(Value::as_f64),
            changes.get("grading_type").and_then(Value::as_str),
            changes.get("important_dates").and_then(Value::as_bool),
            changes.get("post_to_sis").and_then(Value::as_bool),
        ).await.map_err(db_err)?;
    }
    if changes.get("points_possible").and_then(Value::as_f64).is_some_and(|n| Some(n) != plan.points_before) {
        crate::routes::assignments::api_crud::points_changed_on_destroy(
            call, plan.course_id, plan.asg_id, plan.points_before, now,
        ).await.map_err(Fallback::after_write)?;
    }
    if let Some(dates) = &plan.dates {
        use crate::routes::assignments::micros;
        canvas_db::assignments_store::update_assignment_dates_only(
            pool, plan.asg_id, dates.due.map(micros), dates.unlock.map(micros), dates.lock.map(micros),
            dates.all_day, dates.all_day_date, dates.only_visible, now,
        ).await.map_err(Fallback::after_write)?;
        if let Some(zone) = &dates.zone_name {
            canvas_db::assignments_store::set_assignment_time_zone_edited(pool, plan.asg_id, zone)
                .await.map_err(Fallback::after_write)?;
        }
    }
    let mut post = av::load_attrs(pool, plan.asg_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if let Some(dates) = &plan.dates {
        for (k, v) in crate::routes::assignments::api_crud::precise_times(&[
            ("due_at", dates.due), ("unlock_at", dates.unlock), ("lock_at", dates.lock),
        ]) {
            post.set(k, v);
        }
        post.in_zone(&dates.zone.iana, |t| dates.zone.utc_to_local(t));
    }
    av::insert_version_now(pool, plan.asg_id, &post.version_yaml(&["only_visible_to_overrides", "due_at"]), now)
        .await
        .map_err(db_err)?;
    canvas_db::assignments_store::touch_assignment_group_of(pool, plan.asg_id, now)
        .await
        .map_err(db_err)?;
    if let Some(ov_plan) = &plan.override_plan {
        if ov_plan.affected_count() > 0 {
            let pre_overrides = av::override_stamps(pool, plan.asg_id).await.map_err(db_err)?;
            let version = av::max_version_number(pool, "Assignment", plan.asg_id).await.map_err(db_err)?;
            crate::routes::assignments::apply_sync_assignment_overrides(
                pool,
                root_account_id,
                plan.asg_id,
                version,
                plan.root_account_id,
                ov_plan,
                now,
            )
            .await?;
            for (id, stamp) in av::override_stamps(pool, plan.asg_id).await.map_err(db_err)? {
                let before = pre_overrides.iter().find(|(pid, _)| *pid == id);
                if before.is_some_and(|(_, s)| *s == stamp) {
                    continue;
                }
                canvas_db::assignments_store::set_override_assignment_version(pool, id, version)
                    .await
                    .map_err(db_err)?;
                let attrs = av::load_override_attrs(pool, id)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                let body = if before.is_none() {
                    attrs.new_record_version_yaml()
                } else {
                    let adhoc = matches!(attrs.get("set_type"), Some(Y::Str(t)) if t == "ADHOC");
                    let mut lead = vec!["assignment_id", "workflow_state", "assignment_version", "quiz_id"];
                    if !adhoc && !matches!(attrs.get("set_id"), None | Some(Y::Nil)) {
                        lead.push("title");
                    }
                    attrs.version_yaml(&lead)
                };
                let mut tx = pool.begin().await.map_err(db_err)?;
                av::insert_typed_version(&mut tx, "AssignmentOverride", id, &body, av::OVERRIDE_KEEP, now)
                    .await
                    .map_err(db_err)?;
                tx.commit().await.map_err(db_err)?;
            }
        }
    }
    Ok(())
}

// ---- UpdateDiscussionTopic ungraded overrides ----

/// DiscussionBase#update_ungraded_discussion runs after the topic save.
/// The date-details writer already writes AssignmentOverride versions.
pub(super) async fn apply_ungraded_overrides(
    req: &GqlRequest,
    course_id: i64,
    topic_id: i64,
    overrides: &[Value],
) -> Result<Option<axum::response::Response>, Fallback> {
    let call = overrides_call(req, overrides)?;
    let response = crate::routes::assignments::update_discussion_overrides(call, course_id, topic_id).await?;
    override_error(req, response).await
}

// write-safety: validate_only returns before the first date or override write.
pub(super) async fn validate_ungraded_overrides(
    req: &GqlRequest, course_id: i64, topic_id: i64, overrides: &[Value],
) -> Result<Option<axum::response::Response>, Fallback> {
    let call = overrides_call(req, overrides)?;
    let response = crate::routes::assignments::validate_discussion_overrides(call, course_id, topic_id).await?;
    override_error(req, response).await
}

async fn override_error(
    req: &GqlRequest, response: axum::response::Response,
) -> Result<Option<axum::response::Response>, Fallback> {
    let status = response.status();
    if status.is_success() {
        return Ok(None);
    }
    if status != axum::http::StatusCode::UNPROCESSABLE_ENTITY {
        return Ok(Some(response));
    }
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.map_err(Fallback::after_write)?;
    let body: Value = serde_json::from_slice(&bytes).map_err(Fallback::after_write)?;
    let mut errors = Vec::new();
    match &body["errors"] {
        Value::Array(list) => {
            for entry in list {
                let message = entry.get("message").unwrap_or(entry);
                errors.push(json!({"field": null, "message": message, "error_code": message}));
            }
        }
        Value::Object(map) => {
            for (key, entries) in map {
                for error in entries.as_array().into_iter().flatten() {
                    errors.push(json!({"field": key, "message": error["message"], "error_code": error["type"]}));
                }
            }
        }
        _ => return Ok(Some(req.call.error(ApiError::Json(status, body)))),
    }
    Ok(Some(req.call.error(ApiError::Json(status, json!({"errors": errors})))))
}

/// A Call carrying `assignment_overrides` shaped like the date details API's.
fn overrides_call(req: &GqlRequest, overrides: &[Value]) -> Result<crate::api::Call, Fallback> {
    let list = overrides.iter().map(override_params).collect();
    let mut params = Map::new();
    params.insert("assignment_overrides".into(), Value::Array(list));
    Ok(crate::api::Call {
        ctx: req.call.ctx.clone(),
        params: crate::api::Params::from_query("").with_json(params),
        enc: crate::api::Encoding::default(),
        origin: req.call.origin.clone(),
    })
}

/// CreateDiscussionTopic's `update_ungraded_discussion`, checked before the insert.
pub(super) async fn check_create_ungraded_overrides(
    req: &GqlRequest,
    course_id: i64,
    overrides: &[Value],
) -> Result<Option<Value>, Fallback> {
    let call = overrides_call(req, overrides)?;
    crate::routes::assignments::check_new_topic_overrides(&call, course_id).await
}

// ---- Discussion checkpoints ----

/// Both mutations declare `[DiscussionCheckpoints!]`. The schema coercer
/// has checked required fields, integer bounds, enum labels and object keys.
/// Lists still accept a single input object or student ID.
pub(super) async fn parse_checkpoints(
    req: &GqlRequest,
    items: &[Value],
    course_id: i64,
    parent: Option<i64>,
    creating: bool,
) -> Result<Vec<crate::routes::assignments::checkpoints::CheckpointInput>, Outcome> {
    use canvas_db::checkpoint_writes as cdb;
    let pool = req.call.ctx.app.db.default_pool();
    let field = if creating { "createDiscussionTopic" } else { "updateDiscussionTopic" };
    use super::helpers::{id_text, list_items};
    use crate::routes::assignments::checkpoints::{CheckpointInput, CheckpointOverride, REPLY_TO_ENTRY, REPLY_TO_TOPIC};

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let tag = match item["checkpointLabel"].as_str() {
            Some(REPLY_TO_ENTRY) => REPLY_TO_ENTRY,
            Some(REPLY_TO_TOPIC) => REPLY_TO_TOPIC,
            _ => unreachable!("DiscussionCheckpoints.checkpointLabel was schema-validated"),
        };
        let mut everyone = None;
        let mut course_date = None;
        let mut overrides = Vec::new();
        for d in list_items(item.get("dates")) {
            let due_at = date_time_input(d.get("dueAt"));
            let unlock_at = date_time_input(d.get("unlockAt"));
            let lock_at = date_time_input(d.get("lockAt"));
            if d["type"] == "everyone" {
                everyone.get_or_insert((due_at, unlock_at, lock_at));
                continue;
            }
            let id = d["id"].as_i64();
            let mut kind = d["setType"].as_str().map(str::to_owned);
            if kind.is_none() && let Some(oid) = id {
                // DateOverrideCommonService looks up the override through
                // this checkpoint. A newly created one has no prior rows.
                if let Some(parent_id) = parent
                    && let Some(cp) = cdb::checkpoint_pair(pool, parent_id, tag).await.map_err(|e| Err(super::raised::db_err(e)))?
                    && let Some(row) = cdb::override_dates(pool, oid).await.map_err(|e| Err(super::raised::db_err(e)))?
                    && row.assignment_id == Some(cp.id)
                {
                    kind = row.set_type;
                } else {
                    return Err(root_field_error(req, field, if creating { "Not found" } else { "not found" }));
                }
            }
            let set_type = match kind.as_deref() {
                Some("ADHOC") => "ADHOC",
                Some("CourseSection") => "CourseSection",
                Some("Course") => {
                    course_date.get_or_insert((due_at, unlock_at, lock_at));
                    "Course"
                }
                Some("Group") => "Group",
                _ if creating => return Err(root_field_error(req, field, "set_type is required, but was not provided")),
                _ => return Err(Err(Fallback::raised(
                    "Checkpoints::SetTypeRequiredError",
                    "set_type is required, but was not provided".into(),
                ))),
            };
            // all_students.where(id: desired_student_ids) uses AR integer
            // casting rather than the GraphQL Relay ID prepare proc.
            let student_ids: Vec<_> = list_items(d.get("studentIds"))
                .iter()
                .map(|v| super::ops_wave7::ruby_integer_cast(&id_text(v)).unwrap_or(crate::api::find::NO_ROW))
                .collect();
            if creating && set_type == "ADHOC" && student_ids.is_empty() {
                return Err(root_field_error(req, field, "student_ids is required, but was not provided"));
            }
            let set_id = d["setId"].as_i64();
            if creating && set_type == "CourseSection" {
                let Some(sid) = set_id else {
                    return Err(root_field_error(req, field, "set_id is required, but was not provided"));
                };
                if cdb::active_section_name(pool, course_id, sid).await.map_err(|e| Err(super::raised::db_err(e)))?.is_none() {
                    return Err(root_field_error(req, field, "Not found"));
                }
            }
            overrides.push(CheckpointOverride {
                // DateOverrideCreatorService only reads an id to infer set_type.
                id: if creating { None } else { id },
                set_type,
                set_id,
                student_ids,
                due_at,
                unlock_at,
                lock_at,
                unassign_item: false,
                absent: ["dueAt", "unlockAt", "lockAt"].map(|key| d.get(key).is_none()),
            });
        }
        // DiscussionCheckpointCommonService#everyone_date
        let only_visible = everyone.is_none() && !overrides.is_empty();
        let (due_at, unlock_at, lock_at) = course_date.or(everyone).unwrap_or_default();
        let replies = item["repliesRequired"].as_i64();
        let replies_required = replies.unwrap_or(1) as i32;
        // The updater propagates RecordInvalid out of the mutation's
        // transaction. The creator rescues it inside the transaction.
        if !creating && tag == REPLY_TO_ENTRY && !matches!(replies, Some(1..=10)) {
            let error = |message: &str, code: &str| json!({
                "field": "reply_to_entry_required_count",
                "message": message,
                "error_code": code
            });
            let mut errors = match replies {
                None => vec![error("can't be blank", "blank"), error("is not a number", "not_a_number")],
                Some(n) if n < 0 => vec![error("must be greater than or equal to 0", "greater_than_or_equal_to")],
                Some(0) => vec![],
                _ => vec![error("must be less than or equal to 10", "less_than_or_equal_to")],
            };
            if replies == Some(0) {
                errors.push(error("must be greater than 0", "greater_than"));
            }
            return Err(Ok(req.call.error(crate::api::ApiError::Json(
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": errors }),
            ))));
        }
        out.push(CheckpointInput {
            tag,
            points_possible: item["pointsPossible"].as_f64(),
            due_at,
            unlock_at,
            lock_at,
            replies_required,
            only_visible,
            overrides,
        });
    }
    Ok(out)
}

/// `AssignmentOverrideApplicator.overridden_due_at` for a teacher, who sees
/// every override: an ADHOC one wins, then one without a due date, then the
/// latest; the checkpoint's own date when none applies or it unassigns.
fn admin_overridden_due_at(own: Option<NaiveDateTime>, overrides: &[(bool, Option<NaiveDateTime>, bool)]) -> Option<NaiveDateTime> {
    let selected = overrides
        .iter()
        .find(|o| o.0)
        .or_else(|| overrides.iter().find(|o| o.1.is_none()))
        .or_else(|| overrides.iter().max_by_key(|o| o.1));
    match selected {
        Some((_, due, false)) => *due,
        _ => own,
    }
}
