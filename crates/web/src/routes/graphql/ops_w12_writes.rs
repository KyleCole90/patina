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
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::routes::outcomes_rubrics::common::{ContextObj, Perm, scope_for_context};

use super::doc::doc_hash;
use super::helpers::{
    IdArg, data_response, encode_relay_id, field_invalid_input, id_arg, parse_relay_or_legacy_id, root_field_error,
};
use super::{GqlRequest, Outcome};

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
    matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == name)
}

/// `current_user.preferences[:inbox_labels] = labels; current_user.save!`
async fn inbox_label(req: &GqlRequest, create: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let names: Vec<String> = match req.variables.get("names") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or(Fallback("graphql: inbox label names"))?,
        _ => return Err(Fallback("graphql: inbox label names")),
    };
    let raw = ordb::user_preferences(pool, req.user_id).await.map_err(db_err)?;
    let mut prefs: Vec<(Yaml, Yaml)> = match raw.as_deref().filter(|s| !s.trim().is_empty()) {
        None => Vec::new(),
        Some(r) => match crate::api::raised::yaml(r)? {
            Yaml::Hash(h) => h,
            Yaml::Nil => Vec::new(),
            _ => return Err(Fallback("graphql: user preferences yaml")),
        },
    };
    let mut labels: Vec<String> = match prefs.iter().find(|(k, _)| sym_key(k, "inbox_labels")) {
        None | Some((_, Yaml::Nil)) => Vec::new(),
        Some((_, Yaml::Array(items))) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or(Fallback("graphql: inbox labels yaml"))?,
        Some(_) => return Err(Fallback("graphql: inbox labels yaml")),
    };
    for name in &names {
        let exists = labels.contains(name);
        if name.trim().is_empty() || exists == create {
            return Err(Fallback("graphql: inbox label validation error"));
        }
        if create {
            labels.push(name.clone());
        } else {
            labels.retain(|l| l != name);
        }
    }
    let value = Yaml::Array(labels.iter().cloned().map(Yaml::Str).collect());
    match prefs.iter_mut().find(|(k, _)| sym_key(k, "inbox_labels")) {
        Some((_, v)) => *v = value,
        None => prefs.push((Yaml::Symbol("inbox_labels".into()), value)),
    }
    let now = req.call.ctx.clock.now_naive();
    owrites::update_user_preferences(pool, req.user_id, &yaml::encode(&Yaml::Hash(prefs)), now)
        .await
        .map_err(db_err)?;
    let (field, typename) = if create {
        ("createUserInboxLabel", "CreateUserInboxLabelPayload")
    } else {
        ("deleteUserInboxLabel", "DeleteUserInboxLabelPayload")
    };
    let mut body = Map::new();
    body.insert("errors".into(), Value::Null);
    body.insert("inboxLabels".into(), json!(labels));
    body.insert("__typename".into(), Value::String(typename.into()));
    let mut data = Map::new();
    data.insert(field.into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}


fn parse_id(raw: Option<&Value>, ty: &str) -> Result<Option<i64>, Fallback> {
    let s = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(_) => return Err(Fallback("graphql: SetOverrideScore bad id")),
    };
    parse_relay_or_legacy_id(&s, ty)
        .map(Some)
        .map_err(|_| Fallback("graphql: SetOverrideScore bad id"))
}

/// An `ID` argument with `relay_or_legacy_id_prepare_func(ty)`: `Ok(None)`
/// when absent, `Err(Ok(..))` for Rails' `Invalid input` on the field, and
/// `Ok(Some(IdArg::Null))` for an id of another type (the prepare's
/// `ExecutionError` is what the resolver then looks up).
fn prepared_id(req: &GqlRequest, raw: Option<&Value>, ty: &str) -> Result<Option<IdArg>, Outcome> {
    let s = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(_) => return Err(Err(Fallback("graphql: SetOverrideScore id type"))),
    };
    match id_arg(&s, ty) {
        Some(IdArg::InvalidInput) => Err(field_invalid_input(&req.raw_query, "setOverrideScore", &s)
            .map(|b| req.call.json(b))
            .ok_or(Fallback("graphql: error location"))),
        Some(a) => Ok(Some(a)),
        None => Err(Err(Fallback("graphql: SetOverrideScore id decodes to a non-numeric id"))),
    }
}

