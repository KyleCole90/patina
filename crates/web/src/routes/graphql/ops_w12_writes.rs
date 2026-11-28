//! Small GraphQL mutations (wave 12, graphql-writes): `SetOverrideScore`
//! (gradebook final grade override), `CreateUserInboxLabel` and
//! `DeleteUserInboxLabel` (inbox).
//!
//! Only the success paths are served; errors fall back to Rails.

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
use super::helpers::{data_response, encode_relay_id, parse_relay_or_legacy_id};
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
        Some(r) => match yaml::decode(r).map_err(|_| Fallback("graphql: user preferences yaml"))? {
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

fn db_err<E>(_: E) -> Fallback {
    Fallback("graphql: small mutation db error")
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

async fn set_override_score(req: &GqlRequest) -> Outcome {
    let input = req
        .variables
        .get("input")
        .and_then(Value::as_object)
        .ok_or(Fallback("graphql: SetOverrideScore missing input"))?;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let enrollment_id = parse_id(input.get("enrollmentId"), "Enrollment")?
        .ok_or(Fallback("graphql: SetOverrideScore bad id"))?;
    let grading_period_id = parse_id(input.get("gradingPeriodId"), "GradingPeriod")?;
    let override_score = match input.get("overrideScore") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(n.as_f64().ok_or(Fallback("graphql: SetOverrideScore score"))?),
        Some(_) => return Err(Fallback("graphql: SetOverrideScore score")),
    };

    let requested = wdb::active_enrollment(pool, enrollment_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: SetOverrideScore not found"))?;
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
        return Err(Fallback("graphql: SetOverrideScore not found"));
    }

    let ids = wdb::active_student_enrollment_ids(pool, requested.course_id, requested.user_id)
        .await
        .map_err(db_err)?;
    // Load every score first: a missing one raises before any write in Rails
    // only for the enrollments before it, so refuse up front.
    let mut scores = Vec::with_capacity(ids.len());
    for id in &ids {
        let score = wdb::find_score(pool, *id, grading_period_id)
            .await
            .map_err(db_err)?
            .ok_or(Fallback("graphql: SetOverrideScore score not found"))?;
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
    let asg = wdb::assignment_brief(pool, aid)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: PostAssignmentGrades not found"))?;
    if asg.assignment_type != "Assignment" || asg.context_type != "Course" {
        return Err(Fallback("graphql: PostAssignmentGrades assignment type"));
    }
    if asg.moderated_grading == Some(true) && asg.grades_published_at.is_none() {
        return Err(Fallback("graphql: PostAssignmentGrades grades not published"));
    }
    let course = ordb::find_course(pool, asg.context_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: PostAssignmentGrades not found"))?;
    if !wdb::full_visibility_instructor(pool, course.id, req.user_id).await.map_err(db_err)? {
        return Err(Fallback("graphql: PostAssignmentGrades visibility"));
    }
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_grades").await? {
        return Err(Fallback("graphql: PostAssignmentGrades not found"));
    }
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
    .map_err(|_| Fallback("graphql: PostAssignmentGrades enqueue"))?;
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
        .map_err(|_| fb("graphql: flag eval error"))?;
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
        return Err(Fallback("graphql: CreateAllocationRule not found"));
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
    pre: canvas_db::assignment_versions::AssignmentAttrs,
    /// `update_assignment`'s sync save changes something (so it versions)
    sync_changes: bool,
    /// the version `UpdateAssignment`'s save creates, which its overrides record
    update_version: i32,
    pre_overrides: Vec<(i64, Option<NaiveDateTime>)>,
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

/// Check the input and shape the API params, before anything is written.
pub(super) async fn plan_graded_topic(
    req: &GqlRequest,
    input: &Map<String, Value>,
    assignment_id: i64,
    title: &str,
    message: Option<&str>,
) -> Result<GradedTopicPlan, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let fb = |r: &'static str| Fallback(r);
    let assignment = wdb::topic_assignment(pool, assignment_id)
        .await
        .map_err(db_err)?
        .ok_or(fb("graphql: UpdateDiscussionTopic assignment type"))?;
    if assignment.sis_source_id.is_some() {
        return Err(fb("graphql: UpdateDiscussionTopic sis id"));
    }
    if assignment.has_sub_assignments || assignment.workflow_state == "deleted" {
        return Err(fb("graphql: UpdateDiscussionTopic assignment state"));
    }
    let mut ap = Map::new();
    for (k, v) in input {
        match k.as_str() {
            "setAssignment" => {
                if !matches!(v, Value::Bool(true) | Value::Null) {
                    return Err(fb("graphql: UpdateDiscussionTopic remove assignment"));
                }
            }
            "forCheckpoints" => {
                if !matches!(v, Value::Bool(false) | Value::Null) {
                    return Err(fb("graphql: UpdateDiscussionTopic checkpoints"));
                }
            }
            // `update_api_assignment` only reads it for a new record
            "secureParams" => {}
            // `suppress_assignment` isn't in the ported update
            "suppressAssignment" => {
                if v.as_bool().unwrap_or(false) != assignment.suppress_assignment {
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
    // `set_discussion_assignment_association`
    ap.insert("published".into(), Value::Bool(true));
    ap.insert("name".into(), Value::String(title.to_string()));
    if !assignment.has_submitted_submissions {
        ap.insert("group_category_id".into(), Value::Null);
    }
    let lock_at = graded_dt(input.get("lockAt"))?;
    let unlock_at = graded_dt(input.get("unlockAt"))?;
    use canvas_db::assignment_versions as av;
    let pre = av::load_attrs(pool, assignment_id)
        .await
        .map_err(|_| fb("graphql: UpdateDiscussionTopic assignment version"))?;
    let sync_changes = sync_values(title, message).iter().any(|(k, v)| pre.get(k) != Some(v));
    let update_version = av::max_version_number(pool, "Assignment", assignment_id).await.map_err(db_err)?
        + i32::from(sync_changes)
        + 1;
    let pre_overrides = av::override_stamps(pool, assignment_id).await.map_err(db_err)?;
    let mut params = Map::new();
    params.insert("assignment".into(), Value::Object(ap));
    Ok(GradedTopicPlan { assignment, params, lock_at, unlock_at, pre, sync_changes, update_version, pre_overrides })
}

/// What `sync_assignment` plus `description = message` assign.
fn sync_values(title: &str, message: Option<&str>) -> [(&'static str, canvas_core::yaml::Value); 4] {
    use canvas_core::yaml::Value as Y;
    [
        ("title", Y::Str(title.to_string())),
        ("description", message.map_or(Y::Nil, |m| Y::Str(m.to_string()))),
        ("submission_types", Y::Str("discussion_topic".into())),
        ("workflow_state", Y::Str("published".into())),
    ]
}

/// `update_api_assignment` through the ported REST update; returns its JSON.
pub(super) async fn run_graded_update(req: &GqlRequest, plan: &GradedTopicPlan, topic_id: i64) -> Result<Value, Fallback> {
    let (course_id, asg_id) = (plan.assignment.context_id, plan.assignment.id);
    super::ops_w12_inbox::rest_json(req, plan.params.clone(), |call| {
        crate::routes::assignments::update_for_topic(call, course_id, asg_id, topic_id, plan.update_version)
    })
    .await
}

/// After the topic's own writes: `update_assignment`'s sync save (a version
/// when it changed anything) and `UpdateAssignment`'s save (always a version,
/// `only_visible_to_overrides` and `due_at` first).
pub(super) async fn finish_graded_topic(
    req: &GqlRequest,
    plan: &GradedTopicPlan,
    title: &str,
    message: Option<&str>,
    checkpoints_enabled: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignment_versions as av;
    let pool = req.call.ctx.app.db.default_pool();
    let asg_id = plan.assignment.id;
    wdb::sync_topic_assignment(pool, asg_id, title, message, "published", now)
        .await
        .map_err(db_err)?;
    let mut synced = plan.pre.clone();
    for (k, v) in sync_values(title, message) {
        synced.set(k, v);
    }
    if plan.sync_changes {
        synced.set("updated_at", av::yaml_time(now));
        av::insert_version_now(pool, asg_id, &synced.version_yaml(&[]), now)
            .await
            .map_err(db_err)?;
    }
    let post = av::load_attrs(pool, asg_id)
        .await
        .map_err(|_| Fallback("graphql: UpdateDiscussionTopic assignment version"))?;
    // `update_submissions_later`: a points change saves every submission
    if plan.pre.get("points_possible") != post.get("points_possible") {
        let (_, post_manually) = wdb::assignment_due_and_post_manually(pool, asg_id)
            .await
            .map_err(db_err)?
            .ok_or(Fallback("graphql: UpdateDiscussionTopic assignment vanished"))?;
        for sid in wdb::assignment_submission_ids(pool, asg_id).await.map_err(db_err)? {
            sgrading::resave_submission(pool, sid, post_manually, checkpoints_enabled, "MISSING", now)
                .await
                .map_err(|_| Fallback("graphql: UpdateDiscussionTopic submission save"))?;
        }
    }
    av::insert_version_now(pool, asg_id, &post.version_yaml(&["only_visible_to_overrides", "due_at"]), now)
        .await
        .map_err(db_err)?;
    // the overrides `update_api_assignment` saved
    for (id, stamp) in av::override_stamps(pool, asg_id).await.map_err(db_err)? {
        let before = plan.pre_overrides.iter().find(|(pid, _)| *pid == id);
        if before.is_some_and(|(_, s)| *s == stamp) {
            continue;
        }
        if before.is_some() {
            // `destroy` saves with the assignment's current version
            wdb::set_override_assignment_version(pool, id, plan.update_version).await.map_err(db_err)?;
        }
        let attrs = av::load_override_attrs(pool, id)
            .await
            .map_err(|_| Fallback("graphql: UpdateDiscussionTopic override version"))?;
        let body = if before.is_none() {
            attrs.new_record_version_yaml()
        } else {
            attrs.version_yaml(&["assignment_id", "workflow_state", "assignment_version", "quiz_id"])
        };
        let mut tx = pool.begin().await.map_err(db_err)?;
        av::insert_typed_version(&mut tx, "AssignmentOverride", id, &body, av::OVERRIDE_KEEP, now)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
    }
    Ok(())
}

/// The payload's `assignment` (`Types::AssignmentType` fields the edit page
/// selects); the user-dependent ones come from the API JSON.
pub(super) async fn graded_topic_assignment_json(
    req: &GqlRequest,
    asg_id: i64,
    api: &Value,
    checkpoints_enabled: bool,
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
    Ok(json!({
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
        "checkpoints": if checkpoints_enabled { json!([]) } else { Value::Null },
        "__typename": "Assignment",
    }))
}