async fn set_override_score(req: &GqlRequest) -> Outcome {
    let input = req
        .variables
        .get("input")
        .and_then(Value::as_object)
        .ok_or(Fallback("graphql: SetOverrideScore missing input"))?;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let not_found = || root_field_error(req, "setOverrideScore", "not found");
    let enrollment = match prepared_id(req, input.get("enrollmentId"), "Enrollment") {
        Err(res) => return res,
        Ok(a) => a,
    };
    let grading_period = match prepared_id(req, input.get("gradingPeriodId"), "GradingPeriod") {
        Err(res) => return res,
        Ok(a) => a,
    };
    let grading_period_id = match grading_period {
        None => None,
        Some(IdArg::Id(id)) => Some(id),
        Some(_) => return Err(Fallback("graphql: SetOverrideScore gradingPeriodId of another type")),
    };
    // `Enrollment.active.find` of the prepare's error, or of nothing
    let enrollment_id = match enrollment {
        Some(IdArg::Id(id)) => id,
        Some(_) => return not_found(),
        None => return Err(Fallback("graphql: SetOverrideScore without enrollmentId")),
    };
    let override_score = match input.get("overrideScore") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(n.as_f64().ok_or(Fallback("graphql: SetOverrideScore score"))?),
        Some(_) => return Err(Fallback("graphql: SetOverrideScore score")),
    };

    // `RecordNotFound` and `verify_authorized_action!` raise "not found"
    let Some(requested) = wdb::active_enrollment(pool, enrollment_id).await.map_err(db_err)? else {
        return not_found();
    };
    if requested.enrollment_type != "StudentEnrollment" {
        return Err(Fallback("graphql: SetOverrideScore non-student enrollment"));
    }
    let course = ordb::find_course(pool, requested.course_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: SetOverrideScore not found"))?;
    let (account_id, root_account_id, grading_standard_id) =
        wdb::course_grading_facts(pool, course.id)
            .await
            .map_err(db_err)?
            .ok_or(Fallback("graphql: SetOverrideScore not found"))?;
    // `Course#score_to_grade` (override_grade in the audit record): the
    // default scheme for `grading_standard_id = 0`, nil with no scheme.
    let default_scheme = match grading_standard_id {
        Some(0) => true,
        None if !wdb::account_chain_has_grading_standard(pool, account_id)
            .await
            .map_err(db_err)? =>
        {
            false
        }
        _ => return Err(Fallback("graphql: SetOverrideScore custom grading scheme")),
    };
    let to_grade = |score: Option<f64>| -> Option<String> {
        let scheme: Vec<(String, f64)> = gcr::DEFAULT_GRADING_SCHEME
            .iter()
            .map(|(n, v)| ((*n).to_string(), *v))
            .collect();
        score.filter(|_| default_scheme).and_then(|s| gcr::score_to_grade(&scheme, false, 1.0, s))
    };
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_grades").await? {
        return not_found();
    }

    let ids = wdb::active_student_enrollment_ids(pool, requested.course_id, requested.user_id)
        .await
        .map_err(db_err)?;
    // Load every score first: a missing one raises "not found", which rolls
    // back the scores Rails updated before it.
    let mut scores = Vec::with_capacity(ids.len());
    for id in &ids {
        let Some(score) = wdb::find_score(pool, *id, grading_period_id).await.map_err(db_err)? else {
            return not_found();
        };
        if score.root_account_id.is_none() {
            return Err(Fallback("graphql: SetOverrideScore score root account"));
        }
        scores.push((*id, score));
    }
    let mut result = Value::Null;
    for (id, score) in &scores {
        if score.override_score != override_score {
            wdb::set_override_score(pool, score.id, override_score, now).await.map_err(db_err)?;
            if *id == requested.id {
                let created_at = chrono::DateTime::from_timestamp(now.and_utc().timestamp(), 0)
                    .map(|d| d.naive_utc())
                    .unwrap_or(now);
                wdb::insert_override_grade_change(
                    pool,
                    account_id,
                    root_account_id,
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
            result = json!({
                "customGradeStatusId": score.custom_grade_status_id.map(|v| v.to_string()),
                "overrideScore": override_score,
                "__typename": "Grades",
            });
        }
    }
    let mut body = Map::new();
    body.insert("grades".into(), result);
    body.insert("__typename".into(), Value::String("SetOverrideScorePayload".into()));
    let mut data = Map::new();
    data.insert("setOverrideScore".into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}

// ---- PostAssignmentGrades ----

/// `Mutations::PostAssignmentGrades` for a whole-assignment post by a teacher
/// or TA who sees every section: a `Progress` and its `Progress::Work` job
/// (`assignment.post_submissions`), which Rails' job worker runs.
async fn post_assignment_grades(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    if matches!(v.get("gradedOnly"), Some(Value::Bool(true))) {
        return Err(Fallback("graphql: PostAssignmentGrades graded only"));
    }
    let aid = parse_id(v.get("assignmentId"), "Assignment")?
        .ok_or(Fallback("graphql: PostAssignmentGrades bad id"))?;
    // `RecordNotFound` and `verify_authorized_action!(assignment, :grade)`
    let not_found = || root_field_error(req, "postAssignmentGrades", "not found");
    let Some(asg) = wdb::assignment_brief(pool, aid).await.map_err(db_err)? else {
        return not_found();
    };
    if asg.assignment_type != "Assignment" || asg.context_type != "Course" {
        return Err(Fallback("graphql: PostAssignmentGrades assignment type"));
    }
    let Some(course) = ordb::find_course(pool, asg.context_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: PostAssignmentGrades missing course"));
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
    let ContextObj::Course(course) = ctx else { unreachable!() };
    if !wdb::full_visibility_instructor(pool, course.id, req.user_id).await.map_err(db_err)? {
        return Err(Fallback("graphql: PostAssignmentGrades visibility"));
    }
    let ctx = ContextObj::Course(course);
    let ContextObj::Course(course) = ctx else { unreachable!() };
    let ids = wdb::postable_submission_ids(pool, asg.id, course.id).await.map_err(db_err)?;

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
                (sym("graded_only"), RubyValue::Bool(false)),
                (sym("section_names"), RubyValue::Nil),
            ]),
        ),
        ("skip_content_participation_refresh".to_string(), RubyValue::Bool(false)),
    ];
    ruby::progress_process_job(
        &mut conn,
        &progress,
        ruby::Target::ActiveRecord { class: "Assignment".into(), id: asg.id },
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
    let fb = |r: &'static str| Fallback(r);
    let sid = parse_id(v.get("submissionId"), "Submission")?.ok_or(fb("graphql: UpdateSubmissionScore bad id"))?;
    let score = match v.get("score") {
        Some(Value::Number(n)) if n.is_i64() => n.as_i64().unwrap_or(0) as f64,
        _ => return Err(fb("graphql: UpdateSubmissionScore score")),
    };
    let t = wdb::score_target(pool, sid)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateSubmissionScore not found"))?;
    // `can_grade_symbolic_status`: every branch but `:success` falls back
    if t.moderated_grading && t.grades_published_at.is_none() {
        return Err(fb("graphql: UpdateSubmissionScore moderation"));
    }
    if t.sub_state == "deleted" || t.asg_state != "published" || t.grading_period_id.is_some() {
        return Err(fb("graphql: UpdateSubmissionScore cannot grade"));
    }
    if !matches!(t.asg_type.as_str(), "Assignment" | "SubAssignment") {
        return Err(fb("graphql: UpdateSubmissionScore assignment type"));
    }
    let course = ordb::find_course(pool, t.course_id)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateSubmissionScore not found"))?;
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_grades").await? {
        return Err(fb("graphql: UpdateSubmissionScore not authorized"));
    }
    let env = super::flag_env(&req.call).await?;
    let acct = canvas_flags::Target::account(&env, t.account_id)
        .await
        .map_err(db_err)?;
    let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
    let (_, post_manually) = wdb::assignment_due_and_post_manually(pool, t.assignment_id)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateSubmissionScore not found"))?;
    sgrading::update_submission_score(pool, sid, score, post_manually, checkpoints, "MISSING", now)
        .await
        .map_err(|_| fb("graphql: UpdateSubmissionScore save"))?;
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
        .ok_or(fb("graphql: UpdateSubmissionScore vanished"))?;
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

/// `Mutations::CreateAllocationRule`, non-reciprocal rules between active
/// students on an assignment everyone sees, with no existing rule for the pair.
async fn create_allocation_rule(req: &GqlRequest) -> Outcome {
    let input = req
        .variables
        .get("input")
        .and_then(Value::as_object)
        .ok_or(Fallback("graphql: CreateAllocationRule missing input"))?;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let flag = |k: &str, d: bool| match input.get(k) {
        None | Some(Value::Null) => Ok(d),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(Fallback("graphql: CreateAllocationRule bool arg")),
    };
    let must_review = flag("mustReview", true)?;
    let review_permitted = flag("reviewPermitted", true)?;
    let applies_to_assessor = flag("appliesToAssessor", true)?;
    if flag("reciprocal", false)? || !review_permitted {
        return Err(Fallback("graphql: CreateAllocationRule reciprocal or prohibited"));
    }
    let ids = |k: &str| -> Result<Vec<i64>, Fallback> {
        match input.get(k) {
            Some(Value::Array(items)) => items.iter().map(|i| parse_id(Some(i), "User")?.ok_or(Fallback("graphql: CreateAllocationRule ids"))).collect(),
            _ => Err(Fallback("graphql: CreateAllocationRule ids")),
        }
    };
    let assessors = ids("assessorIds")?;
    let assessees = ids("assesseeIds")?;
    let (target, subjects) = if applies_to_assessor { (&assessors, &assessees) } else { (&assessees, &assessors) };
    if target.len() != 1 || subjects.is_empty() || subjects.len() > 50 {
        return Err(Fallback("graphql: CreateAllocationRule id validation"));
    }
    let aid = parse_id(input.get("assignmentId"), "Assignment")?
        .ok_or(Fallback("graphql: CreateAllocationRule bad id"))?;
    let asg = wdb::assignment_brief(pool, aid)
        .await
        .map_err(db_err)?
        .filter(|a| a.assignment_type == "Assignment" && a.workflow_state != "deleted" && a.context_type == "Course")
        .ok_or(Fallback("graphql: CreateAllocationRule not found"))?;
    if asg.only_visible_to_overrides == Some(true) {
        return Err(Fallback("graphql: CreateAllocationRule differentiated assignment"));
    }
    let course = ordb::find_course(pool, asg.context_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: CreateAllocationRule not found"))?;
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.course_feature_enabled(asg.context_id, "peer_review_allocation_and_grading").await? {
        return Err(Fallback("graphql: CreateAllocationRule feature flag"));
    }
    if !perm.context_grants(&ctx, me, "manage_assignments_add").await? {
        // `verify_authorized_action!(assignment, :create)`
        return root_field_error(req, "createAllocationRule", "not found");
    }
    let ContextObj::Course(course) = ctx else { unreachable!() };
    let mut pairs = Vec::new();
    for &s in subjects.iter() {
        let (assessor, assessee) = if applies_to_assessor { (target[0], s) } else { (s, target[0]) };
        if assessor == assessee
            || !wdb::participating_student(pool, course.id, assessor).await.map_err(db_err)?
            || !wdb::participating_student(pool, course.id, assessee).await.map_err(db_err)?
            || wdb::allocation_conflict(pool, asg.id, assessor, assessee).await.map_err(db_err)?
        {
            return Err(Fallback("graphql: CreateAllocationRule validation error"));
        }
        pairs.push((assessor, assessee));
    }
    let root = asg.root_account_id.unwrap_or(course.root_account_id);
    let mut rules = Vec::with_capacity(pairs.len());
    for (assessor, assessee) in pairs {
        let id = wdb::insert_allocation_rule(
            pool, root, course.id, asg.id, assessor, assessee, must_review, review_permitted, applies_to_assessor, now,
        )
        .await
        .map_err(db_err)?;
        let name = |u: i64| async move { wdb::user_name(pool, u).await.map_err(db_err) };
        rules.push(json!({
            "_id": id.to_string(),
            "assessor": {"_id": assessor.to_string(), "name": name(assessor).await?},
            "assessee": {"_id": assessee.to_string(), "name": name(assessee).await?},
            "mustReview": must_review,
            "reviewPermitted": review_permitted,
            "appliesToAssessor": applies_to_assessor,
        }));
    }
    let mut body = Map::new();
    body.insert("allocationRules".into(), Value::Array(rules));
    body.insert("allocationErrors".into(), Value::Null);
    let mut data = Map::new();
    data.insert("createAllocationRule".into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}

// ---- InboxUpdateSubmissionsReadState ----

/// `Mutations::UpdateSubmissionsReadState` for one submission the current
/// user owns (`grants_right?(:read)`), through the ported `change_read_state`.
async fn submissions_read_state(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let read = match v.get("read") {
        Some(Value::Bool(b)) => *b,
        _ => return Err(Fallback("graphql: UpdateSubmissionsReadState read arg")),
    };
    let ids = match v.get("submissionIds") {
        Some(Value::Array(items)) if items.len() == 1 => parse_id(items.first(), "Submission")?
            .ok_or(Fallback("graphql: UpdateSubmissionsReadState bad id"))?,
        _ => return Err(Fallback("graphql: UpdateSubmissionsReadState not one submission")),
    };
    let sub = sgrading::load_submission_by_id(pool, ids)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: UpdateSubmissionsReadState not found"))?;
    let asg = wdb::assignment_brief(pool, sub.assignment_id)
        .await
        .map_err(db_err)?
        .filter(|a| a.workflow_state == "published" && a.context_type == "Course")
        .ok_or(Fallback("graphql: UpdateSubmissionsReadState assignment state"))?;
    // `grants_right?(:read)`: the owner, or a teacher/TA who sees every section.
    // A non-owner marking unread changes their ContentParticipationCount
    // differently in the ported helper; Rails handles that.
    if sub.user_id != req.user_id && !read {
        return Err(Fallback("graphql: UpdateSubmissionsReadState instructor unread"));
    }
    if sub.user_id != req.user_id
        && !wdb::full_visibility_instructor(pool, asg.context_id, req.user_id).await.map_err(db_err)?
    {
        return Err(Fallback("graphql: UpdateSubmissionsReadState other user's submission"));
    }
    let state = if read { "read" } else { "unread" };
    crate::routes::submissions::read_state::apply_change_read_state(
        &req.call,
        asg.context_id,
        asg.id,
        sub.id,
        req.user_id,
        req.call.ctx.domain_root_account.id,
        state,
    )
    .await?;
    // `Submission#read_state(user)`: any unread content item keeps it unread.
    let states = wdb::submission_participation_states(pool, sub.id, req.user_id)
        .await
        .map_err(db_err)?;
    let read_state = if states.is_empty() {
        state
    } else if states.iter().any(|s| s == "unread") {
        "unread"
    } else {
        "read"
    };
    let mut body = Map::new();
    body.insert(
        "submissions".into(),
        json!([{"_id": sub.id.to_string(), "readState": read_state, "__typename": "Submission"}]),
    );
    body.insert("errors".into(), Value::Null);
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
    /// the assignment input's `lockAt` / `unlockAt`, which the topic takes
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    /// the topic's message, which its early save makes the description
    description: Option<String>,
    checkpointed: bool,
    /// checkpoints given for a topic without them: the creator service runs
    pub converting: bool,
    /// the topic's group set after its save, which overrides validate against
    group_category: Option<i64>,
}

fn graded_dt(v: Option<&Value>) -> Result<Option<NaiveDateTime>, Fallback> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => chrono::DateTime::parse_from_rfc3339(s)
            .map(|d| Some(d.naive_utc()))
            .map_err(|_| Fallback("graphql: UpdateDiscussionTopic assignment date")),
        Some(_) => Err(Fallback("graphql: UpdateDiscussionTopic assignment date")),
    }
}

/// `GraphQL DateTime` -> `iso8601` string, as `prepare_dates!` passes it on.
fn graded_iso(v: Option<&Value>) -> Result<Value, Fallback> {
    Ok(match graded_dt(v)? {
        Some(t) => Value::String(t.and_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        None => Value::Null,
    })
}

fn graded_override(o: &Value) -> Result<Value, Fallback> {
    let fb = Fallback("graphql: UpdateDiscussionTopic assignment override");
    let Value::Object(m) = o else { return Err(fb) };
    let mut out = Map::new();
    for (k, v) in m {
        let key = match k.as_str() {
            "id" => {
                if !v.is_null() {
                    return Err(Fallback("graphql: UpdateDiscussionTopic existing override id"));
                }
                continue;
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
            _ => return Err(fb),
        };
        let v = match (key, v) {
            ("due_at" | "lock_at" | "unlock_at", v) => graded_iso(Some(v))?,
            (_, Value::Number(n)) => Value::String(n.to_string()),
            (_, v) => v.clone(),
        };
        out.insert(key.into(), v);
    }
    Ok(Value::Object(out))
}

/// `Mutations::AssignmentBase#prepare_input_params!` for an `AssignmentCreate`
/// or `AssignmentUpdate` input, as API params; anything unported falls back.
fn map_assignment_input(input: &Map<String, Value>, create: bool, existing_suppress: bool) -> Result<Map<String, Value>, Fallback> {
    map_assignment_input_with(input, create, existing_suppress, false)
}

/// [`map_assignment_input`]; `for_checkpoints` accepts `forCheckpoints: true`.
fn map_assignment_input_with(
    input: &Map<String, Value>,
    create: bool,
    existing_suppress: bool,
    for_checkpoints: bool,
) -> Result<Map<String, Value>, Fallback> {
    let fb = |r: &'static str| Fallback(r);
    let mut ap = Map::new();
    for (k, v) in input {
        match k.as_str() {
            // `CreateAssignment`'s own keys: the course is the topic's, the name its title
            "courseId" if create => {}
            "name" if create => {
                ap.insert("name".into(), v.clone());
            }
            "setAssignment" if !create => {
                if !matches!(v, Value::Bool(true) | Value::Null) {
                    return Err(fb("graphql: UpdateDiscussionTopic remove assignment"));
                }
            }
            "forCheckpoints" => {
                if !matches!(v, Value::Bool(false) | Value::Null) && !(for_checkpoints && matches!(v, Value::Bool(true))) {
                    return Err(fb("graphql: UpdateDiscussionTopic checkpoints"));
                }
            }
            // `update_api_assignment` only reads it for a new record
            "secureParams" => {}
            // `suppress_assignment` isn't in the ported update
            "suppressAssignment" => {
                if v.as_bool().unwrap_or(false) != existing_suppress {
                    return Err(fb("graphql: UpdateDiscussionTopic suppressAssignment"));
                }
            }
            "assetProcessors" => {
                if !matches!(v, Value::Array(a) if a.is_empty()) {
                    return Err(fb("graphql: UpdateDiscussionTopic asset processors"));
                }
                ap.insert("asset_processors".into(), v.clone());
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
                    ap.insert("peer_reviews_assign_at".into(), graded_iso(pr.get("dueAt"))?);
                    if pr.keys().any(|k| {
                        !matches!(
                            k.as_str(),
                            "enabled" | "count" | "anonymousReviews" | "automaticReviews" | "intraReviews"
                                | "submissionRequired" | "acrossSections" | "dueAt"
                        )
                    }) {
                        return Err(fb("graphql: UpdateDiscussionTopic peer review input"));
                    }
                }
                _ => return Err(fb("graphql: UpdateDiscussionTopic peer review input")),
            },
            "assignmentGroupId" => {
                let v = match v {
                    Value::String(s) => Value::String(
                        parse_relay_or_legacy_id(s, "AssignmentGroup")
                            .map_err(|_| fb("graphql: UpdateDiscussionTopic assignment group id"))?
                            .to_string(),
                    ),
                    Value::Null => Value::Null,
                    _ => return Err(fb("graphql: UpdateDiscussionTopic assignment group id")),
                };
                ap.insert("assignment_group_id".into(), v);
            }
            "assignmentOverrides" => {
                // `overrides = [] if !overrides && assignment_params.key?(:assignment_overrides)`
                let v = match v {
                    Value::Null => Value::Array(vec![]),
                    Value::Array(a) if a.is_empty() => Value::Array(vec![]),
                    Value::Array(a) => Value::Array(a.iter().map(graded_override).collect::<Result<_, _>>()?),
                    _ => return Err(fb("graphql: UpdateDiscussionTopic assignment override")),
                };
                ap.insert("assignment_overrides".into(), v);
            }
            "dueAt" | "lockAt" | "unlockAt" => {
                let key = match k.as_str() {
                    "dueAt" => "due_at",
                    "lockAt" => "lock_at",
                    _ => "unlock_at",
                };
                ap.insert(key.into(), graded_iso(Some(v))?);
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
            _ => return Err(fb("graphql: UpdateDiscussionTopic assignment input")),
        }
    }
    Ok(ap)
}

/// Check the input and shape the API params, before anything is written.
pub(super) async fn plan_graded_topic(
    req: &GqlRequest,
    input: &Map<String, Value>,
    assignment_id: i64,
    title: &str,
    message: Option<&str>,
    checkpointed: bool,
    deleting_checkpoints: bool,
    group_category: Option<i64>,
) -> Result<GradedTopicPlan, Fallback> {
    let grouped = group_category.is_some();
    let pool = req.call.ctx.app.db.default_pool();
    let fb = |r: &'static str| Fallback(r);
    let assignment = wdb::topic_assignment(pool, assignment_id)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateDiscussionTopic assignment type"))?;
    if assignment.sis_source_id.is_some() {
        return Err(fb("graphql: UpdateDiscussionTopic sis id"));
    }
    // checkpoints on an unchecked assignment convert it (`DiscussionCheckpointCreatorService`)
    let converting = checkpointed && !assignment.has_sub_assignments;
    if (assignment.has_sub_assignments && !checkpointed && !deleting_checkpoints)
        || (deleting_checkpoints && (checkpointed || !assignment.has_sub_assignments))
        || assignment.workflow_state == "deleted"
    {
        return Err(fb("graphql: UpdateDiscussionTopic assignment state"));
    }
    let mut ap = map_assignment_input_with(input, false, assignment.suppress_assignment, checkpointed)?;
    // `set_discussion_assignment_association`
    ap.insert("published".into(), Value::Bool(true));
    ap.insert("name".into(), Value::String(title.to_string()));
    if !grouped && !assignment.has_submitted_submissions {
        ap.insert("group_category_id".into(), Value::Null);
    }
    let lock_at = graded_dt(input.get("lockAt"))?;
    let unlock_at = graded_dt(input.get("unlockAt"))?;
    let mut params = Map::new();
    params.insert("assignment".into(), Value::Object(ap));
    let checkpointed = assignment.has_sub_assignments;
    Ok(GradedTopicPlan { assignment, params, lock_at, unlock_at, description: message.map(str::to_string), checkpointed, converting, group_category })
}

/// `CreateAssignment(input: assignment, submittable: topic)`: API params for
/// the create (the topic's sync save then publishes it with the topic).
pub(super) fn plan_graded_create(
    input: &Map<String, Value>,
    course_id: i64,
    published: bool,
    for_checkpoints: bool,
) -> Result<(Map<String, Value>, Option<NaiveDateTime>, Option<NaiveDateTime>), Fallback> {
    let fb = |r: &'static str| Fallback(r);
    match input.get("courseId") {
        Some(Value::String(c)) if parse_relay_or_legacy_id(c, "Course").ok() == Some(course_id) => {}
        _ => return Err(fb("graphql: CreateDiscussionTopic assignment course")),
    }
    let mut ap = map_assignment_input_with(input, true, false, for_checkpoints)?;
    if for_checkpoints {
        // a checkpointed parent has no points of its own until they aggregate
        if ap.contains_key("points_possible") || ap.contains_key("due_at") || ap.contains_key("assignment_overrides") {
            return Err(fb("graphql: CreateDiscussionTopic checkpoint parent dates"));
        }
        ap.insert("points_possible".into(), json!(0));
    }
    if !matches!(ap.get("name"), Some(Value::String(n)) if !n.trim().is_empty()) {
        return Err(fb("graphql: CreateDiscussionTopic assignment name"));
    }
    ap.insert("submission_types".into(), json!(["discussion_topic"]));
    ap.insert("published".into(), Value::Bool(published));
    let mut params = Map::new();
    params.insert("assignment".into(), Value::Object(ap));
    Ok((params, graded_dt(input.get("lockAt"))?, graded_dt(input.get("unlockAt"))?))
}

/// `create_api_assignment` through the ported REST create; returns its JSON.
pub(super) async fn run_graded_create(
    req: &GqlRequest,
    params: Map<String, Value>,
    course_id: i64,
    description: Option<String>,
    for_checkpoints: bool,
) -> Result<Value, Fallback> {
    super::ops_w12_inbox::rest_json(req, params, |call| {
        crate::routes::assignments::create_for_topic(call, course_id, description, for_checkpoints)
    })
        .await
}

/// `update_api_assignment` through the ported REST update; returns its JSON.
pub(super) async fn run_graded_update(req: &GqlRequest, plan: &GradedTopicPlan, topic_id: i64) -> Result<Value, Fallback> {
    let (course_id, asg_id) = (plan.assignment.context_id, plan.assignment.id);
    super::ops_w12_inbox::rest_json(req, plan.params.clone(), |call| {
        crate::routes::assignments::update_for_topic(call, course_id, asg_id, topic_id, plan.description.clone(), plan.checkpointed, plan.group_category)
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
        .map_err(db_err)?
        .ok_or(Fallback("graphql: UpdateDiscussionTopic assignment vanished"))?;
    let api_bool = |k: &str| api.get(k).and_then(Value::as_bool);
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
    let iso = |t: Option<NaiveDateTime>| super::helpers::opt_iso8601_utc(t);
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
        "canDuplicate": api_bool("can_duplicate").ok_or(Fallback("graphql: UpdateDiscussionTopic can_duplicate"))?,
        "canUnpublish": api_bool("unpublishable").ok_or(Fallback("graphql: UpdateDiscussionTopic unpublishable"))?,
        "courseId": a.context_id.to_string(),
        "description": description,
        "dueAt": api.get("due_at").cloned().unwrap_or(Value::Null),
        "groupCategoryId": a.group_category_id,
        "id": encode_relay_id("Assignment", asg_id),
        "published": a.workflow_state == "published",
        "restrictQuantitativeData": api_bool("restrict_quantitative_data").unwrap_or(false),
        "sisId": null,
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
        "__typename": "Assignment",
    });
    if with_grading_standard {
        out["gradingStandard"] = grading_standard;
    }
    Ok(out)
}

// ---- UpdateDiscussionTopic removing the assignment (`setAssignment: false`) ----

/// `set_discussion_assignment_association` with `set_assignment: false`: the
/// topic's early save syncs, `assignment.destroy`, then `UpdateAssignment`
/// still applies the input (including any override batch) to the deleted row.
pub(crate) struct GradedRemovePlan {
    asg_id: i64,
    course_id: i64,
    group_id: Option<i64>,
    root_account_id: Option<i64>,
    pre: canvas_db::assignment_versions::AssignmentAttrs,
    /// `DiscussionCheckpointDeleterService` runs before the destroy
    pub checkpointed: bool,
    override_plan: Option<crate::routes::assignments::PreparedOverrideSync>,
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
    let ap = map_assignment_input(&rest, false, a.suppress_assignment)?;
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
    let pre = av::load_attrs(pool, assignment_id)
        .await
        .map_err(|_| fb("graphql: UpdateDiscussionTopic assignment version"))?;
    // the input `UpdateAssignment` applies must leave the deleted row's own columns as they are
    let num = |y: Option<&Y>| match y {
        Some(Y::Float(f)) => Some(*f),
        Some(Y::Int(i)) => Some(*i as f64),
        _ => None,
    };
    let same_time = |k: &str| match (ap.get(k), pre.get(k)) {
        (None | Some(Value::Null), Some(Y::Nil) | None) => true,
        (Some(Value::String(s)), Some(Y::Time(_))) => graded_dt(Some(&Value::String(s.clone())))
            .ok()
            .flatten()
            .map(canvas_db::assignment_versions::yaml_time)
            .as_ref()
            == pre.get(k),
        _ => false,
    };
    for (k, v) in &ap {
        let ok = match k.as_str() {
            "points_possible" => v.as_f64() == num(pre.get("points_possible")),
            "grading_type" => pre.get("grading_type") == Some(&Y::Str(v.as_str().unwrap_or("").into())),
            "assignment_group_id" => v.as_str().and_then(|s| s.parse::<i64>().ok()) == a.assignment_group_id,
            "post_to_sis" | "only_visible_to_overrides" | "important_dates" => {
                pre.get(k) == Some(&Y::Bool(v.as_bool().unwrap_or(false)))
            }
            "due_at" | "lock_at" | "unlock_at" => same_time(k),
            "grading_standard_id" => v.is_null() && matches!(pre.get(k), Some(Y::Nil)),
            "peer_reviews" => v.is_null() && !a.peer_reviews,
            "asset_processors" => v.as_array().is_some_and(Vec::is_empty),
            "assignment_overrides" => v.is_array() && (!checkpointed || v.as_array().is_some_and(Vec::is_empty)),
            _ => false,
        };
        if !ok {
            return Err(fb("graphql: UpdateDiscussionTopic remove assignment with changes"));
        }
    }
    let (override_plan, root_account_id) = if has_ov_batch {
        let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(fb("graphql: UpdateDiscussionTopic no user"))?;
        let Some(asg_meta) = canvas_db::assignments_store::find_active_assignment_meta(pool, a.context_id, assignment_id)
            .await
            .map_err(db_err)?
        else {
            return Err(fb("graphql: UpdateDiscussionTopic remove assignment state"));
        };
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
            asg_meta.due_at,
            asg_meta.unlock_at,
            asg_meta.lock_at,
            &crate::routes::assignments::ZoneNow::of(&call.ctx).await?,
        )
        .await?;
        (Some(plan), asg_meta.root_account_id)
    } else {
        (None, None)
    };
    Ok(GradedRemovePlan {
        asg_id: assignment_id,
        course_id: a.context_id,
        group_id: a.assignment_group_id,
        root_account_id,
        pre,
        checkpointed,
        override_plan,
    })
}

/// The payload still carries the destroyed assignment (`discussion_topic.assignment
/// = assignment_result[:assignment]`), applying any active overrides to `dueAt`.
pub(super) async fn removed_assignment_json(req: &GqlRequest, plan: &GradedRemovePlan, checkpoints_enabled: bool) -> Result<Value, Fallback> {
    use canvas_core::yaml::Value as Y;
    let pool = req.call.ctx.app.db.default_pool();
    let a = wdb::topic_assignment(pool, plan.asg_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: UpdateDiscussionTopic assignment vanished"))?;
    let base_due = match plan.pre.get("due_at") {
        Some(Y::Time(t)) => chrono::NaiveDate::from_ymd_opt(t.year, t.month as u32, t.day as u32)
            .and_then(|d| d.and_hms_opt(t.hour as u32, t.min as u32, t.sec as u32)),
        _ => None,
    };
    let due = super::helpers::opt_iso8601_utc(base_due);
    let api = json!({
        "due_at": due,
        "can_duplicate": true,
        "unpublishable": !a.has_submitted_submissions,
        "restrict_quantitative_data": false,
    });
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
    let post = av::load_attrs(pool, plan.asg_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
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

/// `update_ungraded_discussion(topic, overrides)` through the ported date
/// details update; returns the overrides as they were, for their versions.
pub(super) async fn apply_ungraded_overrides(
    req: &GqlRequest,
    course_id: i64,
    topic_id: i64,
    overrides: &[Value],
) -> Result<Vec<(i64, Option<NaiveDateTime>)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let before = canvas_db::assignment_versions::topic_override_stamps(pool, topic_id).await.map_err(db_err)?;
    let list = overrides.iter().map(graded_override).collect::<Result<Vec<_>, _>>()?;
    let mut params = Map::new();
    params.insert("assignment_overrides".into(), Value::Array(list));
    let call = crate::api::Call {
        ctx: req.call.ctx.clone(),
        params: crate::api::Params::from_query("").with_json(params),
        enc: crate::api::Encoding::default(),
        origin: req.call.origin.clone(),
    };
    let resp = crate::routes::assignments::update_discussion_overrides(call, course_id, topic_id).await?;
    if !resp.status().is_success() {
        // write-safety: a refused update wrote nothing
        return Err(Fallback("graphql: UpdateDiscussionTopic ungraded overrides refused"));
    }
    Ok(before)
}

/// The versions of the topic overrides the update saved.
pub(super) async fn version_ungraded_overrides(
    req: &GqlRequest,
    topic_id: i64,
    before: &[(i64, Option<NaiveDateTime>)],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignment_versions as av;
    let pool = req.call.ctx.app.db.default_pool();
    for (id, stamp) in av::topic_override_stamps(pool, topic_id).await.map_err(db_err)? {
        let prev = before.iter().find(|(pid, _)| *pid == id);
        if prev.is_some_and(|(_, s)| *s == stamp) {
            continue;
        }
        let attrs = av::load_override_attrs(pool, id)
            .await
            .map_err(|_| Fallback("graphql: UpdateDiscussionTopic override version"))?;
        let body = if prev.is_none() {
            attrs.new_record_version_yaml()
        } else {
            // `destroy`'s save of a topic's override
            attrs.version_yaml(&["discussion_topic_id", "workflow_state"])
        };
        let mut tx = pool.begin().await.map_err(db_err)?;
        av::insert_typed_version(&mut tx, "AssignmentOverride", id, &body, av::OVERRIDE_KEEP, now)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
    }
    Ok(())
}

/// A Call carrying `assignment_overrides` shaped like the date details API's.
fn overrides_call(req: &GqlRequest, overrides: &[Value]) -> Result<crate::api::Call, Fallback> {
    let list = overrides.iter().map(graded_override).collect::<Result<Vec<_>, _>>()?;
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
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
) -> Result<(), Fallback> {
    let call = overrides_call(req, overrides)?;
    crate::routes::assignments::check_new_topic_overrides(&call, course_id, unlock_at, lock_at).await
}

// ---- Discussion checkpoints ----

/// The `checkpoints` input, when the port covers it: a reply-to-topic and a
/// reply-to-entry checkpoint, each with one "everyone" date.
pub(super) fn parse_checkpoints(v: &Value) -> Result<Vec<crate::routes::assignments::checkpoints::CheckpointInput>, Fallback> {
    use crate::routes::assignments::checkpoints::{CheckpointInput, REPLY_TO_ENTRY, REPLY_TO_TOPIC};
    let fb = |r: &'static str| Fallback(r);
    let Value::Array(items) = v else { return Err(fb("graphql: checkpoints input")) };
    let mut out = Vec::new();
    for item in items {
        let Value::Object(m) = item else { return Err(fb("graphql: checkpoints input")) };
        if m.keys().any(|k| !matches!(k.as_str(), "checkpointLabel" | "pointsPossible" | "dates" | "repliesRequired")) {
            return Err(fb("graphql: checkpoints input"));
        }
        let tag = match m.get("checkpointLabel").and_then(Value::as_str) {
            Some(REPLY_TO_TOPIC) => REPLY_TO_TOPIC,
            Some(REPLY_TO_ENTRY) => REPLY_TO_ENTRY,
            _ => return Err(fb("graphql: checkpoints label")),
        };
        let points_possible = match m.get("pointsPossible") {
            Some(Value::Number(n)) => n.as_f64(),
            None | Some(Value::Null) => None,
            _ => return Err(fb("graphql: checkpoints points")),
        };
        let Some(Value::Array(dates)) = m.get("dates") else { return Err(fb("graphql: checkpoints dates")) };
        let mut everyone = None;
        let mut course_date = None;
        let mut overrides = Vec::new();
        for d in dates {
            let Value::Object(d) = d else { return Err(fb("graphql: checkpoints dates")) };
            if d.keys().any(|k| !matches!(k.as_str(), "type" | "dueAt" | "unlockAt" | "lockAt" | "id" | "setId" | "setType" | "studentIds")) {
                return Err(fb("graphql: checkpoints dates"));
            }
            let due_at = graded_dt(d.get("dueAt"))?;
            let unlock_at = graded_dt(d.get("unlockAt"))?;
            let lock_at = graded_dt(d.get("lockAt"))?;
            let present = [d.contains_key("dueAt"), d.contains_key("unlockAt"), d.contains_key("lockAt")];
            match d.get("type").and_then(Value::as_str) {
                Some("everyone") => {
                    everyone.get_or_insert(((due_at, unlock_at, lock_at), present));
                }
                Some("override") => {
                    let set_type = match d.get("setType").and_then(Value::as_str) {
                        Some("ADHOC") => "ADHOC",
                        Some("CourseSection") => "CourseSection",
                        Some("Course") => "Course",
                        _ => return Err(fb("graphql: checkpoints override set type")),
                    };
                    if set_type == "Course" {
                        course_date.get_or_insert(((due_at, unlock_at, lock_at), present));
                    }
                    let int = |v: Option<&Value>| -> Result<Option<i64>, Fallback> {
                        match v {
                            None | Some(Value::Null) => Ok(None),
                            Some(Value::Number(n)) => n.as_i64().map(Some).ok_or(fb("graphql: checkpoints dates")),
                            Some(Value::String(x)) => x.parse().map(Some).map_err(|_| fb("graphql: checkpoints dates")),
                            _ => Err(fb("graphql: checkpoints dates")),
                        }
                    };
                    let student_ids = match d.get("studentIds") {
                        None | Some(Value::Null) => vec![],
                        Some(Value::Array(a)) => a.iter().map(|x| int(Some(x))?.ok_or(fb("graphql: checkpoints dates"))).collect::<Result<_, _>>()?,
                        _ => return Err(fb("graphql: checkpoints dates")),
                    };
                    overrides.push(crate::routes::assignments::checkpoints::CheckpointOverride {
                        id: int(d.get("id"))?,
                        set_type,
                        set_id: int(d.get("setId"))?,
                        student_ids,
                        due_at,
                        unlock_at,
                        lock_at,
                        unassign_item: false,
                        absent: [!present[0], !present[1], !present[2]],
                    });
                }
                _ => return Err(fb("graphql: checkpoints dates")),
            }
        }
        // `everyone_date`: a course override's date, else the "everyone" one
        let only_visible = everyone.is_none() && !overrides.is_empty();
        let ((due_at, unlock_at, lock_at), _dates_present) =
            course_date.or(everyone).unwrap_or(((None, None, None), [true; 3]));
        let replies_required = match m.get("repliesRequired") {
            None | Some(Value::Null) => 1,
            Some(Value::Number(n)) => n.as_i64().filter(|r| *r >= 1).ok_or(fb("graphql: checkpoints replies"))? as i32,
            _ => return Err(fb("graphql: checkpoints replies")),
        };
        out.push(CheckpointInput {
            tag,
            points_possible,
            due_at,
            unlock_at,
            lock_at,
            replies_required,
            only_visible,
            overrides,
        });
    }
    let tags: Vec<&str> = out.iter().map(|c| c.tag).collect();
    if tags.len() != 2 || !tags.contains(&REPLY_TO_TOPIC) || !tags.contains(&REPLY_TO_ENTRY) {
        return Err(fb("graphql: checkpoints count"));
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
