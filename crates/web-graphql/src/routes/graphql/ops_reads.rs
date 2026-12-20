//! Wave 12 GraphQL read resolvers (slot 15, "graphql-reads").
//!
//! - `GetAssignments` (`ui/features/grade_summary/graphql/Assignments.ts`): the
//!   student grade summary's assignment list, for the student or an observer.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::graphql_reads as rdb;
use canvas_db::graphql_rows as gdb;
use canvas_flags::Target;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{CourseId, UserId};
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;
use crate::routes::outcomes_rubrics::outcomes_service;

use canvas_core::yaml::Value as YVal;
use canvas_db::graphql_grading as ggdb;
use canvas_db::graphql_wave6 as gw6;
use canvas_policy::ids::AccountId;
use scc_helpers::{add_typename, opt_f64, opt_str};

use super::doc::doc_hash;
use super::helpers::{ListId, encode_relay_id, var_id};
use super::helpers::{DEFAULT_MAX_PAGE_SIZE, data_response, iso8601, opt_iso8601, paginate_connection, var_str};
use super::{GqlRequest, Outcome, flag_env};
use super::variables::required_variable;

pub(super) mod what_if;

const DOC_GET_ASSIGNMENTS: &str = include_str!("ops_reads/get_assignments.graphql");
const DOC_GET_PROGRESS_OVERVIEW: &str = include_str!("ops_reads/get_progress_overview.graphql");
const DOC_GET_EDUCATOR_CONTENT_QUALITY: &str = include_str!("ops_reads/get_educator_content_quality.graphql");
// `ui/features/discussion_topic_edit_v2`: `createGroupCategory` is not in this schema
const DOC_CREATE_GROUP_CATEGORY: &str = include_str!("ops_reads/create_group_category.graphql");
const DOC_STUDENT_CONTEXT_CARD: &str = include_str!("ops_reads/student_context_card.graphql");
const DOC_GET_STUDENT_ASSIGNMENT: &str = include_str!("ops_reads/get_student_assignment.graphql");
const DOC_INBOX_SUBMISSION_COMMENTS: &str = include_str!("ops_reads/inbox_submission_comments.graphql");
const DOC_GET_EXTERNAL_TOOLS: &str = include_str!("ops_reads/get_external_tools.graphql");
const DOC_VIEWABLE_SUBMISSIONS: &str = include_str!("ops_reads/viewable_submissions.graphql");
const DOC_GET_RECIPIENTS_OBSERVERS: &str = include_str!("ops_reads/get_recipients_observers.graphql");
const DOC_SEARCH_OUTCOME_ALIGNMENTS: &str = include_str!("ops_reads/search_outcome_alignments.graphql");
const DOC_GET_COURSE_ALIGNMENT_STATS: &str = include_str!("ops_reads/get_course_alignment_stats.graphql");
const DOC_GET_STUDENT_ASSIGNMENT_REVIEWER: &str =
    include_str!("ops_reads/get_student_assignment_with_reviewer.graphql");

struct Hashes {
    get_assignments: String,
    get_progress_overview: String,
    get_educator_content_quality: String,
    create_group_category: String,
    student_context_card: String,
    get_student_assignment: String,
    get_student_assignment_reviewer: String,
    get_course_alignment_stats: String,
    search_outcome_alignments: String,
    get_recipients_observers: String,
    viewable_submissions: String,
    get_external_tools: String,
    inbox_submission_comments: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        get_assignments: doc_hash(DOC_GET_ASSIGNMENTS),
        get_progress_overview: doc_hash(DOC_GET_PROGRESS_OVERVIEW),
        get_educator_content_quality: doc_hash(DOC_GET_EDUCATOR_CONTENT_QUALITY),
        create_group_category: doc_hash(DOC_CREATE_GROUP_CATEGORY),
        student_context_card: doc_hash(DOC_STUDENT_CONTEXT_CARD),
        get_student_assignment: doc_hash(DOC_GET_STUDENT_ASSIGNMENT),
        get_student_assignment_reviewer: doc_hash(DOC_GET_STUDENT_ASSIGNMENT_REVIEWER),
        get_course_alignment_stats: doc_hash(DOC_GET_COURSE_ALIGNMENT_STATS),
        search_outcome_alignments: doc_hash(DOC_SEARCH_OUTCOME_ALIGNMENTS),
        get_recipients_observers: doc_hash(DOC_GET_RECIPIENTS_OBSERVERS),
        viewable_submissions: doc_hash(DOC_VIEWABLE_SUBMISSIONS),
        get_external_tools: doc_hash(DOC_GET_EXTERNAL_TOOLS),
        inbox_submission_comments: doc_hash(DOC_INBOX_SUBMISSION_COMMENTS),
    })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    let op = req.op_name;
    if req.doc_hash == h.get_assignments && (op.is_empty() || op == "GetAssignments") {
        return Some(resolver!(get_assignments));
    }
    if req.doc_hash == h.get_progress_overview && (op.is_empty() || op == "GetProgressOverview") {
        return Some(resolver!(get_progress_overview));
    }
    if req.doc_hash == h.get_educator_content_quality && op == "GetEducatorContentQuality" {
        return Some(Box::new(|req| Box::pin(std::future::ready(undefined_root_field(req, "educatorContentQuality", None)))));
    }
    if req.doc_hash == h.create_group_category && op == "CreateGroupCategory" {
        return Some(Box::new(|req| {
            Box::pin(std::future::ready(undefined_root_field(req, "createGroupCategory", Some("createGroupSet"))))
        }));
    }
    if req.doc_hash == h.student_context_card && (op.is_empty() || op == "StudentContextCard") {
        return Some(resolver!(handle_student_context_card, true));
    }
    if req.doc_hash == h.get_student_assignment && (op.is_empty() || op == "GetStudentAssignment") {
        return Some(resolver!(get_student_assignment, false));
    }
    if req.doc_hash == h.get_student_assignment_reviewer
        && (op.is_empty() || op == "GetStudentAssignmentWithReviewerSubmission")
    {
        return Some(resolver!(get_student_assignment, true));
    }
    if req.doc_hash == h.get_course_alignment_stats && (op.is_empty() || op == "GetCourseAlignmentStatsQuery") {
        return Some(resolver!(get_course_alignment_stats));
    }
    if req.doc_hash == h.search_outcome_alignments && (op.is_empty() || op == "SearchOutcomeAlignmentsQuery") {
        return Some(resolver!(search_outcome_alignments));
    }
    if req.doc_hash == h.get_recipients_observers && (op.is_empty() || op == "GetRecipientsObservers") {
        return Some(resolver!(get_recipients_observers));
    }
    if req.doc_hash == h.viewable_submissions && (op.is_empty() || op == "ViewableSubmissionsQuery") {
        return Some(resolver!(viewable_submissions));
    }
    if req.doc_hash == h.get_external_tools && (op.is_empty() || op == "GetExternalToolsQuery") {
        return Some(resolver!(get_external_tools));
    }
    if req.doc_hash == h.inbox_submission_comments && (op.is_empty() || op == "GetInboxSubmissionComments") {
        return Some(resolver!(inbox_submission_comments));
    }
    None
}

fn db_err<E: std::fmt::Debug + 'static>(e: E) -> Fallback {
    super::raised::db_err(e)
}

/// `Types::DateTimeType` renders in `Time.zone`; only UTC users are served.
fn legacy_id(raw: &str) -> Option<i64> {
    (!raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()))
        .then(|| raw.parse().ok())
        .flatten()
}

/// An `ID` variable, already coerced (a string or an integer).
fn var_id_str(req: &GqlRequest, key: &str) -> Result<Option<String>, Fallback> {
    Ok(var_id(&req.variables, key))
}

/// Course rights of the current user: (read, any admin-ish right).
async fn course_rights(req: &GqlRequest, course_id: i64) -> Result<(bool, bool), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let scope = GroupScope {
        users: vec![me],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course_id)) else {
                return (false, false);
            };
            let admin = [
                "read_as_admin",
                "manage_grades",
                "view_all_grades",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
            ]
            .iter()
            .any(|r| p.grants(c, Some(me), r));
            (p.grants(c, Some(me), "read"), admin)
        })
        .await
        .map_err(super::raised::db_err)
}

pub(super) async fn flag_on(req: &GqlRequest, account_id: i64, flag: &str) -> Result<bool, Fallback> {
    let env = flag_env(&req.call).await?;
    let t = Target::account(&env, account_id)
        .await
        .map_err(super::raised::db_err)?;
    env.feature_enabled(&t, flag)
        .await
        .map_err(super::raised::db_err)
}

fn f64_val(v: Option<f64>) -> Value {
    v.map(|n| json!(n)).unwrap_or(Value::Null)
}

fn str_val(v: Option<&str>) -> Value {
    v.map(|s| Value::String(s.to_string())).unwrap_or(Value::Null)
}

fn id_val(v: Option<i64>) -> Value {
    v.map(|n| Value::String(n.to_string())).unwrap_or(Value::Null)
}

const SUBMISSION_TYPES: &[&str] = &[
    "ams",
    "attendance",
    "basic_lti_launch",
    "discussion_topic",
    "external_tool",
    "media_recording",
    "none",
    "not_graded",
    "on_paper",
    "online_quiz",
    "online_text_entry",
    "online_upload",
    "online_url",
    "peer_review",
    "student_annotation",
    "wiki_page",
];

fn needs_grading(s: &rdb::GradeSummarySub) -> bool {
    s.submission_type.is_some()
        && (s.workflow_state == "pending_review"
            || ((s.workflow_state == "submitted" || s.workflow_state == "graded")
                && (s.score.is_none() || s.grade_matches_current_submission != Some(true))))
}

fn excused(s: &rdb::GradeSummarySub) -> bool {
    s.excused == Some(true)
}

/// `Submission#hide_grade_from_student?`
fn hide_grade(s: &rdb::GradeSummarySub, post_manually: bool) -> bool {
    if post_manually {
        return s.posted_at.is_none();
    }
    let graded = excused(s) || (s.score.is_some() && s.workflow_state == "graded");
    let resubmitted = needs_grading(s) && s.grade_matches_current_submission == Some(false);
    (graded || resubmitted) && s.posted_at.is_none()
}

/// `Submission#grading_status`
fn grading_status(s: &rdb::GradeSummarySub) -> Value {
    let v = if excused(s) {
        "excused"
    } else if s.workflow_state == "pending_review" {
        "needs_review"
    } else if needs_grading(s) {
        "needs_grading"
    } else if s.score.is_some() && s.workflow_state == "graded" {
        "graded"
    } else {
        return Value::Null;
    };
    Value::String(v.into())
}

/// `Submission#late?`
fn late(s: &rdb::GradeSummarySub) -> bool {
    if excused(s) || s.custom_grade_status_id.is_some() {
        return false;
    }
    if let Some(st) = s.late_policy_status.as_deref().filter(|x| !x.is_empty()) {
        return st == "late";
    }
    let (Some(sub_at), Some(due)) = (s.submitted_at, s.cached_due_date) else {
        return false;
    };
    let mut t = sub_at;
    if s.submission_type.as_deref() == Some("online_quiz") || s.cached_quiz_lti == Some(true) {
        t -= TimeDelta::seconds(60);
    }
    t > due
}

/// `Nokogiri::HTML(comment).text`.
pub(super) fn plain_comment(c: Option<&str>) -> Value {
    match c {
        None => Value::Null,
        Some(s) => Value::String(canvas_a11y::sanitize::html_text(s)),
    }
}

/// `GradingStandard#data` as `GradingStandardItem`s: a row written before
/// version 2 is upgraded on read (`upgrade_data`, then `data=` rounds).
fn grading_standard_json(title: Option<String>, data: Option<String>, version: Option<i32>) -> Result<Value, Fallback> {
    let parsed = match data.as_deref() {
        None => Yaml::Nil,
        Some(raw) => crate::api::raised::yaml(raw)?,
    };
    // a Hash enumerates as [key, value] pairs, like the array Rails writes
    let rows: Vec<(&Yaml, &Yaml)> = match &parsed {
        Yaml::Nil => vec![],
        Yaml::Array(rows) => rows
            .iter()
            .map(|r| match r.as_array() {
                Some([name, value]) => Ok((name, value)),
                _ => Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method '[]' for grading standard row".into(),
                )),
            })
            .collect::<Result<_, _>>()?,
        Yaml::Hash(e) => e.iter().map(|(k, v)| (k, v)).collect(),
        _ => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'map' for grading standard data".into(),
            ));
        }
    };
    let number = |v: &Yaml| -> Result<Option<f64>, Fallback> {
        let n = match v {
            Yaml::Nil => return Ok(None),
            Yaml::Int(n) => *n as f64,
            Yaml::Float(f) => *f,
            Yaml::BigDecimal(s) => yaml::parse_bigdecimal(s).map_err(|_| {
                Fallback::raised("ArgumentError", format!("invalid value for BigDecimal(): {s:?}"))
            })?,
            _ => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion to Float".into(),
                ));
            }
        };
        if !n.is_finite() {
            return Err(Fallback::raised(
                "FloatDomainError",
                "NaN or Infinity in grading standard".into(),
            ));
        }
        Ok(Some(n))
    };
    let mut values = rows.iter().map(|(_, v)| number(*v)).collect::<Result<Vec<_>, _>>()?;
    let data_val = if matches!(parsed, Yaml::Nil) {
        Value::Null
    } else {
        // `version`: `super || 1`
        match version.unwrap_or(1) {
            2 => {}
            1 if matches!(parsed, Yaml::Array(_)) && !values.is_empty() && values.iter().all(Option::is_some) => {
                // `data[i][1] = data[i + 1][1] + 0.01`, the last 0, then `round(4)`
                for i in 0..values.len() - 1 {
                    values[i] = values[i + 1].map(|n| n + 0.01);
                }
                *values.last_mut().unwrap() = Some(0.0);
                for v in values.iter_mut().flatten() {
                    *v = (*v * 10_000.0).round() / 10_000.0;
                }
            }
            1 => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method '+' for nil".into(),
                ));
            }
            v => {
                return Err(Fallback::raised(
                    "RuntimeError",
                    format!("Unknown GradingStandard data version: {v}"),
                ));
            }
        }
        let mut out = Vec::with_capacity(rows.len());
        for ((name, _), v) in rows.iter().zip(values) {
            let name = match name {
                Yaml::Nil => Value::Null,
                Yaml::Str(s) | Yaml::Symbol(s) => Value::String(s.clone()),
                Yaml::Int(n) => Value::String(n.to_string()),
                Yaml::Float(f) => Value::String(f.to_string()),
                Yaml::Bool(b) => Value::String(b.to_string()),
                _ => {
                    return Err(Fallback::raised(
                        "TypeError",
                        "no implicit conversion into String".into(),
                    ));
                }
            };
            let mut m = Map::new();
            m.insert("letterGrade".into(), name);
            m.insert("baseValue".into(), v.map_or(Value::Null, |v| json!(v)));
            out.push(Value::Object(m));
        }
        Value::Array(out)
    };
    let mut m = Map::new();
    m.insert("data".into(), data_val);
    m.insert("title".into(), title.map(Value::String).unwrap_or(Value::Null));
    Ok(Value::Object(m))
}

fn nodes(list: Vec<Value>) -> Value {
    let mut m = Map::new();
    m.insert("nodes".into(), Value::Array(list));
    Value::Object(m)
}

async fn get_assignments(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let Some(raw_course) = var_id_str(req, "courseID")? else {
        return required_variable(req, "courseID");
    };
    let course_id = match super::helpers::legacy_node_id(req, &raw_course, "Course").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(raw_student) = var_id_str(req, "studentId")? else {
        return required_variable(req, "studentId");
    };
    // `assignments_scope`: `User.find(user_id)`, `where(grading_period_id:)`.
    let student_id = crate::api::find::find_id(&raw_student)?;
    let gp_id = match var_id_str(req, "gradingPeriodID")? {
        None => None,
        Some(s) => Some(crate::api::find::where_id(&s)),
    };
    let after = var_str(&req.variables, "after");

    let course = gdb::find_course(pool, course_id).await.map_err(db_err)?;
    let Some(course) = course else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let Some(student_id) = student_id else {
        let readable = course_rights(req, course_id).await?;
        if !readable.0 {
            let mut data = Map::new();
            data.insert("legacyNode".into(), Value::Null);
            return Ok(req.call.json(data_response(data)));
        }
        return Err(Fallback::NOT_FOUND);
    };
    // Evaluate course rights for both viewer (`me`) and scoped `student_id`.
    let scope_users = if student_id == me {
        vec![UserId(me)]
    } else {
        vec![UserId(me), UserId(student_id)]
    };
    let scope = GroupScope {
        users: scope_users,
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (me_can_read, me_read_as_admin, me_manage_grades, me_view_all_grades, student_sees_unpublished) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course_id)) else {
                return (false, false, false, false, false);
            };
            let u_me = Some(UserId(me));
            let u_st = Some(UserId(student_id));
            let st_unpub = [
                "read_as_admin",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
            ]
            .iter()
            .any(|r| p.grants(c, u_st, r));
            (
                p.grants(c, u_me, "read"),
                p.grants(c, u_me, "read_as_admin"),
                p.grants(c, u_me, "manage_grades"),
                p.grants(c, u_me, "view_all_grades"),
                st_unpub,
            )
        })
        .await
        .map_err(super::raised::db_err)?;
    if !me_can_read {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }
    if !canvas_db::graphql_dashboard::user_exists(pool, student_id).await.map_err(db_err)? {
        return Err(Fallback::NOT_FOUND);
    }

    // `can_current_user_read_given_user_submissions`
    let is_self = student_id == me;
    let can_read_student_subs = if is_self || me_read_as_admin || me_manage_grades {
        true
    } else {
        let mine = rdb::user_enrollments(pool, course_id, me).await.map_err(db_err)?;
        mine.iter().any(|(t, ws, assoc)| {
            t == "ObserverEnrollment" && ws == "active" && *assoc == Some(student_id)
        })
    };

    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(db_err)?
        .map(|a| a.id)
        .unwrap_or(0);
    let hide_zero = site_admin != 0 && flag_on(req, site_admin, "hide_zero_point_quizzes_option").await?;
    let lti_ap = flag_on(req, course.root_account_id, "lti_asset_processor").await?;
    let lti_ap_disc = lti_ap && flag_on(req, course.root_account_id, "lti_asset_processor_discussions").await?;

    let mut all = if !can_read_student_subs {
        Vec::new()
    } else {
        match gp_id {
            // a grading period id no submission can have
            Some(None) => Vec::new(),
            gp => rdb::grade_summary_assignments(pool, course_id, !student_sees_unpublished, hide_zero, gp.flatten())
                .await
                .map_err(db_err)?,
        }
    };
    if !all.is_empty() && !student_sees_unpublished && rdb::course_has_differentiation(pool, course_id).await.map_err(db_err)? {
        let vis: HashSet<i64> = canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course_id, &[student_id])
            .await
            .map_err(db_err)?
            .into_iter()
            .collect();
        all.retain(|a| vis.contains(&a.id));
    }
    let page = paginate_connection(&all, None, after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let asgs: Vec<&rdb::GradeSummaryAsg> = page.edges.iter().map(|(_, a)| *a).collect();
    let aids: Vec<i64> = asgs.iter().map(|a| a.id).collect();
    let rubric_asg_ids: HashSet<i64> = if aids.is_empty() {
        HashSet::new()
    } else {
        rdb::active_rubric_assignment_ids(pool, &aids)
            .await
            .map_err(db_err)?
            .into_iter()
            .collect()
    };
    let mut lti_procs_by_asg = if lti_ap {
        super::assets::processors(req, &aids, false, false).await?
    } else {
        HashMap::new()
    };

    let subs = if aids.is_empty() {
        Vec::new()
    } else {
        rdb::user_submissions(pool, &aids, student_id).await.map_err(db_err)?
    };
    let sub_ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
    let ra_rows = rdb::rubric_assessments_for_submissions(pool, &sub_ids).await.map_err(db_err)?;
    let mut assessor_ids: Vec<i64> = ra_rows.iter().filter_map(|r| r.assessor_id).collect();
    assessor_ids.sort_unstable();
    assessor_ids.dedup();
    let mut assessor_enrs: HashMap<i64, Vec<String>> = HashMap::new();
    // `UserType#enrollments` lists only the enrollments the viewer may read
    let readable = super::ops_grading::enrollment_readable_users(req, course_id, &assessor_ids).await?;
    for (uid, ty) in rdb::user_course_enrollment_types(pool, course_id, &assessor_ids).await.map_err(db_err)? {
        if !readable.contains(&uid) {
            continue;
        }
        assessor_enrs.entry(uid).or_default().push(ty);
    }
    let mut ras_by_sub: HashMap<i64, Vec<&rdb::SubRubricAssessmentRow>> = HashMap::new();
    for r in &ra_rows {
        ras_by_sub.entry(r.artifact_id).or_default().push(r);
    }
    let for_student_lti = !(me_manage_grades || me_view_all_grades);
    let lti_reports_rows = if lti_ap && !sub_ids.is_empty() {
        rdb::lti_asset_reports_for_submissions(pool, &sub_ids, for_student_lti).await.map_err(db_err)?
    } else {
        Vec::new()
    };
    let mut lti_reports_by_sub: HashMap<i64, Vec<&rdb::LtiAssetReportRow>> = HashMap::new();
    for r in &lti_reports_rows {
        lti_reports_by_sub.entry(r.submission_id).or_default().push(r);
    }
    let restrict_quant = crate::routes::gradebook::restrict_quantitative_data(
        pool,
        &env,
        &req.call.ctx.app.flags,
        &Settings::parse(course.settings.as_deref()),
        course.root_account_id,
        course.account_id,
        me,
        now,
    )
    .await?;
    let mut subs_by_asg: HashMap<i64, Vec<&rdb::GradeSummarySub>> = HashMap::new();
    for s in &subs {
        subs_by_asg.entry(s.assignment_id).or_default().push(s);
    }
    let comments = rdb::submission_comments(pool, &sub_ids).await.map_err(db_err)?;
    let mut comments_by_sub: HashMap<i64, Vec<&rdb::SubCommentRow>> = HashMap::new();
    for c in &comments {
        comments_by_sub.entry(c.submission_id).or_default().push(c);
    }
    let mut part_by_sub: HashMap<i64, Vec<String>> = HashMap::new();
    for (sid, _item, ws) in rdb::submission_participations(pool, &sub_ids, me).await.map_err(db_err)? {
        part_by_sub.entry(sid).or_default().push(ws);
    }
    let unread_rubric: HashSet<i64> = rdb::unread_rubric_submission_ids(pool, &sub_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .collect();
    let policies = rdb::post_policies(pool, course_id).await.map_err(db_err)?;
    let course_post_manually = policies.iter().any(|(aid, pm)| aid.is_none() && *pm);
    let post_manually = |aid: i64| -> bool {
        policies
            .iter()
            .find(|(a, _)| *a == Some(aid))
            .map(|(_, pm)| *pm)
            .unwrap_or(course_post_manually)
    };
    let meta: HashMap<i64, (Vec<Option<i64>>, bool)> = rdb::assignment_submission_meta(pool, &aids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(aid, gps, has)| (aid, (gps, has)))
        .collect();
    let stats: HashMap<i64, rdb::ScoreStatisticRow> = rdb::score_statistics(pool, &aids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|r| (r.assignment_id, r))
        .collect();
    let hide_graphs = Settings::parse(course.settings.as_deref()).truthy("hide_distribution_graphs");

    // Modules (`ModuleItemInterface#modules`) and their visible items.
    let mod_rows = rdb::assignment_modules(pool, &aids).await.map_err(db_err)?;
    let mut mods_by_asg: HashMap<i64, Vec<&rdb::AsgModuleRow>> = HashMap::new();
    for m in &mod_rows {
        mods_by_asg.entry(m.assignment_id).or_default().push(m);
    }
    let mut module_ids: Vec<i64> = mod_rows.iter().map(|m| m.module_id).collect();
    module_ids.sort_unstable();
    module_ids.dedup();
    let tags = rdb::module_tags(pool, &module_ids).await.map_err(db_err)?;
    let mut items_by_mod: HashMap<i64, Vec<Value>> = HashMap::new();
    for t in tags.iter().filter(|t| t.workflow_state == "active") {
        let content = match t.content_exists {
            Some(false) => Value::Null,
            Some(true) if t.content_type.as_deref() == Some("Assignment") => {
                let mut c = Map::new();
                c.insert("_id".into(), id_val(t.content_id));
                c.insert("name".into(), str_val(t.assignment_title.as_deref()));
                Value::Object(c)
            }
            Some(true) | None if req.projected_fields.is_some() => {
                let ty = super::ops_modules::content_type_name(t.content_type.as_deref(), t.content_id);
                if ty.is_empty() { Value::Null } else { json!({"__typename":ty}) }
            }
            Some(true) | None => Value::Object(Map::new()),
        };
        let mut item = Map::new();
        item.insert("content".into(), content);
        items_by_mod.entry(t.context_module_id).or_default().push(Value::Object(item));
    }

    let origin = req.call.origin.as_str();
    let mut nodes_out = Vec::with_capacity(asgs.len());
    for a in &asgs {
        let pm = post_manually(a.id);
        let (gps, has_subs) = meta.get(&a.id).cloned().unwrap_or_default();
        let asg_subs = subs_by_asg.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);

        let score_stat = {
            let pp_ok = a.points_possible.is_some_and(|p| p > 0.0);
            let row = stats.get(&a.id);
            let count = row.map(|r| r.count).unwrap_or(0);
            // `can_view_score_statistics?`: instructors see them at any count
            let can_view = pp_ok && (me_read_as_admin || (count >= 5 && !hide_graphs));
            let eligible = if me_read_as_admin {
                true
            } else {
                let own = if is_self { asg_subs.first() } else { None };
                own.is_some_and(|s| s.score.is_some() && !hide_grade(s, pm))
            };
            match (can_view && eligible, row) {
                (true, Some(r)) => {
                    let mut m = Map::new();
                    m.insert("count".into(), json!(r.count));
                    m.insert("lowerQ".into(), f64_val(r.lower_q));
                    m.insert("maximum".into(), f64_val(r.maximum));
                    m.insert("mean".into(), f64_val(r.mean));
                    m.insert("median".into(), f64_val(r.median));
                    m.insert("minimum".into(), f64_val(r.minimum));
                    m.insert("upperQ".into(), f64_val(r.upper_q));
                    Value::Object(m)
                }
                _ => Value::Null,
            }
        };

        let mut mods: Vec<&rdb::AsgModuleRow> = mods_by_asg.get(&a.id).cloned().unwrap_or_default();
        mods.sort_by_key(|m| m.position.unwrap_or(i32::MAX));
        let modules: Vec<Value> = mods
            .iter()
            .map(|m| {
                let mut mm = Map::new();
                mm.insert("_id".into(), Value::String(m.module_id.to_string()));
                mm.insert("name".into(), str_val(m.name.as_deref()));
                mm.insert("position".into(), json!(m.position));
                mm.insert(
                    "moduleItems".into(),
                    Value::Array(items_by_mod.get(&m.module_id).cloned().unwrap_or_default()),
                );
                Value::Object(mm)
            })
            .collect();

        let grading_standard = match a.grading_standard_id {
            None => Value::Null,
            Some(gsid) => match rdb::grading_standard(pool, gsid).await.map_err(db_err)? {
                None => Value::Null,
                Some((title, data, version)) => grading_standard_json(title, data, version)?,
            },
        };

        let (rubric_val, rubric_assoc_val, rubric_crit_ids) = if rubric_asg_ids.contains(&a.id) {
            assignment_rubric_json(req, a.id, &course, false).await?
        } else {
            (Value::Null, Value::Null, HashSet::new())
        };
        let lti_procs_val = if lti_ap {
            let mut procs = lti_procs_by_asg.remove(&a.id).unwrap_or_default();
            procs.truncate(20);
            nodes(procs)
        } else {
            Value::Null
        };

        let mut sub_nodes = Vec::with_capacity(asg_subs.len());
        for s in asg_subs {
            sub_nodes.push(submission_json(
                s,
                a.submission_types.as_deref(),
                a.anonymous_peer_reviews,
                a.moderated_grading,
                pm,
                is_self,
                me_read_as_admin || me_manage_grades || me_view_all_grades,
                me,
                student_id,
                comments_by_sub.get(&s.id).map(Vec::as_slice).unwrap_or(&[]),
                part_by_sub.get(&s.id),
                unread_rubric.contains(&s.id),
                ras_by_sub.get(&s.id).map(Vec::as_slice).unwrap_or(&[]),
                &assessor_enrs,
                &rubric_crit_ids,
                restrict_quant,
                lti_ap,
                lti_ap_disc,
                for_student_lti,
                lti_reports_by_sub.get(&s.id).map(Vec::as_slice).unwrap_or(&[]),
            )?);
        }

        let mut m = Map::new();
        m.insert("_id".into(), Value::String(a.id.to_string()));
        m.insert(
            "allowedAttempts".into(),
            a.allowed_attempts.filter(|n| *n > 0).map(|n| json!(n)).unwrap_or(Value::Null),
        );
        m.insert("createdAt".into(), Value::String(iso8601(a.created_at)));
        m.insert(
            "htmlUrl".into(),
            Value::String(format!("{origin}/courses/{course_id}/assignments/{}", a.id)),
        );
        m.insert("assignmentGroupId".into(), id_val(a.assignment_group_id));
        m.insert("dueAt".into(), opt_iso8601(a.due_at));
        m.insert(
            "gradeGroupStudentsIndividually".into(),
            a.grade_group_students_individually.map(Value::Bool).unwrap_or(Value::Null),
        );
        m.insert(
            "gradesPublished".into(),
            Value::Bool(a.moderated_grading != Some(true) || a.grades_published_at.is_some()),
        );
        m.insert(
            "gradingPeriodId".into(),
            gps.first().copied().flatten().map(|g| Value::String(g.to_string())).unwrap_or(Value::Null),
        );
        m.insert(
            "gradingType".into(),
            Value::String(a.grading_type.clone().unwrap_or_else(|| "points".into())),
        );
        m.insert("gradingStandard".into(), grading_standard);
        m.insert("groupCategoryId".into(), a.group_category_id.map(|n| json!(n)).unwrap_or(Value::Null));
        m.insert("hasSubmittedSubmissions".into(), Value::Bool(has_subs));
        m.insert("lockAt".into(), opt_iso8601(a.lock_at));
        m.insert("name".into(), str_val(a.title.as_deref()));
        m.insert(
            "omitFromFinalGrade".into(),
            a.omit_from_final_grade.map(Value::Bool).unwrap_or(Value::Null),
        );
        m.insert("suppressAssignment".into(), Value::Bool(a.suppress_assignment == Some(true)));
        m.insert("pointsPossible".into(), f64_val(a.points_possible));
        m.insert("position".into(), a.position.map(|n| json!(n)).unwrap_or(Value::Null));
        m.insert("published".into(), Value::Bool(a.workflow_state == "published"));
        m.insert("state".into(), Value::String(a.workflow_state.clone()));
        m.insert("unlockAt".into(), opt_iso8601(a.unlock_at));
        m.insert("updatedAt".into(), Value::String(iso8601(a.updated_at)));
        let mut ag = Map::new();
        ag.insert("_id".into(), id_val(a.assignment_group_id));
        ag.insert("name".into(), str_val(a.ag_name.as_deref()));
        ag.insert("groupWeight".into(), f64_val(a.ag_group_weight));
        m.insert("assignmentGroup".into(), Value::Object(ag));
        m.insert("scoreStatistic".into(), score_stat);
        m.insert("modules".into(), Value::Array(modules));
        m.insert("rubric".into(), rubric_val);
        m.insert("rubricAssociation".into(), rubric_assoc_val);
        m.insert("ltiAssetProcessorsConnection".into(), lti_procs_val);
        m.insert("submissionsConnection".into(), nodes(sub_nodes));
        nodes_out.push(Value::Object(m));
    }

    let mut pi = Map::new();
    pi.insert("endCursor".into(), str_val(page.end_cursor.as_deref()));
    pi.insert("hasPreviousPage".into(), Value::Bool(page.has_previous_page));
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert("startCursor".into(), str_val(page.start_cursor.as_deref()));
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes_out));
    conn.insert("pageInfo".into(), Value::Object(pi));
    let mut node = Map::new();
    node.insert("assignmentsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

#[allow(clippy::too_many_arguments)]
fn submission_json(
    s: &rdb::GradeSummarySub,
    submission_types: Option<&str>,
    anonymous_peer_reviews: Option<bool>,
    moderated_grading: Option<bool>,
    post_manually: bool,
    is_self: bool,
    is_grader: bool,
    me: i64,
    student_id: i64,
    comments: &[&rdb::SubCommentRow],
    participations: Option<&Vec<String>>,
    unread_rubric: bool,
    rubric_assessments: &[&rdb::SubRubricAssessmentRow],
    assessor_enrs: &HashMap<i64, Vec<String>>,
    rubric_crit_ids: &HashSet<String>,
    restrict_quant: bool,
    lti_ap: bool,
    lti_ap_disc: bool,
    for_student_lti: bool,
    lti_reports: &[&rdb::LtiAssetReportRow],
) -> Result<Value, Fallback> {
    if let Some(t) = s.submission_type.as_deref() {
        if !SUBMISSION_TYPES.contains(&t) {
            return Err(Fallback::raised(
                "GraphQL::Schema::Enum::UnresolvedValueError",
                format!("`{t}` is not a valid value for `AssignmentSubmissionType`"),
            ));
        }
    }
    let hidden = hide_grade(s, post_manually);
    let posted = s.posted_at.is_some();
    // `user_can_read_grade?`: grader, the student (when not hidden), or an observer once posted.
    let can_read_grade = is_grader || (!hidden && (is_self || posted));

    // `comments_excluding_drafts_for(current_user)`, attempt filter, then `:read`.
    let target_attempt = s.attempt.unwrap_or(0);
    let attempt_ok = |c: &rdb::SubCommentRow| -> bool {
        if target_attempt <= 1 {
            matches!(c.attempt, None | Some(0) | Some(1))
        } else {
            c.attempt == Some(target_attempt)
        }
    };
    let all_non_provisional = is_grader || (can_read_grade && !is_self);
    let mut comment_nodes = Vec::new();
    for c in comments {
        let draft = c.draft == Some(true);
        let hidden_c = c.hidden == Some(true);
        if draft || (!all_non_provisional && hidden_c) || !attempt_ok(c) {
            continue;
        }
        let ext_pending = s.workflow_state == "pending_review"
            && is_self
            && s.submitted_at.is_some()
            && submission_types == Some("external_tool");
        if ext_pending && !is_grader && c.author_id != Some(me) {
            continue;
        }
        let visible = if c.assessment_request_id.is_some() {
            is_grader || c.author_id == Some(me) || (!hidden_c && (is_self || posted))
        } else {
            is_grader || c.author_id == Some(me) || s.posted_comments_at.is_some() || (!hidden_c && posted)
        };
        if !visible {
            continue;
        }
        let hide_author = !is_grader
            && c.author_id != Some(me)
            && (c.anonymous == Some(true)
                || (anonymous_peer_reviews == Some(true) && c.assessment_request_id.is_some()));
        let author = if hide_author {
            Value::Null
        } else {
            match c.author_id {
                None => Value::Null,
                Some(_) => {
                    let mut au = Map::new();
                    au.insert("name".into(), str_val(c.author_name.as_deref()));
                    au.insert(
                        "shortName".into(),
                        str_val(c.author_short_name.as_deref().or(c.author_name.as_deref())),
                    );
                    Value::Object(au)
                }
            }
        };
        let mut cm = Map::new();
        cm.insert("_id".into(), Value::String(c.id.to_string()));
        cm.insert("comment".into(), plain_comment(c.comment.as_deref()));
        cm.insert("createdAt".into(), Value::String(iso8601(c.created_at)));
        cm.insert("author".into(), author);
        comment_nodes.push(Value::Object(cm));
    }

    // `Submission#read_state(current_user)`
    let read_state = match participations {
        Some(states) if !states.is_empty() => {
            if states.iter().any(|w| w == "unread") { "unread" } else { "read" }
        }
        _ => {
            if !posted {
                "read"
            } else if s.grade.is_some() || s.score.is_some() {
                "unread"
            } else if comments.iter().any(|c| {
                c.draft != Some(true) && c.hidden != Some(true) && c.author_id != Some(student_id)
            }) {
                "unread"
            } else {
                "read"
            }
        }
    };

    // `rubricAssessmentsConnection`
    let mut ra_nodes = Vec::new();
    for ra in rubric_assessments {
        if ra.artifact_attempt != s.attempt {
            continue;
        }
        let is_grading_ra = ra.assessment_type.as_deref() == Some("grading");
        if is_grading_ra && !can_read_grade {
            continue;
        }
        let can_read_assessor = is_grader
            || ra.assessor_id == Some(me)
            || (anonymous_peer_reviews != Some(true) && moderated_grading != Some(true));
        let assessor_val = match ra.assessor_id {
            Some(aid) if can_read_assessor => {
                let enrs: Vec<Value> = assessor_enrs
                    .get(&aid)
                    .map(|v| {
                        v.iter()
                            .map(|t| {
                                let mut em = Map::new();
                                em.insert("type".into(), Value::String(t.clone()));
                                Value::Object(em)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut am = Map::new();
                am.insert("_id".into(), Value::String(aid.to_string()));
                am.insert("name".into(), str_val(ra.assessor_name.as_deref()));
                am.insert(
                    "shortName".into(),
                    str_val(ra.assessor_short_name.as_deref().or(ra.assessor_name.as_deref())),
                );
                am.insert("enrollments".into(), Value::Array(enrs));
                Value::Object(am)
            }
            _ => Value::Null,
        };
        let ratings_val = match ra.data.as_deref() {
            None => Value::Null,
            Some(raw) => match yaml::decode(raw) {
                Ok(Yaml::Array(items)) => {
                    let mut out = Vec::with_capacity(items.len());
                    for item in &items {
                        let ystr = |k: &str| -> Option<String> {
                            item.get(k).and_then(|v| match v {
                                Yaml::Str(s) | Yaml::Symbol(s) => Some(s.clone()),
                                Yaml::Int(n) => Some(n.to_string()),
                                Yaml::BigInt(n) => Some(n.to_string()),
                                _ => None,
                            })
                        };
                        let yf64 = |k: &str| -> Option<f64> {
                            item.get(k).and_then(|v| match v {
                                Yaml::Float(f) => Some(*f),
                                Yaml::Int(n) => Some(*n as f64),
                                Yaml::BigDecimal(s) => yaml::parse_bigdecimal(s).ok(),
                                _ => None,
                            })
                        };
                        let crit_id = ystr("criterion_id");
                        let crit_val = crit_id
                            .as_ref()
                            .filter(|cid| rubric_crit_ids.is_empty() || rubric_crit_ids.contains(*cid))
                            .map(|cid| {
                                let mut cm = Map::new();
                                cm.insert("_id".into(), Value::String(cid.clone()));
                                Value::Object(cm)
                            })
                            .unwrap_or(Value::Null);
                        let outcome_val = ystr("learning_outcome_id")
                            .map(|oid| {
                                let mut om = Map::new();
                                om.insert("_id".into(), Value::String(oid));
                                Value::Object(om)
                            })
                            .unwrap_or(Value::Null);
                        let mut rm = Map::new();
                        rm.insert("_id".into(), str_val(ystr("id").as_deref()));
                        rm.insert("criterion".into(), crit_val);
                        rm.insert("comments".into(), str_val(ystr("comments").as_deref()));
                        rm.insert("comments_html".into(), str_val(ystr("comments_html").as_deref()));
                        rm.insert("description".into(), str_val(ystr("description").as_deref()));
                        rm.insert("outcome".into(), outcome_val);
                        rm.insert("points".into(), f64_val(yf64("points")));
                        rm.insert(
                            "artifactAttempt".into(),
                            json!(ra.artifact_attempt.unwrap_or(0)),
                        );
                        rm.insert("rubricAssessmentId".into(), Value::String(ra.id.to_string()));
                        out.push(Value::Object(rm));
                    }
                    Value::Array(out)
                }
                _ => Value::Null,
            },
        };
        let assoc_val = match ra.rubric_association_id {
            Some(raid) => {
                let mut am = Map::new();
                am.insert("_id".into(), Value::String(raid.to_string()));
                am.insert(
                    "hide_points".into(),
                    Value::Bool(ra.ra_hide_points.unwrap_or(false) || restrict_quant),
                );
                am.insert(
                    "hide_score_total".into(),
                    Value::Bool(ra.ra_hide_score_total.unwrap_or(false)),
                );
                am.insert(
                    "use_for_grading".into(),
                    Value::Bool(ra.ra_use_for_grading.unwrap_or(false)),
                );
                Value::Object(am)
            }
            None => Value::Null,
        };
        let mut ram = Map::new();
        ram.insert("_id".into(), Value::String(ra.id.to_string()));
        ram.insert("artifactAttempt".into(), json!(ra.artifact_attempt.unwrap_or(0)));
        ram.insert("assessment_type".into(), str_val(ra.assessment_type.as_deref()));
        ram.insert("assessor".into(), assessor_val);
        ram.insert("data".into(), ratings_val);
        ram.insert("rubric_association".into(), assoc_val);
        ram.insert("score".into(), f64_val(ra.score));
        ra_nodes.push(Value::Object(ram));
    }

    // `ltiAssetReportsConnection(first: 10, latest: true)`
    let lti_reports_val = if !lti_ap
        || (s.submission_type.as_deref() == Some("discussion_topic") && !lti_ap_disc)
    {
        Value::Null
    } else {
        super::assets::reports(lti_reports.iter().copied(), for_student_lti, super::assets::View::Course, false)
    };

    let mut m = Map::new();
    m.insert("_id".into(), Value::String(s.id.to_string()));
    m.insert("autoGradeResultPresent".into(), Value::Bool(s.auto_grade_result_present));
    m.insert(
        "customGradeStatus".into(),
        Value::String(s.custom_status_name.clone().unwrap_or_default()),
    );
    m.insert("gradingStatus".into(), grading_status(s));
    m.insert(
        "grade".into(),
        if can_read_grade { str_val(s.grade.as_deref()) } else { Value::Null },
    );
    m.insert(
        "score".into(),
        if can_read_grade { f64_val(s.score) } else { Value::Null },
    );
    m.insert("gradingPeriodId".into(), id_val(s.grading_period_id));
    m.insert("hasUnreadRubricAssessment".into(), Value::Bool(unread_rubric));
    m.insert("hideGradeFromStudent".into(), Value::Bool(hidden));
    m.insert("readState".into(), Value::String(read_state.into()));
    m.insert("late".into(), Value::Bool(late(s)));
    m.insert("updatedAt".into(), Value::String(iso8601(s.updated_at)));
    m.insert("excused".into(), Value::Bool(excused(s)));
    m.insert("studentEnteredScore".into(), f64_val(s.student_entered_score));
    m.insert("state".into(), Value::String(s.workflow_state.clone()));
    m.insert("submissionType".into(), str_val(s.submission_type.as_deref()));
    m.insert("commentsConnection".into(), nodes(comment_nodes));
    m.insert("rubricAssessmentsConnection".into(), nodes(ra_nodes));
    m.insert("ltiAssetReportsConnection".into(), lti_reports_val);
    m.insert("submittedAt".into(), opt_iso8601(s.submitted_at));
    Ok(Value::Object(m))
}

/// `GetProgressOverview` (widget dashboard progress widget): `courses(ids:)`
/// with `submissionStatistics(observedUserId:)`.
async fn get_progress_overview(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let ids = super::helpers::list_items(req.variables.get("courseIds"));
    // `relay_or_legacy_ids_prepare_func`, then `Course.where(id: ids)`. The
    // prepare stops at the first id that isn't base64 (`Invalid input` on
    // `courses`) or is a relay id of another type (the list's `each` 500).
    let mut course_ids = Vec::new();
    for v in ids {
        let raw = &super::helpers::id_text(v);
        let id = match super::helpers::list_id(raw, "Course") {
            ListId::Id(id) => id,
            ListId::WrongType => return Err(super::helpers::prepared_list_error()),
            ListId::InvalidInput => {
                let body = super::helpers::field_invalid_input(&req.raw_query, "courses", raw);
                return Ok(req.call.json(body));
            }
        };
        if id != crate::api::find::NO_ROW && !course_ids.contains(&id) {
            course_ids.push(id);
        }
    }
    // `observed_user_id.present?`, then `student.id.to_s == observed_user_id`:
    // only the canonical digits match a student (`Some(None)` matches none).
    let observed = match var_id_str(req, "observedUserId")? {
        None => None,
        Some(s) if s.is_empty() => None,
        Some(s) => Some(s.parse::<i64>().ok().filter(|id| id.to_string() == s)),
    };
    // `accessible_courses_by_ids`: the readable courses
    let mut readable = Vec::new();
    for &cid in &course_ids {
        if gdb::find_course(pool, cid).await.map_err(db_err)?.is_some() && course_rights(req, cid).await?.0 {
            readable.push(cid);
        }
    }
    if readable.is_empty() {
        let mut data = Map::new();
        data.insert("courses".into(), Value::Array(vec![]));
        return Ok(req.call.json(data_response(data)));
    }
    // `sort_by! { Canvas::ICU.collation_key(course.nickname_for(user)) }`.
    let mut named: Vec<(i64, Option<String>, Option<String>, Option<String>)> = Vec::new();
    for &cid in &readable {
        let (name, code, settings) = rdb::course_name_code_settings(pool, cid)
            .await
            .map_err(db_err)?
            .unwrap_or((None, None, None));
        let alt = settings
            .as_deref()
            .and_then(|s| yaml::decode(s).ok())
            .and_then(|v| {
                v.get("alt_name")
                    .or_else(|| v.get("friendly_name"))
                    .and_then(|x| x.as_str().map(str::to_string))
            })
            .filter(|s| !s.is_empty());
        named.push((cid, name, code, alt));
    }
    if readable.len() > 1 {
        let prefs = rdb::user_preferences_raw(pool, me).await.map_err(db_err)?;
        let prefs = crate::routes::users::decode_prefs_hash(prefs.as_deref())?;
        let nicks = crate::routes::dashboard::read_all_nicknames(pool, me, &prefs).await?;
        let key = |cid: i64, name: &Option<String>, alt: &Option<String>| {
            nicks
                .get(&cid)
                .cloned()
                .or_else(|| alt.clone())
                .or_else(|| name.clone())
                .unwrap_or_default()
        };
        let keys: Vec<String> = named.iter().map(|(c, n, _, a)| key(*c, n, a)).collect();
        let order = rdb::icu_order(pool, &keys).await.map_err(db_err)?;
        named.sort_by_key(|(c, n, _, a)| (order.iter().position(|k| *k == key(*c, n, a)), *c));
    }
    let mut out = Vec::new();
    for (course_id, name, code, _) in named {
        out.push(progress_course(req, course_id, observed, name, code).await?);
    }
    let mut data = Map::new();
    data.insert("courses".into(), Value::Array(out));
    Ok(req.call.json(data_response(data)))
}

/// One `GetProgressOverview` course with its `submissionStatistics`.
async fn progress_course(
    req: &GqlRequest,
    course_id: i64,
    observed: Option<Option<i64>>,
    name: Option<String>,
    code: Option<String>,
) -> Result<Value, Fallback> {
    use super::ops_dashboard::{submission_is_graded, submission_is_missing, stat_seconds_late};
    use canvas_db::graphql_dashboard as gdash;
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let now = req.call.ctx.clock.now_naive();
    // `submission_statistics(observed_user_id:)`
    let mut students: Vec<i64> = gdash::observed_students_in_courses(pool, me, &[course_id])
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(_, sid)| sid)
        .collect();
    students.dedup();
    if let Some(o) = observed {
        students.retain(|s| Some(*s) == o);
    }
    let target: Option<i64> = if !students.is_empty() {
        // `ObserverCourseSubmissionDataLoader`
        match observed {
            Some(o) => o,
            None => super::helpers::selected_observed_student(
                req.cookie_header.as_deref(),
                me,
                &students,
            ),
        }
    } else if observed.is_none() {
        // `CourseSubmissionDataLoader`: the user's own submissions.
        Some(me)
    } else {
        None
    };
    let stats = match target {
        None => Value::Null,
        Some(uid) => {
            let subs = gdash::stat_submissions_for_user_courses(pool, uid, &[course_id])
                .await
                .map_err(db_err)?;
            let (mut graded_n, mut not_graded_n, mut missing_n, mut due_n) = (0i64, 0i64, 0i64, 0i64);
            let current_gp = canvas_db::dashboard_rows::current_grading_period_ids_for_courses(pool, &[course_id], now)
                .await
                .map_err(db_err)?
                .get(&course_id)
                .copied()
                .flatten();
            for s in &subs {
                let secs = stat_seconds_late(req, s, now).await?;
                let missing = submission_is_missing(
                    s.excused,
                    s.custom_grade_status_id,
                    s.grader_id,
                    s.late_policy_status.as_deref(),
                    s.submitted_at,
                    secs,
                    s.cached_quiz_lti,
                    s.is_quiz_lti_tag,
                    s.submission_types.as_deref(),
                );
                let submitted = s.workflow_state == "submitted";
                let pending = s.workflow_state == "pending_review";
                let graded = submission_is_graded(s.excused, s.score, &s.workflow_state);
                let exc = s.excused == Some(true);
                if graded || exc {
                    graded_n += 1;
                }
                if !exc && (submitted || pending) && !graded {
                    not_graded_n += 1;
                }
                if missing && current_gp.is_none_or(|gp| s.grading_period_id == Some(gp)) {
                    missing_n += 1;
                }
                if s.cached_due_date.is_some_and(|d| d > now) && !submitted && !graded && !exc && !missing {
                    due_n += 1;
                }
            }
            let mut m = Map::new();
            m.insert("submittedAndGradedCount".into(), json!(graded_n));
            m.insert("submittedNotGradedCount".into(), json!(not_graded_n));
            m.insert("missingSubmissionsCount".into(), json!(missing_n));
            m.insert("submissionsDueCount".into(), json!(due_n));
            Value::Object(m)
        }
    };
    let mut c = Map::new();
    c.insert("_id".into(), Value::String(course_id.to_string()));
    c.insert("name".into(), str_val(name.as_deref()));
    c.insert("courseCode".into(), str_val(code.as_deref()));
    c.insert("submissionStatistics".into(), stats);
    Ok(Value::Object(c))
}

/// Static validation errors for a document whose only root field this schema
/// doesn't define (`GetEducatorContentQuality` asks for `educatorContentQuality`,
/// which only exists in newer Canvas). graphql-ruby skips the field's selections,
/// so every declared variable and fragment is also reported unused. `suggestion`
/// is Ruby DidYouMean's pick among the root type's fields. Locations are line and
/// column in the raw document, as graphql-ruby reports them.
fn undefined_root_field(req: &GqlRequest, field: &str, suggestion: Option<&str>) -> Outcome {
    use async_graphql_parser::types::{DocumentOperations, OperationType};
    let doc = async_graphql_parser::parse_query(&req.raw_query).map_err(|_| Fallback::NOT_FOUND)?;
    let op = match &doc.operations {
        DocumentOperations::Single(op) => op,
        DocumentOperations::Multiple(ops) => ops.values().next().ok_or(Fallback::NOT_FOUND)?,
    };
    let (kind, type_name) = match op.node.ty {
        OperationType::Mutation => ("mutation", "Mutation"),
        OperationType::Subscription => ("subscription", "Subscription"),
        OperationType::Query => ("query", "Query"),
    };
    let op_path = format!("{kind} {}", req.op_name);
    let (line, col) = super::helpers::field_path_pos(&req.raw_query, &[field]).unwrap_or((1, 1));
    let hint = suggestion.map(|s| format!(" (Did you mean `{s}`?)")).unwrap_or_default();
    let mut errors = vec![json!({
        "message": format!("Field '{field}' doesn't exist on type '{type_name}'{hint}"),
        "locations": [{"line": line, "column": col}],
        "path": [op_path, field],
        "extensions": {"code": "undefinedField", "typeName": type_name, "fieldName": field},
    })];
    for var in &op.node.variable_definitions {
        let name = var.node.name.node.as_str();
        errors.push(json!({
            "message": format!("Variable ${name} is declared by {} but not used", req.op_name),
            "locations": [{"line": op.pos.line, "column": op.pos.column}],
            "path": [op_path],
            "extensions": {"code": "variableNotUsed", "variableName": name},
        }));
    }
    let mut frags: Vec<_> = doc.fragments.iter().collect();
    frags.sort_by_key(|(_, f)| (f.pos.line, f.pos.column));
    for (name, frag) in frags {
        errors.push(json!({
            "message": format!("Fragment {name} was defined, but not used"),
            "locations": [{"line": frag.pos.line, "column": frag.pos.column}],
            "path": [format!("fragment {name}")],
            "extensions": {"code": "useAndDefineFragment", "fragmentName": name.as_str()},
        }));
    }
    Ok(req.call.json(json!({ "errors": errors })))
}

// ============================================================================
// StudentContextCard (from the wave 11 WIP, `ui/features/context_cards`)
// ============================================================================

mod scc_helpers {
    use serde_json::{Map, Value};

    pub fn add_typename(map: &mut Map<String, Value>, include: bool, name: &str) {
        if include {
            map.insert("__typename".into(), Value::String(name.into()));
        }
    }

    pub fn opt_str(v: Option<String>) -> Value {
        v.map(Value::String).unwrap_or(Value::Null)
    }

    pub fn opt_f64(v: Option<f64>) -> Value {
        v.and_then(serde_json::Number::from_f64)
            .map_or(Value::Null, Value::Number)
    }
}

/// What the context card reads for one course: the `course` root field
/// and the user's `enrollments(courseId:)` both name it.
struct SccFacts {
    readable: bool,
    become_user: bool,
    manage_grades: bool,
    send_messages: bool,
    view_all_grades: bool,
    read_grades: bool,
    read_reports: bool,
    manage_tags: bool,
    /// `CourseVisibleStudentUserIdsLoader` holds the student.
    student_visible: bool,
    /// `differentiation_tags`: the course's account allows assigning tags.
    allow_tags: bool,
    /// `Enrollment#grants_right?(viewer, :read)` per enrollment id.
    enrollment_read: HashMap<i64, bool>,
    /// `enrollment.user.grants_right?(viewer, :read_as_parent)`.
    read_as_parent: bool,
    user_visible: bool,
}

/// `StudentContextCard`. `$courseId` is read four ways (`course(id:)`, and
/// `courseId:` on `enrollments`, `differentiationTagsConnection` and
/// `summaryAnalytics`), `$studentId` two (`legacyNode(_id:)` and the
/// `studentIds` list prepare); each read answers on its own.
async fn handle_student_context_card(req: &GqlRequest, include_typename: bool) -> Outcome {
    use super::helpers::{IdArg, Prepared, id_arg, invalid_input_error, loader_id, prepare_relay_or_legacy_id};
    let Some(raw_cid) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let Some(raw_sid) = var_id(&req.variables, "studentId") else {
        return required_variable(req, "studentId");
    };
    let doc = req.raw_query.as_str();
    let pool = req.call.ctx.app.db.default_pool();
    let viewer = req.user_id;

    // `submissionsConnection(studentIds: [$studentId])`, once a course
    // renders: an id of another type is the list prepare's `each` 500.
    let sub_student: Result<i64, bool> = match prepare_relay_or_legacy_id(&raw_sid, "User") {
        Prepared::Id(t) => Ok(crate::routes::calendar::ruby_to_i_underscores(&t)),
        Prepared::WrongType => Err(true),
        Prepared::InvalidInput => Err(false),
    };
    // `courseId:` on the user's fields: `where(course_id:)` of the prepared
    // text; another type's id is an error object no row matches.
    // Not base64: `Invalid input` on `course` and on the user's (non-null)
    // `enrollments`, which nulls the user.
    let mut course_invalid = false;
    let field_course: Option<i64> = match prepare_relay_or_legacy_id(&raw_cid, "Course") {
        Prepared::Id(t) => crate::api::find::where_id(&t),
        Prepared::WrongType => None,
        Prepared::InvalidInput => {
            course_invalid = true;
            None
        }
    };
    let root_course = match id_arg(&raw_cid, "Course") {
        Some(IdArg::Id(id)) => gdb::find_course(pool, id).await.map_err(super::raised::db_err)?,
        Some(IdArg::Null) | Some(IdArg::InvalidInput) | None => None,
    };
    let field_course_row = match field_course {
        Some(id) if root_course.as_ref().is_some_and(|c| c.id == id) => root_course.clone(),
        Some(id) => gdb::find_course(pool, id).await.map_err(super::raised::db_err)?,
        None => None,
    };
    let node_student = loader_id(req, &raw_sid, "User").await?;
    let student_row = match node_student {
        Some(id) => gw6::find_context_card_user(pool, id).await.map_err(super::raised::db_err)?,
        None => None,
    };
    let student_id = student_row.as_ref().map(|u| u.id);
    let shared = match student_id {
        Some(t) if t != viewer => canvas_policy::enrollment_facts::node_user_shared_course_ids(pool, viewer, t)
            .await
            .map_err(super::raised::db_err)?,
        _ => Vec::new(),
    };
    let enrollments = match (student_id, &field_course_row) {
        (Some(t), Some(c)) => gw6::student_context_card_enrollments(pool, c.id, t)
            .await
            .map_err(super::raised::db_err)?,
        _ => Vec::new(),
    };

    let mut users = vec![UserId(viewer)];
    users.extend(student_id.map(UserId));
    let mut courses: Vec<CourseId> = shared.clone();
    let mut accounts = Vec::new();
    for c in root_course.iter().chain(field_course_row.iter()) {
        courses.push(CourseId(c.id));
        accounts.extend([AccountId(c.account_id), AccountId(c.root_account_id)]);
    }
    let scope = GroupScope { users, courses, accounts, ..Default::default() };
    let facts = load_groups(pool, &scope).await.map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let enrollment_ids: Vec<i64> = enrollments.iter().map(|e| e.id).collect();
    let course_facts = |c: Option<i64>, f: &dyn canvas_policy::Features| -> SccFacts {
        let facts = &facts;
        let shared = &shared;
        let enrollment_ids = &enrollment_ids;
        {
            let p = Policy::new(facts, f, now);
            let u = Some(UserId(viewer));
            let user_visible = student_id.is_some_and(|t| p.node_user_visible(UserId(viewer), UserId(t), shared));
            let read_as_parent = student_id
                .and_then(|t| facts.users.get(&UserId(t)))
                .is_some_and(|t| p.grants(t, u, "read_as_parent"));
            let Some(c) = c.and_then(|c| facts.courses.get(&CourseId(c))) else {
                return SccFacts {
                    readable: false,
                    become_user: false,
                    manage_grades: false,
                    send_messages: false,
                    view_all_grades: false,
                    read_grades: false,
                    read_reports: false,
                    manage_tags: false,
                    student_visible: false,
                    allow_tags: false,
                    enrollment_read: HashMap::new(),
                    read_as_parent,
                    user_visible,
                };
            };
            let become_user = facts
                .accounts
                .get(&c.root_account)
                .is_some_and(|acc| p.grants(acc, u, "become_user"));
            let enrollment_read = enrollment_ids
                .iter()
                .map(|id| (*id, facts.group_facts.enrollments.get(id).is_some_and(|e| p.grants(e, u, "read"))))
                .collect();
            SccFacts {
                readable: p.grants(c, u, "read"),
                become_user,
                manage_grades: p.grants(c, u, "manage_grades"),
                send_messages: p.grants(c, u, "send_messages"),
                view_all_grades: p.grants(c, u, "view_all_grades"),
                read_grades: p.grants(c, u, "read_grades"),
                read_reports: p.grants(c, u, "read_reports"),
                manage_tags: ["manage_tags_add", "manage_tags_manage", "manage_tags_delete"]
                    .iter()
                    .any(|r| p.grants(c, u, r)),
                student_visible: sub_student.is_ok_and(|s| p.students_visible_to_priors_contains(c, u, UserId(s))),
                allow_tags: p.inherited_setting(c.account, "allow_assign_to_differentiation_tags", false).0,
                enrollment_read,
                read_as_parent,
                user_visible,
            }
        }
    };
    let rc = flags
        .settle(&env, |f| course_facts(root_course.as_ref().map(|c| c.id), f))
        .await
        .map_err(super::raised::db_err)?;
    let fc = flags
        .settle(&env, |f| course_facts(field_course_row.as_ref().map(|c| c.id), f))
        .await
        .map_err(super::raised::db_err)?;

    let mk_invalid = |path: &[&str], raw: &str| invalid_input_error(doc, path, raw);
    let mut errors: Vec<Value> = Vec::new();
    if course_invalid {
        errors.push(mk_invalid(&["course"], &raw_cid));
        if student_row.is_some() && fc.user_visible {
            errors.push(mk_invalid(&["user", "enrollments"], &raw_cid));
        }
    }
    let course_val = match root_course.as_ref().filter(|_| rc.readable) {
        None => Value::Null,
        Some(course) => {
            let course_settings = course.settings.as_deref().and_then(|s| yaml::decode(s).ok());
            let setting_bool = |key: &str| -> bool {
                course_settings
                    .as_ref()
                    .and_then(|v| v.get(key))
                    .map(|v| match v {
                        YVal::Bool(b) => *b,
                        YVal::Str(s) => s == "true" || s == "1",
                        _ => false,
                    })
                    .unwrap_or(false)
            };
            let course_target = Target::load(&env, canvas_db::feature_flags::ContextRef::Course(course.id))
                .await
                .map_err(super::raised::db_err)?
                .ok_or(Fallback::NOT_FOUND)?;
            let fgo_enabled = env.feature_enabled(&course_target, "final_grades_override").await.unwrap_or(false);
            let allow_final_grade_override = fgo_enabled && setting_bool("allow_final_grade_override");

            let sub_conn = match sub_student {
                Err(true) => return Err(super::helpers::prepared_list_error()),
                Err(false) => {
                    errors.push(mk_invalid(&["course", "submissionsConnection"], &raw_sid));
                    Value::Null
                }
                Ok(s) => {
                    let allowed = if rc.manage_grades || rc.view_all_grades {
                        rc.student_visible
                    } else {
                        rc.read_grades && s == viewer
                    };
                    let subs = if allowed {
                        gw6::student_context_card_submissions(pool, course.id, s, 10)
                            .await
                            .map_err(super::raised::db_err)?
                    } else {
                        Vec::new()
                    };
                    let mut sub_edges = Vec::with_capacity(subs.len());
                    for s in subs {
                        let can_see_grade = rc.manage_grades || rc.view_all_grades || s.posted_at.is_some();
                        let mut u_obj = Map::new();
                        u_obj.insert("_id".into(), Value::String(s.user_id.to_string()));
                        add_typename(&mut u_obj, include_typename, "User");
                        let mut a_obj = Map::new();
                        a_obj.insert("name".into(), s.assignment_name.map(Value::String).unwrap_or(Value::Null));
                        a_obj.insert(
                            "html_url".into(),
                            Value::String(format!(
                                "{}/courses/{}/assignments/{}",
                                req.call.origin, course.id, s.assignment_id
                            )),
                        );
                        a_obj.insert("points_possible".into(), opt_f64(s.points_possible));
                        add_typename(&mut a_obj, include_typename, "Assignment");
                        let mut node_obj = Map::new();
                        node_obj.insert("id".into(), Value::String(encode_relay_id("Submission", s.id)));
                        node_obj.insert("score".into(), if can_see_grade { opt_f64(s.score) } else { Value::Null });
                        node_obj.insert("grade".into(), if can_see_grade { opt_str(s.grade) } else { Value::Null });
                        node_obj.insert("excused".into(), Value::Bool(s.excused));
                        node_obj.insert("user".into(), Value::Object(u_obj));
                        node_obj.insert("assignment".into(), Value::Object(a_obj));
                        add_typename(&mut node_obj, include_typename, "Submission");
                        let mut edge_obj = Map::new();
                        edge_obj.insert("submission".into(), Value::Object(node_obj));
                        add_typename(&mut edge_obj, include_typename, "SubmissionEdge");
                        sub_edges.push(Value::Object(edge_obj));
                    }
                    let mut sub_conn = Map::new();
                    sub_conn.insert("edges".into(), Value::Array(sub_edges));
                    add_typename(&mut sub_conn, include_typename, "SubmissionConnection");
                    Value::Object(sub_conn)
                }
            };

            let mut perms_obj = Map::new();
            perms_obj.insert("become_user".into(), Value::Bool(rc.become_user));
            perms_obj.insert("manage_grades".into(), Value::Bool(rc.manage_grades));
            perms_obj.insert("send_messages".into(), Value::Bool(rc.send_messages));
            perms_obj.insert("view_all_grades".into(), Value::Bool(rc.view_all_grades));
            perms_obj.insert("view_analytics".into(), Value::Bool(false));
            add_typename(&mut perms_obj, include_typename, "CoursePermissions");

            let mut course_obj = Map::new();
            course_obj.insert("_id".into(), Value::String(course.id.to_string()));
            course_obj.insert("name".into(), opt_str(course.name.clone()));
            course_obj.insert("allowFinalGradeOverride".into(), Value::Bool(allow_final_grade_override));
            course_obj.insert("permissions".into(), Value::Object(perms_obj));
            course_obj.insert("submissionsConnection".into(), sub_conn);
            add_typename(&mut course_obj, include_typename, "Course");
            Value::Object(course_obj)
        }
    };

    // A projected card may select the same user twice and ask for
    // enrollments on only one alias. Let the executor bubble its error
    // through the affected selection after mapping aliases.
    let user_val = match student_row.filter(|_| fc.user_visible && (!course_invalid || req.projected_fields.is_some())) {
        None => Value::Null,
        Some(u) => {
            let self_view = u.id == viewer;
            let enrollments: Vec<_> = enrollments
                .into_iter()
                .filter(|e| self_view || fc.enrollment_read.get(&e.id).copied().unwrap_or(false))
                .collect();
            let mut enr_vals = Vec::new();
            if let Some(course) = field_course_row.as_ref().filter(|_| !enrollments.is_empty()) {
                let course_settings = course.settings.as_deref().and_then(|s| yaml::decode(s).ok());
                let hide_final_grades = course_settings
                    .as_ref()
                    .and_then(|v| v.get("hide_final_grades"))
                    .is_some_and(|v| match v {
                        YVal::Bool(b) => *b,
                        YVal::Str(s) => s == "true" || s == "1",
                        _ => false,
                    });
                let scheme_info: Option<(Vec<(String, f64)>, bool, f64)> =
                    match canvas_db::graphql_w12_writes::course_grading_facts(pool, course.id)
                        .await
                        .map_err(super::raised::db_err)?
                    {
                        Some((_, _, Some(0))) => Some((
                            canvas_db::grading_config_rows::DEFAULT_GRADING_SCHEME
                                .iter()
                                .map(|(n, v)| ((*n).to_string(), *v))
                                .collect(),
                            false,
                            1.0,
                        )),
                        Some((account_id, _, gs_id)) => {
                            match canvas_db::graphql_w12_writes::effective_grading_standard(pool, account_id, gs_id)
                                .await
                                .map_err(super::raised::db_err)?
                            {
                                Some((data, version, pb, sf)) => {
                                    canvas_db::grading_config_rows::parse_standard_data(data.as_deref(), version)
                                        .map(|s| (s, pb, sf))
                                }
                                None => None,
                            }
                        }
                        None => None,
                    };
                let to_grade = |score: Option<f64>| -> Option<String> {
                    let (scheme, pb, sf) = scheme_info.as_ref()?;
                    score.and_then(|s| canvas_db::grading_config_rows::score_to_grade(scheme, *pb, *sf, s))
                };
                // `Score#grants_right?(viewer, :read)`
                let can_see_grades = fc.manage_grades
                    || fc.view_all_grades
                    || (self_view && !hide_final_grades)
                    || fc.read_as_parent;
                let can_see_activity = self_view || fc.read_reports;
                for e in &enrollments {
                    let sec_val = match e.section_name.as_deref() {
                        Some(sn) => {
                            let mut sm = Map::new();
                            sm.insert("name".into(), Value::String(sn.to_string()));
                            add_typename(&mut sm, include_typename, "Section");
                            Value::Object(sm)
                        }
                        None => Value::Null,
                    };
                    let grades_val = if can_see_grades {
                        let mut gm = Map::new();
                        gm.insert("current_grade".into(), opt_str(to_grade(e.current_score)));
                        gm.insert("current_score".into(), opt_f64(e.current_score));
                        gm.insert("override_grade".into(), opt_str(to_grade(e.override_score)));
                        gm.insert("override_score".into(), opt_f64(e.override_score));
                        add_typename(&mut gm, include_typename, "Grades");
                        Value::Object(gm)
                    } else {
                        Value::Null
                    };
                    let mut em = Map::new();
                    em.insert(
                        "last_activity_at".into(),
                        if can_see_activity { opt_iso8601(e.last_activity_at) } else { Value::Null },
                    );
                    em.insert("state".into(), Value::String(e.workflow_state.clone()));
                    em.insert("section".into(), sec_val);
                    em.insert("grades".into(), grades_val);
                    add_typename(&mut em, include_typename, "Enrollment");
                    enr_vals.push(Value::Object(em));
                }
            }

            // `DifferentiationTagsLoader`: `Course.active.find_by(id:)`, the
            // account setting, a manage_tags right; a user with no tags is nil.
            let tags_course = field_course_row.as_ref().filter(|c| c.workflow_state != "deleted");
            let tags = match tags_course {
                Some(c) if fc.allow_tags && fc.manage_tags => gw6::student_differentiation_tags(pool, c.id, u.id)
                    .await
                    .map_err(super::raised::db_err)?,
                _ => Vec::new(),
            };
            let diff_tags_val = if tags.is_empty() {
                Value::Null
            } else {
                let edges: Vec<Value> = tags
                    .into_iter()
                    .map(|t| {
                        let single = t.category_group_count == 1
                            && t.category_first_group_name.is_some()
                            && t.category_first_group_name == t.category_name;
                        let mut gc = Map::new();
                        gc.insert("name".into(), opt_str(t.category_name));
                        gc.insert("singleTag".into(), Value::Bool(single));
                        add_typename(&mut gc, include_typename, "GroupSet");
                        let mut g = Map::new();
                        g.insert("_id".into(), Value::String(t.group_id.to_string()));
                        g.insert("name".into(), opt_str(t.group_name));
                        g.insert("groupCategory".into(), Value::Object(gc));
                        add_typename(&mut g, include_typename, "Group");
                        let mut gm = Map::new();
                        gm.insert("group".into(), Value::Object(g));
                        add_typename(&mut gm, include_typename, "GroupMembership");
                        let mut edge = Map::new();
                        edge.insert("node".into(), Value::Object(gm));
                        add_typename(&mut edge, include_typename, "GroupMembershipEdge");
                        Value::Object(edge)
                    })
                    .collect();
                let mut conn = Map::new();
                conn.insert("edges".into(), Value::Array(edges));
                add_typename(&mut conn, include_typename, "GroupMembershipConnection");
                Value::Object(conn)
            };

            let avatar_url: Option<String> = if u.avatar_image_url.as_deref().is_some_and(|s| !s.is_empty()) {
                super::ops_wave6::avatar_url_for_user(
                    req,
                    u.avatar_image_url.as_deref(),
                    u.avatar_image_source.as_deref(),
                    u.avatar_state.as_deref(),
                )
                .await?
            } else {
                None
            };
            let root_layout = canvas_db::accounts::layout(pool, req.call.ctx.domain_root_account.id)
                .await
                .map_err(super::raised::db_err)?;
            let can_add_pronouns = root_layout
                .as_ref()
                .and_then(|a| a.settings.as_deref())
                .and_then(|s| yaml::decode(s).ok())
                .and_then(|v| v.get("can_add_pronouns").cloned())
                .is_some_and(|v| matches!(v, YVal::Bool(true)));
            let mut uo = Map::new();
            uo.insert("_id".into(), Value::String(u.id.to_string()));
            uo.insert("pronouns".into(), if can_add_pronouns { opt_str(u.pronouns) } else { Value::Null });
            // `User#short_name`: `super || name`
            let short_name = match u.short_name {
                Some(sn) => Some(sn),
                None => rdb::user_name(pool, u.id).await.map_err(db_err)?,
            };
            uo.insert("short_name".into(), opt_str(short_name));
            uo.insert("avatar_url".into(), opt_str(avatar_url));
            uo.insert("enrollments".into(), Value::Array(enr_vals));
            uo.insert("differentiationTagsConnection".into(), diff_tags_val);
            uo.insert("analytics".into(), Value::Null);
            add_typename(&mut uo, include_typename, "User");
            Value::Object(uo)
        }
    };

    let mut data = Map::new();
    data.insert("course".into(), course_val);
    data.insert("user".into(), user_val);
    if errors.is_empty() {
        return Ok(req.call.json(data_response(data)));
    }
    let mut root = Map::new();
    root.insert("errors".into(), Value::Array(errors));
    root.insert("data".into(), Value::Object(data));
    Ok(req.call.json(Value::Object(root)))
}

// ============================================================================
// GetStudentAssignment (`ui/shared/assignments/graphql/student/Queries.js`):
// the assignments 2 student view, for the student who owns the submission.
// ============================================================================

fn obj(pairs: Vec<(&str, Value)>, typename: &str) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.into(), v);
    }
    m.insert("__typename".into(), Value::String(typename.into()));
    Value::Object(m)
}

/// `assignment(id:)` / `submission(id:)` (`GraphQLNodeLoader.load(ty)` of the
/// prepared id): `Ok(Some(id))` to load, `Ok(None)` for a null field (including
/// wrong Relay type), or `Err(error)` for `Invalid input` on field `key`.
pub(super) async fn node_id_arg(req: &GqlRequest, doc: &str, raw: &str, ty: &str, key: &str) -> Result<Result<Option<i64>, Value>, Fallback> {
    use super::helpers::{Prepared, invalid_input_error, loader_id, prepare_relay_or_legacy_id};
    Ok(match prepare_relay_or_legacy_id(raw, ty) {
        Prepared::Id(t) => Ok(loader_id(req, &t, ty).await?),
        Prepared::WrongType => Ok(None),
        Prepared::InvalidInput => {
            let err = invalid_input_error(doc, &[key], raw);
            Err(err)
        }
    })
}

/// `allowed_extensions` (`serialize :allowed_extensions, type: Array`).
pub(super) fn allowed_extensions(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Value::Array(vec![]));
    };
    let doc = crate::api::raised::yaml(raw)?;
    let list = match &doc {
        Yaml::Nil => return Ok(Value::Array(vec![])),
        Yaml::Array(list) => list,
        _ => {
            return Err(Fallback::raised(
                "ActiveRecord::SerializationTypeMismatch",
                "Attribute was supposed to be a Array".into(),
            ));
        }
    };
    let mut out = Vec::with_capacity(list.len());
    for v in list {
        let s = match v {
            Yaml::Nil => String::new(),
            Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
            Yaml::Int(n) => n.to_string(),
            Yaml::BigInt(n) => n.to_string(),
            Yaml::Float(f) => f.to_string(),
            Yaml::Bool(b) => b.to_string(),
            _ => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion into String".into(),
                ));
            }
        };
        out.push(Value::String(s));
    }
    Ok(Value::Array(out))
}

/// `submissionTypes`, `expectsSubmission` and `nonDigitalSubmission` from
/// `assignments.submission_types`.
pub(super) fn submission_type_fields(sub_types: &str) -> (Vec<Value>, bool, bool) {
    let types = sub_types
        .split(',')
        .filter(|t| SUBMISSION_TYPES.contains(t))
        .map(|t| Value::String(t.to_string()))
        .collect();
    let expects = !sub_types.is_empty()
        && !["on_paper", "external_tool"].contains(&sub_types)
        && !["none", "not_graded", "wiki_page"].contains(&sub_types);
    let non_digital = ["on_paper", "none", "not_graded", ""].contains(&sub_types.trim());
    (types, expects, non_digital)
}

/// `AssignmentType#grading_type`: the enum value, or null for one it lacks.
pub(super) fn grading_type_value(grading_type: Option<&str>) -> Value {
    grading_type.filter(|g| ALLOWED_GRADING_TYPES.contains(g)).map(|g| Value::String(g.into())).unwrap_or(Value::Null)
}

const ALLOWED_GRADING_TYPES: &[&str] =
    &["pass_fail", "percent", "letter_grade", "gpa_scale", "points", "not_graded"];
const LATE_POLICY_STATUSES: &[&str] = &["late", "missing", "extended", "none"];

pub(super) async fn assignment_can_read(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
) -> Result<(bool, bool), Fallback> {
    assignment_permission(req, a, "read").await
}

pub(super) async fn assignment_permission(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    right: &str,
) -> Result<(bool, bool), Fallback> {
    use canvas_policy::coursework_facts::{self, CourseworkScope};
    if a.context_type != "Course" || a.workflow_state == "deleted" {
        return Ok((false, false));
    }
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let viewer = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: vec![me],
        courses: vec![CourseId(a.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw = CourseworkScope {
        assignments: vec![a.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let read_as_admin = facts
                .courses
                .get(&CourseId(a.context_id))
                .is_some_and(|c| p.grants(c, viewer, "read_as_admin"));
            let can_read = facts
                .coursework
                .assignments
                .get(&a.id)
                .is_some_and(|af| p.grants(af, viewer, right));
            (can_read, read_as_admin)
        })
        .await
        .map_err(super::raised::db_err)
}

pub(super) async fn resolve_student_assignment_node(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    read_as_admin: bool,
    pending_unlock_touch: &mut Option<(i64, chrono::NaiveDateTime)>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let now = req.call.ctx.clock.now_naive();
    let course_id = a.context_id;
    let Some(course) = gdb::find_course(pool, course_id).await.map_err(db_err)? else {
        return Ok(Value::Null);
    };

    let (rubric, rubric_assoc, _) = assignment_rubric_json(req, a.id, &course, true).await?;

    // `low_level_locked_for?(current_user, check_policies: true)`
    let lock = if read_as_admin {
        None
    } else if a.unlock_at.is_some_and(|u| u > now) {
        if let Some(u) = a.unlock_at.filter(|u| *u < now + TimeDelta::hours(1)) {
            *pending_unlock_touch = Some((a.id, u));
        }
        Some(false) // locked, description hidden
    } else {
        let is_mod_locked = if a.could_be_locked == Some(true) {
            assignment_module_locked(req, a.context_id, a.id, me).await?
        } else {
            false
        };
        if is_mod_locked {
            Some(false)
        } else if a.lock_at.is_some_and(|l| l < now) {
            Some(true) // locked, `can_view: true`
        } else {
            None
        }
    };

    let description = match a.description.as_deref() {
        None => Value::Null,
        Some(d) if d.trim().is_empty() => Value::Null,
        Some(_) if lock == Some(false) => Value::Null,
        Some(d) => {
            let location = format!("assignment_{}", a.id);
            let c = crate::user_content::Content {
                ctx_type: "Course",
                ctx_id: course_id,
                media_ctx: Some(("courses", course_id)),
                location: Some(&location),
                viewer: Some(me),
                is_public: false,
            };
            Value::String(crate::user_content::rewrite(&req.call, d, &c).await?)
        }
    };

    let mut mods = rdb::assignment_module_list(pool, a.id).await.map_err(db_err)?;
    mods.sort_by_key(|m| m.2.unwrap_or(i32::MAX));
    let modules: Vec<Value> = mods
        .iter()
        .map(|(id, name, _)| {
            obj(
                vec![
                    ("id", Value::String(encode_relay_id("Module", id))),
                    ("name", str_val(name.as_deref())),
                ],
                "Module",
            )
        })
        .collect();

    let (submission_types, expects_submission, non_digital) =
        submission_type_fields(a.submission_types.as_deref().unwrap_or_default());
    let originality = rdb::closest_turnitin_originality(pool, course.account_id)
        .await
        .map_err(db_err)?
        .unwrap_or_else(|| "immediate".into());

    let group_set_val = match a.group_category_id {
        Some(gcid) => match rdb::group_set_for_user(pool, gcid, me).await.map_err(db_err)? {
            Some((id, name, cur_group)) => {
                let cg_val = match cur_group {
                    Some((gid, gname)) => obj(
                        vec![
                            ("name", str_val(gname.as_deref())),
                            ("id", Value::String(encode_relay_id("Group", gid))),
                            ("_id", Value::String(gid.to_string())),
                        ],
                        "Group",
                    ),
                    None => Value::Null,
                };
                obj(
                    vec![
                        ("name", str_val(name.as_deref())),
                        ("id", Value::String(encode_relay_id("GroupSet", id))),
                        ("_id", Value::String(id.to_string())),
                        ("currentGroup", cg_val),
                    ],
                    "GroupSet",
                )
            }
            None => Value::Null,
        },
        None => Value::Null,
    };

    let ag_val = match &a.ag_name {
        Some(_) => obj(vec![("name", str_val(a.ag_name.as_deref()))], "AssignmentGroup"),
        None => Value::Null,
    };

    let mut assignment = obj(
        vec![
            ("_id", Value::String(a.id.to_string())),
            ("allowedAttempts", a.allowed_attempts.filter(|n| *n > 0).map(|n| json!(n)).unwrap_or(Value::Null)),
            ("allowedExtensions", allowed_extensions(a.allowed_extensions.as_deref())?),
            ("assignmentGroup", ag_val),
            ("description", description),
            ("dueAt", opt_iso8601(a.due_at)),
            ("expectsSubmission", Value::Bool(expects_submission)),
            ("gradingType", a.grading_type.as_deref().filter(|g| ALLOWED_GRADING_TYPES.contains(g)).map(|g| Value::String(g.into())).unwrap_or(Value::Null)),
            ("gradeGroupStudentsIndividually", a.grade_group_students_individually.map(Value::Bool).unwrap_or(Value::Null)),
            ("groupCategoryId", a.group_category_id.map(|id| Value::String(id.to_string())).unwrap_or(Value::Null)),
            ("groupSet", group_set_val),
            ("lockAt", opt_iso8601(a.lock_at)),
            ("lockInfo", obj(vec![("isLocked", Value::Bool(lock.is_some()))], "LockInfo")),
            ("modules", Value::Array(modules)),
            ("name", str_val(a.title.as_deref())),
            ("nonDigitalSubmission", Value::Bool(non_digital)),
            ("originalityReportVisibility", Value::String(originality)),
            ("pointsPossible", f64_val(a.points_possible)),
            ("submissionTypes", Value::Array(submission_types)),
            ("unlockAt", opt_iso8601(a.unlock_at)),
            ("rubricSelfAssessmentEnabled", a.rubric_self_assessment_enabled.map(Value::Bool).unwrap_or(Value::Null)),
        ],
        "Assignment",
    );
    // `...StudentAssignment` ends with `__typename`, so it comes before the rubric fields
    if let Value::Object(m) = &mut assignment {
        m.insert("rubric".into(), rubric);
        m.insert("rubricAssociation".into(), rubric_assoc);
    }
    Ok(assignment)
}

async fn resolve_student_submission_node(
    req: &GqlRequest,
    s: &rdb::StudentSubRow,
    cached_asg: Option<&rdb::StudentAsgRow>,
) -> Result<Value, Fallback> {
    if s.workflow_state == "deleted" {
        return Ok(Value::Null);
    }
    let pool = req.call.ctx.app.db.default_pool();
    let owned_asg;
    let a = match cached_asg {
        Some(ca) if ca.id == s.assignment_id => ca,
        _ => match rdb::student_assignment(pool, s.assignment_id).await.map_err(db_err)? {
            Some(row) => {
                owned_asg = row;
                &owned_asg
            }
            None => return Ok(Value::Null),
        },
    };
    if a.context_type != "Course" || a.workflow_state == "deleted" {
        return Ok(Value::Null);
    }
    let (sub_readable, sub_read_grade) = submission_rights(req, a.context_id, a.id, s).await?;
    if !sub_readable {
        return Ok(Value::Null);
    }
    student_submission_json(req, a, s, sub_read_grade).await
}

async fn get_student_assignment(req: &GqlRequest, with_reviewer: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let Some(raw_aid) = var_id_str(req, "assignmentLid")? else {
        return required_variable(req, "assignmentLid");
    };
    let Some(raw_sid) = var_id_str(req, "submissionID")? else {
        return required_variable(req, "submissionID");
    };
    let mut errors: Vec<Value> = Vec::new();
    let aid = node_id_arg(req, &req.raw_query, &raw_aid, "Assignment", "assignment").await?.unwrap_or_else(|e| {
        errors.push(e);
        None
    });
    let sid = node_id_arg(req, &req.raw_query, &raw_sid, "Submission", "submission").await?.unwrap_or_else(|e| {
        errors.push(e);
        None
    });
    let rid = if with_reviewer {
        let Some(raw) = var_id_str(req, "reviewerSubmissionID")? else {
            return required_variable(req, "reviewerSubmissionID");
        };
        node_id_arg(req, &req.raw_query, &raw, "Submission", "reviewerSubmission").await?.unwrap_or_else(|e| {
            errors.push(e);
            None
        })
    } else {
        None
    };

    let asg_row = match aid {
        Some(aid) => rdb::student_assignment(pool, aid).await.map_err(db_err)?,
        None => None,
    };
    let mut pending_unlock_touch: Option<(i64, chrono::NaiveDateTime)> = None;
    let assignment = match &asg_row {
        Some(a) => {
            let (can_read, read_as_admin) = assignment_can_read(req, a).await?;
            if can_read {
                resolve_student_assignment_node(req, a, read_as_admin, &mut pending_unlock_touch).await?
            } else {
                Value::Null
            }
        }
        None => Value::Null,
    };

    let submission = match sid {
        Some(sid) => match rdb::student_submission(pool, sid).await.map_err(db_err)? {
            Some(s) => resolve_student_submission_node(req, &s, asg_row.as_ref()).await?,
            None => Value::Null,
        },
        None => Value::Null,
    };
    let reviewer_val = if with_reviewer {
        match rid {
            Some(rid) => match rdb::student_submission(pool, rid).await.map_err(db_err)? {
                Some(r) => resolve_student_submission_node(req, &r, asg_row.as_ref()).await?,
                None => Value::Null,
            },
            None => Value::Null,
        }
    } else {
        Value::Null
    };

    // `AbstractAssignment#touch_on_unlock_if_necessary` (after all reads so write-safety holds).
    if let Some((touch_aid, unlock_at)) = pending_unlock_touch {
        touch_on_unlock(pool, touch_aid, unlock_at, now).await?;
    }

    let mut data = Map::new();
    data.insert("assignment".into(), assignment);
    data.insert("submission".into(), submission);
    if with_reviewer {
        data.insert("reviewerSubmission".into(), reviewer_val);
    }
    if errors.is_empty() {
        return Ok(req.call.json(data_response(data)));
    }
    let mut root = Map::new();
    root.insert("errors".into(), Value::Array(errors));
    root.insert("data".into(), Value::Object(data));
    Ok(req.call.json(Value::Object(root)))
}

/// `GetStudentAssignment`'s `assignment` root alone, as
/// `GetStudentAssignmentLoggedOut` asks for it.
pub(super) async fn student_assignment_only(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let Some(raw_aid) = var_id_str(req, "assignmentLid")? else {
        return required_variable(req, "assignmentLid");
    };
    let (aid, error) = match node_id_arg(req, &req.raw_query, &raw_aid, "Assignment", "assignment").await? {
        Ok(aid) => (aid, None),
        Err(e) => (None, Some(e)),
    };
    let asg_row = match aid {
        Some(aid) => rdb::student_assignment(pool, aid).await.map_err(db_err)?,
        None => None,
    };
    let mut pending_unlock_touch = None;
    let assignment = match &asg_row {
        Some(a) => match assignment_can_read(req, a).await? {
            (true, read_as_admin) => resolve_student_assignment_node(req, a, read_as_admin, &mut pending_unlock_touch).await?,
            _ => Value::Null,
        },
        None => Value::Null,
    };
    if let Some((touch_aid, unlock_at)) = pending_unlock_touch {
        touch_on_unlock(pool, touch_aid, unlock_at, now).await?;
    }
    let mut body = serde_json::json!({"data": {"assignment": assignment}});
    if let Some(e) = error {
        body["errors"] = Value::Array(vec![e]);
    }
    Ok(req.call.json(body))
}

/// `AbstractAssignment#touch_on_unlock_if_necessary`, for an unlock_at
/// within the next hour.
pub(super) async fn touch_on_unlock(
    pool: &canvas_db::PgPool,
    touch_aid: i64,
    unlock_at: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions};
    let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let global_id = if default_shard > 0 {
        default_shard * 10_000_000_000_000 + touch_aid
    } else {
        touch_aid
    };
    let singleton = format!(
        "touch_on_unlock_assignment_{global_id}_{} UTC",
        unlock_at.format("%Y-%m-%d %H:%M:%S")
    );
    let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
        "Assignment",
        touch_aid,
        "touch_assignment_and_submittable",
    ));
    let opts = RubyOptions {
        singleton: Some(singleton),
        run_at: Some(unlock_at),
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await.map_err(db_err)?;
    let _ = canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now).await;
    Ok(())
}

/// `ContextModuleItem#locked_by_module_item?(user)` for an assignment.
pub(super) async fn assignment_module_locked(req: &GqlRequest, course_id: i64, asgn_id: i64, me: i64) -> Result<bool, Fallback> {
    item_module_locked(req, course_id, "Assignment", asgn_id, me).await
}

pub(super) async fn item_module_locked(
    req: &GqlRequest, course_id: i64, kind: &str, item: i64, me: i64,
) -> Result<bool, Fallback> {
    use canvas_policy::module_lock::{ModuleLockOutcome, load_module_locks};
    let pool = req.call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    facts.wiki.module_locks = load_module_locks(pool, &[(kind, item)], &[UserId(me)])
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let outcome = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            p.item_locked_by_module(&facts.wiki.module_locks, kind, item, Some(UserId(me)), false)
        })
        .await
        .map_err(super::raised::db_err)?;
    match outcome {
        ModuleLockOutcome::Unlocked => Ok(false),
        ModuleLockOutcome::Locked(_) => {
            // `available_for?` creates the user's progressions on the way
            crate::routes::modules::progression::item_locked(
                &req.call.ctx,
                &facts.wiki.module_locks,
                kind,
                item,
                me,
                false,
            )
            .await?;
            Ok(true)
        }
        ModuleLockOutcome::NeedsEvaluation => Ok(
            crate::routes::modules::progression::item_locked_deep(
                &req.call.ctx,
                &facts.wiki.module_locks,
                kind,
                item,
                me,
            )
            .await?
            .is_some(),
        ),
    }
}

fn student_needs_grading(s: &rdb::StudentSubRow) -> bool {
    s.submission_type.is_some()
        && (s.workflow_state == "pending_review"
            || ((s.workflow_state == "submitted" || s.workflow_state == "graded")
                && (s.score.is_none() || s.grade_matches_current_submission != Some(true))))
}

fn format_points_grade(score: f64) -> String {
    let r = (score * 100.0).round() / 100.0;
    if (r - r.trunc()).abs() < 1e-9 {
        format!("{}", r as i64)
    } else {
        let s = format!("{r:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

async fn compute_score_to_grade(
    pool: &canvas_db::PgPool,
    a: &rdb::StudentAsgRow,
    entered_score: f64,
) -> Result<Option<String>, Fallback> {
    let gt = a.grading_type.as_deref().unwrap_or("points");
    match gt {
        "points" => Ok(Some(format_points_grade(entered_score))),
        "percent" => {
            let pp = a.points_possible.unwrap_or(0.0);
            if pp <= 0.0 {
                return Ok(Some(format_points_grade(entered_score)));
            }
            let pct = (entered_score / pp) * 100.0;
            Ok(Some(format!("{}%", format_points_grade(pct))))
        }
        "letter_grade" | "gpa_scale" => {
            let pp = a.points_possible.unwrap_or(0.0);
            if pp <= 0.0 {
                return Ok(None);
            }
            let pct = (entered_score / pp) * 100.0;
            let course = gdb::find_course(pool, a.context_id).await.map_err(db_err)?;
            let account_id = course.as_ref().map(|c| c.account_id).unwrap_or(0);
            let gs_id = a.grading_standard_id;
            let scheme = match canvas_db::graphql_w12_writes::effective_grading_standard(pool, account_id, gs_id)
                .await
                .map_err(super::raised::db_err)?
            {
                Some((data, version, pb, sf)) => {
                    canvas_db::grading_config_rows::parse_standard_data(data.as_deref(), version)
                        .map(|s| (s, pb, sf))
                }
                None => Some((
                    canvas_db::grading_config_rows::DEFAULT_GRADING_SCHEME
                        .iter()
                        .map(|(n, v)| ((*n).to_string(), *v))
                        .collect(),
                    false,
                    1.0,
                )),
            };
            Ok(scheme.and_then(|(s, pb, sf)| {
                canvas_db::grading_config_rows::score_to_grade(&s, pb, sf, pct)
            }))
        }
        _ => Ok(None),
    }
}

fn submission_file_json(
    f: &rdb::SubFileRow,
    origin: &str,
    in_app: bool,
    disable_verifier: bool,
) -> Value {
    let mime = canvas_serializers::attachment::mime_class(f.content_type.as_deref());
    let mut url = format!("{origin}/files/{}/download?download_frd=1", f.id);
    if in_app && !disable_verifier {
        if let Some(u) = f.uuid.as_deref().filter(|u| !u.is_empty()) {
            url.push_str(&format!("&verifier={u}"));
        }
    }
    let thumb = f
        .thumbnail_uuid
        .as_deref()
        .map(|u| Value::String(format!("{origin}/images/thumbnails/{}/{u}", f.id)))
        .unwrap_or(Value::Null);
    obj(
        vec![
            ("_id", Value::String(f.id.to_string())),
            ("displayName", str_val(f.display_name.as_deref())),
            ("id", Value::String(encode_relay_id("File", f.id))),
            ("mimeClass", Value::String(mime.into())),
            ("submissionPreviewUrl", Value::Null),
            (
                "size",
                f.size
                    .map(|n| Value::String(crate::file_store::number_to_human_size(n)))
                    .unwrap_or(Value::Null),
            ),
            ("thumbnailUrl", thumb),
            ("url", Value::String(url)),
        ],
        "File",
    )
}

fn media_object_json(mo: &rdb::MediaObjectBasicRow, tracks: &[rdb::MediaTrackBasicRow]) -> Value {
    let track_vals: Vec<Value> = tracks
        .iter()
        .map(|t| {
            obj(
                vec![
                    ("_id", Value::String(t.id.to_string())),
                    ("locale", str_val(t.locale.as_deref())),
                    ("content", str_val(t.content.as_deref())),
                    ("kind", str_val(t.kind.as_deref())),
                ],
                "MediaTrack",
            )
        })
        .collect();
    obj(
        vec![
            ("id", Value::String(encode_relay_id("MediaObject", mo.id))),
            ("_id", Value::String(mo.id.to_string())),
            ("mediaSources", Value::Array(vec![])),
            ("mediaTracks", Value::Array(track_vals)),
            ("mediaType", str_val(mo.media_type.as_deref())),
            ("title", str_val(mo.title.as_deref())),
        ],
        "MediaObject",
    )
}

pub(super) async fn draft_json(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    submission: i64,
    target_attempt: i32,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let origin = req.call.origin.as_str();
    Ok(match rdb::submission_draft_for_attempt(pool, submission, target_attempt)
            .await
            .map_err(db_err)?
        {
            Some((d, draft_att_ids, cet)) => {
                let dfiles: HashMap<i64, rdb::SubFileRow> =
                    rdb::student_submission_files(pool, &draft_att_ids)
                        .await
                        .map_err(db_err)?
                        .into_iter()
                        .map(|f| (f.id, f))
                        .collect();
                let draft_atts: Vec<Value> = draft_att_ids
                    .iter()
                    .filter_map(|id| dfiles.get(id))
                    .map(|f| {
                        let mut file=submission_file_json(f, origin, false, true);
                        file["filename"]=str_val(f.filename.as_deref());
                        file["contentType"]=str_val(f.content_type.as_deref());
                        file
                    })
                    .collect();
                let et_val = match cet {
                    Some((tid, desc, name, settings)) => {
                        let icon_url = settings
                            .as_deref()
                            .and_then(|s| yaml::decode(s).ok())
                            .and_then(|v| v.get("icon_url").and_then(|u| u.as_str().map(str::to_string)));
                        let set_obj = obj(vec![("iconUrl", str_val(icon_url.as_deref()))], "ExternalToolSettings");
                        obj(
                            vec![
                                ("_id", Value::String(tid.to_string())),
                                ("description", str_val(desc.as_deref())),
                                ("name", str_val(name.as_deref())),
                                ("settings", set_obj),
                            ],
                            "ExternalTool",
                        )
                    }
                    None => Value::Null,
                };
                let draft_mo = match d.media_object_id.as_deref().filter(|m| !m.is_empty()) {
                    Some(mid) => match rdb::media_object_with_tracks(pool, mid).await.map_err(db_err)? {
                        Some((mo, tracks)) => media_object_json(&mo, &tracks),
                        None => Value::Null,
                    },
                    None => Value::Null,
                };
                let has_body = d.body.as_deref().is_some_and(|b| !b.trim().is_empty());
                let valid = |url: &str| matches!(crate::ruby_uri::validate_url(url), crate::ruby_uri::Checked::Valid(_));
                let has_url = d.url.as_deref().is_some_and(valid);
                let has_media = d.media_object_id.as_deref().is_some_and(|m| !m.is_empty());
                let has_upload = !draft_atts.is_empty();
                let has_lti = d.lti_launch_url.as_deref().is_some_and(valid);
                let annotation = canvas_db::graphql_rows::drafts::has_annotation(pool, submission).await.map_err(db_err)?;
                let meets_any = a.submission_types.as_deref().unwrap_or_default().split(',').any(|kind| match kind {
                    "media_recording"=>has_media,
                    "online_text_entry"=>has_body,
                    "online_upload"=>has_upload || has_lti,
                    "online_url"=>has_url,
                    "student_annotation"=>annotation,
                    _=>false,
                });
                obj(
                    vec![
                        ("_id", Value::String(d.id.to_string())),
                        ("submissionAttempt", serde_json::json!(target_attempt)),
                        ("activeSubmissionType", str_val(d.active_submission_type.as_deref())),
                        ("attachments", Value::Array(draft_atts)),
                        ("body", str_val(d.body.as_deref())),
                        ("externalTool", et_val),
                        ("ltiLaunchUrl", str_val(d.lti_launch_url.as_deref())),
                        ("mediaObject", draft_mo),
                        ("meetsMediaRecordingCriteria", Value::Bool(has_media)),
                        ("meetsAssignmentCriteria", Value::Bool(meets_any)),
                        ("meetsBasicLtiLaunchCriteria", Value::Bool(has_lti)),
                        ("meetsTextEntryCriteria", Value::Bool(has_body)),
                        ("meetsUploadCriteria", Value::Bool(has_upload)),
                        ("meetsUrlCriteria", Value::Bool(has_url)),
                        ("meetsStudentAnnotationCriteria", Value::Bool(annotation)),
                        ("resourceLinkLookupUuid", str_val(d.resource_link_lookup_uuid.as_deref())),
                        ("url", str_val(d.url.as_deref())),
                    ],
                    "SubmissionDraft",
                )
            }
            None => Value::Null,
        })
}

/// Shared SubmissionInterface fields. The caller applies user_can_read_grade?
/// to the current row or to the particular historical attempt.
pub(super) async fn student_submission_json(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    s: &rdb::StudentSubRow,
    can_read_grade: bool,
) -> Result<Value, Fallback> {
    submission_fields(req, a, s, can_read_grade, false).await
}

pub(super) async fn submission_fields(
    req: &GqlRequest,
    a: &rdb::StudentAsgRow,
    s: &rdb::StudentSubRow,
    can_read_grade: bool,
    expanded: bool,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let now = req.call.ctx.clock.now_naive();
    let excused = s.excused == Some(true);
    if let Some(t) = s.submission_type.as_deref() {
        if !SUBMISSION_TYPES.contains(&t) {
            return Err(Fallback::raised(
                "GraphQL::Schema::Enum::UnresolvedValueError",
                format!("`{t}` is not a valid value for `AssignmentSubmissionType`"),
            ));
        }
    }
    if let Some(l) = s.late_policy_status.as_deref() {
        if !LATE_POLICY_STATUSES.contains(&l) {
            return Err(Fallback::raised(
                "GraphQL::Schema::Enum::UnresolvedValueError",
                format!("`{l}` is not a valid value for `LatePolicyStatusType`"),
            ));
        }
    }

    // `hide_grade_from_student?` / `user_can_read_grade?` for the owner.
    let policies = rdb::post_policies(pool, a.context_id).await.map_err(db_err)?;
    let course_pm = policies.iter().any(|(aid, pm)| aid.is_none() && *pm);
    let pm = policies.iter().find(|(x, _)| *x == Some(a.id)).map(|(_, pm)| *pm).unwrap_or(course_pm);
    let graded = excused || (s.score.is_some() && s.workflow_state == "graded");
    let resubmitted = student_needs_grading(s) && s.grade_matches_current_submission == Some(false);
    let hidden = if pm { s.posted_at.is_none() } else { (graded || resubmitted) && s.posted_at.is_none() };
    let protect = |v: Value| if can_read_grade { v } else { Value::Null };

    // `entered_grade`
    let entered_score = s.score.map(|sc| sc + s.points_deducted.unwrap_or(0.0));
    let entered_grade = if s.score == entered_score {
        str_val(s.grade.as_deref())
    } else {
        match (a.grading_type.as_deref().unwrap_or("points"), entered_score) {
            ("points" | "percent" | "letter_grade" | "gpa_scale", Some(es)) => {
                match compute_score_to_grade(pool, a, es).await? {
                    Some(g) => Value::String(g),
                    None => Value::Null,
                }
            }
            _ => str_val(s.grade.as_deref()),
        }
    };

    // Tardiness (`late?`, `missing?`), as in the dashboard stats port.
    let secs_late = super::ops_dashboard::submission_seconds_late(
        s.cached_due_date,
        s.submitted_at,
        s.late_policy_status.as_deref(),
        s.seconds_late_override,
        s.submission_type.as_deref(),
        s.cached_quiz_lti == Some(true),
        None,
        now,
    );
    let missing = super::ops_dashboard::submission_is_missing(
        s.excused,
        s.custom_grade_status_id,
        s.grader_id,
        s.late_policy_status.as_deref(),
        s.submitted_at,
        secs_late,
        s.cached_quiz_lti == Some(true),
        false,
        a.submission_types.as_deref(),
    );
    let late = !excused
        && s.custom_grade_status_id.is_none()
        && match s.late_policy_status.as_deref().filter(|l| !l.is_empty()) {
            Some(l) => l == "late",
            None => s.submitted_at.is_some() && secs_late > 0,
        };
    let submission_status = if resubmitted {
        "resubmitted"
    } else if missing {
        "missing"
    } else if late {
        "late"
    } else if s.workflow_state == "submitted"
        || s.submission_type.as_deref().is_some_and(|t| !t.is_empty() && t != "online_quiz")
    {
        "submitted"
    } else if s.submission_type.as_deref() == Some("online_quiz") {
        if rdb::quiz_submission_completed(pool, s.id).await.map_err(db_err)? {
            "submitted"
        } else {
            "unsubmitted"
        }
    } else {
        "unsubmitted"
    };
    let grading_status = if excused {
        Value::String("excused".into())
    } else if s.workflow_state == "pending_review" {
        Value::String("needs_review".into())
    } else if student_needs_grading(s) {
        Value::String("needs_grading".into())
    } else if graded && !excused {
        Value::String("graded".into())
    } else {
        Value::Null
    };

    // Comments: `feedback_for_current_attempt?`, `read?` and unread counts.
    let comments = rdb::submission_comments(pool, &[s.id]).await.map_err(db_err)?;
    let attempt = s.attempt.unwrap_or(0);
    let visible = |c: &&rdb::SubCommentRow| c.draft != Some(true) && c.hidden != Some(true);
    let feedback = comments.iter().filter(visible).any(|c| {
        c.author_id != Some(s.user_id)
            && c.attempt.filter(|n| *n != 0).unwrap_or(1) == s.attempt.unwrap_or(1)
    });
    let parts: Vec<String> = rdb::submission_participations(pool, &[s.id], me)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(_, _, ws)| ws)
        .collect();
    let posted = s.posted_at.is_some();
    let read_state = if !parts.is_empty() {
        if parts.iter().any(|w| w == "unread") { "unread" } else { "read" }
    } else if !posted {
        "read"
    } else if s.grade.is_some() || s.score.is_some() {
        "unread"
    } else if comments.iter().filter(visible).any(|c| c.author_id != Some(s.user_id)) {
        "unread"
    } else {
        "read"
    };
    let unread_comment_count = if read_state == "read" {
        0
    } else {
        rdb::unviewed_comment_attempts(pool, s.id, me)
            .await
            .map_err(db_err)?
            .into_iter()
            .filter(|ca| {
                if attempt <= 1 {
                    matches!(ca, None | Some(0) | Some(1))
                } else {
                    *ca == Some(attempt)
                }
            })
            .count()
    };

    // Attachments (`attachment`, `attachments`)
    let mut parsed_att_ids: Vec<i64> = s
        .attachment_ids
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .filter_map(|p| p.trim().parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default();
    let mut all_file_ids = parsed_att_ids.clone();
    if let Some(aid) = s.attachment_id {
        if !all_file_ids.contains(&aid) {
            all_file_ids.push(aid);
        }
    }
    let disable_verifier = flag_on(
        req,
        req.call.ctx.domain_root_account.id,
        "disable_adding_uuid_verifier_in_api",
    )
    .await?;
    let in_app = req
        .call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, crate::auth::Source::Session));
    let origin = req.call.origin.as_str();
    let file_map: HashMap<i64, rdb::SubFileRow> = rdb::student_submission_files(pool, &all_file_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|f| (f.id, f))
        .collect();
    let attachment_val = s
        .attachment_id
        .and_then(|id| file_map.get(&id))
        .map(|f| submission_file_json(f, origin, in_app, disable_verifier))
        .unwrap_or(Value::Null);
    parsed_att_ids.retain(|id| file_map.contains_key(id));
    let attachments_val: Vec<Value> = parsed_att_ids
        .iter()
        .filter_map(|id| file_map.get(id))
        .map(|f| submission_file_json(f, origin, in_app, disable_verifier))
        .collect();

    let media_object_val = match s.media_comment_id.as_deref().filter(|m| !m.is_empty()) {
        Some(mid) => match rdb::media_object_with_tracks(pool, mid).await.map_err(db_err)? {
            Some((mo, tracks)) => media_object_json(&mo, &tracks),
            None => Value::Null,
        },
        None => Value::Null,
    };

    let proxy_submitter_val = match s.proxy_submitter_id {
        Some(pid) => str_val(rdb::user_short_name(pool, pid).await.map_err(db_err)?.as_deref()),
        None => Value::Null,
    };

    let draft_val = if s.has_drafts && s.user_id == me {
        draft_json(req, a, s.id, attempt + 1).await?
    } else {
        Value::Null
    };

    // Originality & Turnitin data
    let mut orig_map = Map::new();
    let mut turnitin_list: Vec<Value> = Vec::new();
    let mut current_report = false;
    if s.has_originality_reports {
        let ids = s.attachment_ids.as_deref().unwrap_or("");
        for r in rdb::submission_originality_reports(pool, s.id).await.map_err(db_err)? {
            // Submission#originality_report_matches_current_version?
            if let Some(submitted) = s.submitted_at {
                let file = r.attachment_id.map(|id| id.to_string()).unwrap_or_default();
                current_report |= r.submission_time == Some(submitted)
                    || (ids.split(',').any(|id| id == file)
                        && (r.attachment_id.is_some() || (r.submission_time.is_none() && r.created_at > submitted)));
            }
            let key = match r.attachment_id {
                Some(aid) => format!("attachment_{aid}"),
                None => format!("submission_{}", s.id),
            };
            let mut entry = Map::new();
            entry.insert("similarity_score".into(), f64_val(r.originality_score));
            entry.insert("state".into(), Value::String(r.workflow_state.clone()));
            entry.insert("report_url".into(), str_val(r.originality_report_url.as_deref()));
            orig_map.insert(key, Value::Object(entry));
            turnitin_list.push(obj(
                vec![
                    ("reportUrl", str_val(r.originality_report_url.as_deref())),
                    ("score", f64_val(r.originality_score)),
                    ("status", Value::String(r.workflow_state.clone())),
                    ("state", Value::String(r.workflow_state)),
                ],
                "TurnitinData",
            ));
        }
    }
    let originality_data_val = Value::Object(orig_map);
    let turnitin_data_val = if turnitin_list.is_empty() {
        Value::Null
    } else {
        Value::Array(turnitin_list)
    };

    let body = match s.body.as_deref() {
        None => Value::Null,
        Some(b) if b.chars().all(char::is_whitespace) => Value::String(b.to_string()),
        Some(b) => {
            let location = format!("submission_{}", s.id);
            let c = crate::user_content::Content {
                ctx_type: "Course",
                ctx_id: a.context_id,
                media_ctx: Some(("courses", a.context_id)),
                location: Some(&location),
                viewer: Some(me),
                is_public: false,
            };
            Value::String(crate::user_content::rewrite(&req.call, b, &c).await?)
        }
    };
    let ars = if s.has_assigned_assessments {
        rdb::assigned_assessments(pool, s.id).await.map_err(db_err)?
    } else {
        vec![]
    };
    let mut assessed = Vec::with_capacity(ars.len());
    for r in &ars {
        let short = r.user_short_name.clone().or_else(|| r.user_name.clone());
        // `anonymous_peer_reviews?`: no user, the asset's anonymous id
        let anon = a.anonymous_peer_reviews == Some(true);
        let user = if anon {
            Value::Null
        } else {
            obj(vec![("_id", Value::String(r.user_id.to_string())), ("displayName", str_val(short.as_deref()))], "User")
        };
        let anonymous_id = if anon { str_val(r.asset_anonymous_id.as_deref()) } else { Value::Null };
        let sub_type = if r.asset_type == "Submission" {
            str_val(r.asset_submission_type.as_deref())
        } else {
            Value::Null
        };
        assessed.push(obj(
            vec![
                ("anonymizedUser", user),
                ("anonymousId", anonymous_id),
                ("workflowState", Value::String(r.workflow_state.clone())),
                ("assetSubmissionType", sub_type),
                ("assetId", Value::String(r.asset_id.to_string())),
            ],
            "AssessmentRequest",
        ));
    }

    let tag = if excused { "excused" } else if s.custom_grade_status_id.is_some() { "custom" }
        else if late { "late" } else if s.late_policy_status.as_deref() == Some("extended") { "extended" }
        else if missing { "missing" } else { "none" };
    let status = match tag {
        "custom" => s.custom_status_name.clone().unwrap_or_default(),
        "excused" => "Excused".into(),
        "late" => "Late".into(),
        "extended" => "Extended".into(),
        "missing" => "Missing".into(),
        _ => "None".into(),
    };
    let mut result = obj(
        vec![
            ("attachment", attachment_val),
            ("attachments", Value::Array(attachments_val)),
            ("attempt", json!(attempt)),
            ("body", body),
            ("deductedPoints", protect(f64_val(s.points_deducted))),
            ("enteredGrade", protect(entered_grade)),
            ("gradedAnonymously", s.graded_anonymously.map(Value::Bool).unwrap_or(Value::Null)),
            ("hideGradeFromStudent", Value::Bool(hidden)),
            ("extraAttempts", s.extra_attempts.map(|n| json!(n)).unwrap_or(Value::Null)),
            ("grade", protect(str_val(s.grade.as_deref()))),
            ("gradeHidden", Value::Bool(!can_read_grade)),
            ("gradingStatus", grading_status),
            ("customGradeStatus", Value::String(s.custom_status_name.clone().unwrap_or_default())),
            ("latePolicyStatus", str_val(s.late_policy_status.as_deref())),
            ("mediaObject", media_object_val),
            ("originalityData", originality_data_val),
            ("proxySubmitter", proxy_submitter_val),
            ("resourceLinkLookupUuid", str_val(s.resource_link_lookup_uuid.as_deref())),
            ("score", protect(f64_val(s.score))),
            ("state", Value::String(s.workflow_state.clone())),
            ("sticker", protect(str_val(s.sticker.as_deref()))),
            ("submissionDraft", draft_val),
            ("submissionStatus", Value::String(submission_status.into())),
            ("submissionType", str_val(s.submission_type.as_deref())),
            ("submittedAt", opt_iso8601(s.submitted_at)),
            ("turnitinData", turnitin_data_val),
            ("feedbackForCurrentAttempt", Value::Bool(feedback)),
            ("unreadCommentCount", json!(unread_comment_count)),
            ("url", str_val(s.url.as_deref())),
            ("assignedAssessments", Value::Array(assessed)),
            // `...SubmissionInterface` ends with `__typename`; `obj` keeps its place
            ("__typename", Value::String("Submission".into())),
            ("_id", Value::String(s.id.to_string())),
            ("id", Value::String(encode_relay_id("Submission", s.id))),
            ("autoGradeResultPresent", Value::Bool(s.auto_grade_result_present)),
        ],
        "Submission",
    );
    if expanded {
        result["hasOriginalityReport"] = json!(current_report);
        result["late"] = json!(late);
        result["missing"] = json!(missing);
        result["secondsLate"] = json!(secs_late as f64);
        result["readState"] = json!(read_state);
        result["statusTag"] = json!(tag);
        result["status"] = json!(status);
        result["hasPostableComments"] = json!(comments.iter().any(|c| c.hidden == Some(true) && c.draft != Some(true)));
    }
    Ok(result)
}

pub(super) async fn flag_on_course(req: &GqlRequest, course_id: i64, flag: &str) -> Result<bool, Fallback> {
    let env = flag_env(&req.call).await?;
    let Some(t) = Target::load(&env, canvas_db::feature_flags::ContextRef::Course(course_id))
        .await
        .map_err(super::raised::db_err)?
    else {
        return Ok(false);
    };
    env.feature_enabled(&t, flag)
        .await
        .map_err(super::raised::db_err)
}

/// `submission.grants_right?(current_user, :read / :read_grade)`.
pub(super) async fn submission_rights(
    req: &GqlRequest,
    course_id: i64,
    assignment_id: i64,
    s: &rdb::StudentSubRow,
) -> Result<(bool, bool), Fallback> {
    submission_permission(req, course_id, assignment_id, s, "read").await
}

pub(super) async fn submission_permission(
    req: &GqlRequest,
    course_id: i64,
    assignment_id: i64,
    s: &rdb::StudentSubRow,
    permission: &str,
) -> Result<(bool, bool), Fallback> {
    use canvas_policy::coursework_facts::{self, CourseworkScope};
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let viewer = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: vec![me, UserId(s.user_id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw = CourseworkScope { submissions: vec![s.id], assignments: vec![assignment_id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            match facts.coursework.submissions.get(&s.id) {
                Some(sf) => (p.grants(sf, viewer, permission), p.submission_user_can_read_grade(sf, viewer, false)),
                None => (false, false),
            }
        })
        .await
        .map_err(super::raised::db_err)
}

/// `assignment.rubric` / `rubric_association` shared by `GetAssignments`
/// (`include_typename = false`) and `GetStudentAssignment` (`include_typename = true`).
async fn assignment_rubric_json(
    req: &GqlRequest,
    assignment_id: i64,
    course: &gdb::CourseRow,
    include_typename: bool,
) -> Result<(Value, Value, HashSet<String>), Fallback> {
    use super::ops_grading::parse_rubric_criteria;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(rr) = ggdb::find_active_rubric_for_assignment(pool, assignment_id)
        .await
        .map_err(db_err)?
    else {
        return Ok((Value::Null, Value::Null, HashSet::new()));
    };
    let make_obj = |pairs: Vec<(&str, Value)>, ty: &str| -> Value {
        let mut m = Map::new();
        for (k, v) in pairs {
            m.insert(k.into(), v);
        }
        if include_typename {
            m.insert("__typename".into(), Value::String(ty.into()));
        }
        Value::Object(m)
    };
    // `RubricAssociation#hide_points(user)`: true where the assignment
    // restricts quantitative data for this user
    let hide_points = rr.hide_points
        || crate::routes::gradebook::restrict_quantitative_data(
            pool,
            &flag_env(&req.call).await?,
            &req.call.ctx.app.flags,
            &canvas_policy::facts::Settings::parse(course.settings.as_deref()),
            course.root_account_id,
            course.account_id,
            req.user_id,
            req.call.ctx.clock.now_naive(),
        )
        .await?;
    let criteria = parse_rubric_criteria(rr.rubric_data.as_deref())?;
    let crit_ids: HashSet<String> = criteria.iter().map(|c| c.id.clone()).collect();
    let crit: Vec<Value> = criteria
        .iter()
        .map(|c| {
            let ratings: Vec<Value> = c
                .ratings
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|r| {
                    make_obj(
                        vec![
                            ("_id", Value::String(r.id.clone())),
                            ("description", Value::String(r.description.clone())),
                            ("long_description", str_val(r.long_description.as_deref())),
                            ("points", json!(r.points)),
                            ("rubricId", Value::String(rr.rubric_id.to_string())),
                        ],
                        "RubricRating",
                    )
                })
                .collect();
            make_obj(
                vec![
                    ("_id", Value::String(c.id.clone())),
                    ("criterion_use_range", Value::Bool(c.criterion_use_range)),
                    ("description", str_val(c.description.as_deref())),
                    ("ignore_for_scoring", Value::Bool(c.ignore_for_scoring)),
                    ("long_description", str_val(c.long_description.as_deref())),
                    ("mastery_points", f64_val(c.mastery_points)),
                    (
                        "outcome",
                        match &c.learning_outcome_id {
                            Some(oid) => make_obj(vec![("_id", Value::String(oid.clone()))], "LearningOutcome"),
                            None => Value::Null,
                        },
                    ),
                    ("points", f64_val(c.points)),
                    ("ratings", c.ratings.as_ref().map_or(Value::Null, |_| Value::Array(ratings))),
                ],
                "RubricCriterion",
            )
        })
        .collect();
    let rubric = make_obj(
        vec![
            ("criteria", Value::Array(crit)),
            ("_id", Value::String(rr.rubric_id.to_string())),
            ("free_form_criterion_comments", Value::Bool(rr.free_form_criterion_comments)),
            ("hide_score_total", Value::Bool(rr.rubric_hide_score_total)),
            ("points_possible", f64_val(rr.points_possible)),
            ("ratingOrder", Value::String(rr.rating_order.clone().unwrap_or_else(|| "descending".into()))),
            ("title", str_val(rr.rubric_title.as_deref())),
            ("button_display", Value::String(rr.button_display.clone().unwrap_or_else(|| "points".into()))),
        ],
        "Rubric",
    );
    let assoc = if include_typename {
        make_obj(
            vec![
                ("_id", Value::String(rr.association_id.to_string())),
                ("hidePoints", Value::Bool(hide_points)),
            ],
            "RubricAssociation",
        )
    } else {
        make_obj(
            vec![
                ("_id", Value::String(rr.association_id.to_string())),
                ("hide_points", Value::Bool(hide_points)),
                ("hide_score_total", Value::Bool(rr.hide_score_total)),
                ("use_for_grading", Value::Bool(rr.use_for_grading)),
            ],
            "RubricAssociation",
        )
    };
    Ok((rubric, assoc, crit_ids))
}

/// `GetCourseAlignmentStatsQuery`: `course.outcomeAlignmentStats`
/// (`CourseOutcomeAlignmentStatsLoader`).
async fn get_course_alignment_stats(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(raw) = var_id_str(req, "id")? else {
        return required_variable(req, "id");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw, "Course", "course").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(course) = gdb::find_course(pool, course_id).await.map_err(db_err)? else {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let (can_read, can_manage) = course_rights_pair(req, course_id, "read", "manage_outcomes").await?;
    if !can_read {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }
    let stats = if can_manage { course_alignment_stats(req, course_id, course.root_account_id).await? } else { Value::Null };
    let mut data = Map::new();
    data.insert("course".into(), obj(vec![("outcomeAlignmentStats", stats)], "Course"));
    Ok(req.call.json(data_response(data)))
}

/// `CourseOutcomeAlignmentStatsLoader` for a viewer with `manage_outcomes`:
/// `null` unless `improved_outcomes_management` is on.
pub(super) async fn course_alignment_stats(req: &GqlRequest, course_id: i64, root_account_id: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if !flag_on(req, root_account_id, "improved_outcomes_management").await? {
        return Ok(Value::Null);
    }
    let external = external_alignments(req, course_id, root_account_id).await?;
    let (to, ao, mut ta, tart, mut aart, mut artal, banks) =
        rdb::course_alignment_stats(pool, course_id).await.map_err(db_err)?;
    let mut quiz_ids = Vec::new();
    let mut aligned = ao;
    if !external.is_empty() {
        let mut outcomes: HashSet<_> = rdb::course_aligned_outcome_ids(pool, course_id).await?
            .into_iter().map(|(id, _)| id).collect();
        for (id, list) in &external {
            outcomes.insert(crate::api::paginate::ruby_to_i(id));
            for alignment in list.iter().filter(|a| supported_alignment(a)) {
                if let Some(id) = alignment["associated_asset_id"].as_str() {
                    quiz_ids.push(crate::api::paginate::ruby_to_i(id));
                }
            }
        }
        aligned = outcomes.len() as i64;
        ta += quiz_ids.len() as i64;
        artal += quiz_ids.len() as i64;
    }
    if banks > 0 || !quiz_ids.is_empty() {
        let (ind_total, merged_arts) =
            rdb::course_indirect_alignment_stats(pool, course_id, &quiz_ids).await.map_err(db_err)?;
        ta += ind_total;
        aart = merged_arts;
        artal += ind_total;
    }
    Ok(obj(
        vec![
            ("totalOutcomes", json!(to)),
            ("alignedOutcomes", json!(aligned)),
            ("totalAlignments", json!(ta)),
            ("totalArtifacts", json!(tart)),
            ("alignedArtifacts", json!(aart)),
            ("artifactAlignments", json!(artal)),
        ],
        "CourseOutcomeAlignmentStats",
    ))
}

/// Two course rights of the current user.
pub(super) async fn course_rights_pair(req: &GqlRequest, course_id: i64, r1: &str, r2: &str) -> Result<(bool, bool), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let viewer = req.viewer_id().map(UserId);
    let scope = GroupScope { users: vec![me], courses: vec![CourseId(course_id)], ..Default::default() };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            match facts.courses.get(&CourseId(course_id)) {
                Some(c) => (p.grants(c, viewer, r1), p.grants(c, viewer, r2)),
                None => (false, false),
            }
        })
        .await
        .map_err(super::raised::db_err)
}

/// `SearchOutcomeAlignmentsQuery` (outcomes management alignment summary):
/// direct + indirect (question bank) alignments, searchQuery, and any context.
async fn search_outcome_alignments(req: &GqlRequest) -> Outcome {
    use canvas_db::graphql_inbox_outcomes as gio;
    let pool = req.call.ctx.app.db.default_pool();
    let search_query = var_str(&req.variables, "searchQuery").filter(|s| !s.trim().is_empty());
    let Some(raw) = var_id_str(req, "id")? else {
        return required_variable(req, "id");
    };
    let Some(group_id) = super::helpers::loader_id(req, &raw, "LearningOutcomeGroup").await? else {
        let mut data = Map::new();
        data.insert("group".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let ctx_type = var_str(&req.variables, "outcomesContextType");
    let Some(ctx_raw) = var_id_str(req, "outcomesContextId")? else {
        return required_variable(req, "outcomesContextId");
    };
    let filter = var_str(&req.variables, "searchFilter");
    let cursor = var_str(&req.variables, "outcomesCursor");

    let Some(group) = gio::find_outcome_group_by_id(pool, group_id).await.map_err(db_err)? else {
        let mut data = Map::new();
        data.insert("group".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    if !super::ops_inbox_outcomes::authorize_outcome_group_read(req, &group).await? {
        let mut data = Map::new();
        data.insert("group".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }

    // `outcomesContext` is a Course when `outcomesContextType == "Course"` and an active course exists.
    let align_course = if ctx_type == Some("Course") {
        match legacy_id(&ctx_raw) {
            Some(cid) => gdb::find_course(pool, cid)
                .await
                .map_err(db_err)?
                .filter(|c| c.workflow_state != "deleted"),
            None => None,
        }
    } else {
        None
    };

    let (improved, can_manage) = match &align_course {
        Some(course) => {
            let imp = flag_on(req, course.root_account_id, "improved_outcomes_management").await?;
            let (_, cm) = course_rights_pair(req, course.id, "read", "manage_outcomes").await?;
            (imp, cm)
        }
        None => (false, false),
    };

    let group_ids = gio::recursive_outcome_group_ids(pool, group.id).await.map_err(db_err)?;
    let tokens = match search_query {
        Some(q) => Some(gio::tokenize_outcome_search(pool, None, q).await.map_err(db_err)?),
        None => None,
    };
    let rows = gio::search_group_outcomes(pool, &group_ids, search_query, tokens.as_deref())
        .await
        .map_err(db_err)?;
    let total = rows.len();

    let filtering = matches!(filter, Some("WITH_ALIGNMENTS" | "NO_ALIGNMENTS"));
    let external = match &align_course {
        Some(c) if improved && (filtering || (can_manage && !rows.is_empty())) => {
            external_alignments(req, c.id, c.root_account_id).await?
        }
        _ => Vec::new(),
    };
    let aligned_ids: HashSet<i64> = match &align_course {
        Some(course) if improved && filtering => {
            rdb::course_aligned_outcome_ids(pool, course.id)
                .await
                .map_err(db_err)?
                .into_iter()
                .map(|(o, _)| o)
                .chain(external.iter().map(|(id, _)| crate::api::paginate::ruby_to_i(id)))
                .collect()
        }
        _ => HashSet::new(),
    };
    let filtered: Vec<_> = match filter {
        Some("WITH_ALIGNMENTS") if improved && align_course.is_some() => {
            rows.into_iter().filter(|r| aligned_ids.contains(&r.outcome_id)).collect()
        }
        Some("NO_ALIGNMENTS") if improved && align_course.is_some() => {
            rows.into_iter().filter(|r| !aligned_ids.contains(&r.outcome_id)).collect()
        }
        _ => rows,
    };
    let page = paginate_connection(&filtered, Some(10), cursor, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_ids: Vec<i64> = page.edges.iter().map(|(_, r)| r.outcome_id).collect();

    let show_alignments = align_course.is_some() && can_manage && improved;
    let mut by_outcome: HashMap<i64, Vec<rdb::OutcomeAlignmentRow>> = HashMap::new();
    if let (true, Some(course)) = (show_alignments, &align_course) {
        if !page_ids.is_empty() {
            let mut quizzes = Vec::new();
            for &oid in &page_ids {
                quizzes.extend(outcomes_service::external_quiz_ids(&external, oid).into_iter().map(|id| (oid, id)));
            }
            for r in rdb::all_outcome_alignments(pool, course.id, &page_ids, &quizzes).await.map_err(db_err)? {
                by_outcome.entry(r.learning_outcome_id).or_default().push(r);
            }
        }
    }
    let mut edges = Vec::with_capacity(page.edges.len());
    for (_, r) in &page.edges {
        let alignments = if !show_alignments {
            Value::Null
        } else {
            let list = by_outcome.remove(&r.outcome_id).unwrap_or_default();
            alignment_values(list, &external, false)
        };
        let node = obj(
            vec![
                ("_id", Value::String(r.outcome_id.to_string())),
                ("title", Value::String(r.outcome_short_description.clone())),
                ("description", str_val(r.outcome_description.as_deref())),
                ("alignments", alignments),
            ],
            "LearningOutcome",
        );
        edges.push(obj(vec![("node", node)], "ContentTag"));
    }
    let page_info = obj(
        vec![
            ("hasNextPage", Value::Bool(page.has_next_page)),
            ("endCursor", str_val(page.end_cursor.as_deref())),
        ],
        "PageInfo",
    );
    let outcomes = obj(vec![("pageInfo", page_info), ("edges", Value::Array(edges))], "ContentTagConnection");
    let g = obj(
        vec![
            ("_id", Value::String(group.id.to_string())),
            ("outcomesCount", json!(total)),
            ("outcomes", outcomes),
        ],
        "LearningOutcomeGroup",
    );
    let mut data = Map::new();
    data.insert("group".into(), g);
    Ok(req.call.json(data_response(data)))
}

pub(super) async fn outcome_alignments(
    req: &GqlRequest, context: &str, id: i64, root: i64, outcome_id: i64,
) -> Result<Value, Fallback> {
    let external = if context == "Course" {
        external_alignments(req, id, root).await?
    } else {
        Vec::new()
    };
    let quizzes: Vec<_> = outcomes_service::external_quiz_ids(&external, outcome_id)
        .into_iter().map(|id| (outcome_id, id)).collect();
    let rows = rdb::outcome_alignments_in(req.call.ctx.app.db.default_pool(), context, id, &[outcome_id], &quizzes)
        .await.map_err(db_err)?;
    Ok(alignment_values(rows, &external, true))
}

fn alignment_values(
    mut list: Vec<rdb::OutcomeAlignmentRow>, external: &[(String, Vec<Value>)], include_ids: bool,
) -> Value {
    // `all_alignments.sort_by { |a| a[:alignment_type] }` ("direct" before "indirect"),
    // deduplicated by `(content_type, content_id, module_id)`, then sorted by title.
    list.sort_by(|x, y| x.alignment_type.cmp(&y.alignment_type).then(x.id.cmp(&y.id)));
    let mut seen = HashSet::new();
    let mut deduped = Vec::with_capacity(list.len());
    for a in list {
        let art = (a.content_type.clone(), a.content_id, a.module_id);
        if seen.insert(art) {
            deduped.push(a);
        }
    }
    deduped.sort_by(|x, y| x.title.as_deref().unwrap_or("").cmp(y.title.as_deref().unwrap_or("")));
    let vals: Vec<Value> = deduped
        .iter()
        .map(|a| {
            let base = format!("/{}s/{}", a.context_type.to_ascii_lowercase(), a.context_id);
            let url = match a.content_type.as_str() {
                "Rubric" => format!("{base}/rubrics/{}", a.content_id),
                "Assignment" => format!("{base}/assignments/{}", a.content_id),
                "AssessmentQuestionBank" => format!("{base}/question_banks/{}", a.content_id),
                _ => base.clone(),
            };
            let (id, items, count) = alignment_details(a, external);
            let act = if a.quiz_id.is_some() {
                Some("quiz")
            } else if a.discussion_id.is_some() {
                Some("discussion")
            } else if a.assignment_id.is_some() && a.assignment_submission_types.as_deref() == Some("external_tool") {
                Some("new_quiz")
            } else if a.assignment_id.is_some() {
                Some("assignment")
            } else {
                None
            };
            let mut row = obj(
                vec![
                    ("_id", Value::String(id)),
                    ("title", str_val(a.title.as_deref())),
                    ("contentType", Value::String(a.content_type.clone())),
                    ("assignmentContentType", str_val(act)),
                    ("assignmentWorkflowState", str_val(a.assignment_workflow_state.as_deref())),
                    ("url", Value::String(url)),
                    ("moduleName", str_val(a.module_name.as_deref())),
                    ("moduleUrl", a.module_id.map(|m| Value::String(format!("{base}/modules/{m}"))).unwrap_or(Value::Null)),
                    ("moduleWorkflowState", str_val(a.module_workflow_state.as_deref())),
                    ("quizItems", items),
                    ("alignmentsCount", json!(count)),
                ],
                "OutcomeAlignment",
            );
            if include_ids {
                row["createdAt"] = json!(super::helpers::iso8601(a.created_at));
                row["updatedAt"] = json!(super::helpers::iso8601(a.updated_at));
                row["contentId"] = json!(a.content_id.to_string());
                row["contextId"] = json!(a.context_id.to_string());
                row["contextType"] = json!(a.context_type);
                row["learningOutcomeId"] = json!(a.learning_outcome_id.to_string());
                row["moduleId"] = json!(a.module_id.map(|m| m.to_string()));
            }
            row
        })
        .collect();
    Value::Array(vals)
}

pub(super) async fn external_alignments(
    req: &GqlRequest,
    course_id: i64,
    root_id: i64,
) -> Result<Vec<(String, Vec<Value>)>, Fallback> {
    if !flag_on_course(req, course_id, "outcome_alignment_summary_with_new_quizzes").await? {
        return Ok(Vec::new());
    }
    let ctx = &req.call.ctx;
    outcomes_service::active_os_alignments(ctx.app.db.default_pool(), course_id, root_id, ctx.clock.now_naive(), ctx.app.test_mode).await
}

fn supported_alignment(a: &Value) -> bool {
    matches!(a["artifact_type"].as_str(), Some("quizzes.quiz" | "quizzes.item"))
}

fn alignment_details(a: &rdb::OutcomeAlignmentRow, external: &[(String, Vec<Value>)]) -> (String, Value, usize) {
    use std::hash::{BuildHasher, RandomState};
    let mut items = Value::Null;
    let mut count = 1;
    let mut id = match a.alignment_type.as_str() {
        "external" => {
            let mut id = format!("E_{}", a.id);
            let oid = a.learning_outcome_id.to_string();
            let aid = a.content_id.to_string();
            let mut quiz_items = Vec::new();
            let mut ids = Vec::new();
            count = 0;
            if let Some((_, alignments)) = external.iter().find(|(key, _)| key == &oid) {
                for item in alignments {
                    if item["associated_asset_id"] != aid || !supported_alignment(item) {
                        continue;
                    }
                    count += 1;
                    if item["artifact_type"] == "quizzes.item" {
                        let raw = &item["artifact_id"];
                        let key = raw.as_str().map(str::to_owned).unwrap_or_else(|| raw.to_string());
                        quiz_items.push(json!({"_id": key, "title": item["title"], "__typename": "QuizItem"}));
                        ids.push(key);
                    }
                }
            }
            if !ids.is_empty() {
                // Ruby String#hash is seeded once per process, including for the same quiz in multiple modules.
                static SEED: OnceLock<RandomState> = OnceLock::new();
                let hash = SEED.get_or_init(RandomState::new).hash_one(ids.join("_")) as i64 >> 2;
                id.push_str(&format!("_IH_{hash}"));
            }
            items = Value::Array(quiz_items);
            id
        }
        "indirect" => format!("I_{}", a.id),
        _ => format!("D_{}", a.id),
    };
    if let Some(module) = a.module_id {
        id.push_str(&format!("_{module}"));
    }
    (id, items, count)
}

/// True when `legacyNode(_id: target_id, type: User)` is visible to `req.user_id`.
pub(super) async fn legacy_user_visible(req: &GqlRequest, target_id: i64) -> Result<bool, Fallback> {
    // `GraphQLNodeLoader`: `return nil unless user && ctx[:current_user]`
    if !req.authenticated {
        return Ok(false);
    }
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    if !canvas_db::graphql_dashboard::user_exists(pool, target_id).await.map_err(db_err)? {
        return Ok(false);
    }
    if target_id == me {
        return Ok(true);
    }
    let shared = canvas_policy::enrollment_facts::node_user_shared_course_ids(pool, me, target_id)
        .await
        .map_err(db_err)?;
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        courses: shared.clone(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            p.node_user_visible(UserId(me), UserId(target_id), &shared)
        })
        .await
        .map_err(db_err)
}

pub(super) async fn observer_recipients(
    req: &GqlRequest,
    context_code: &str,
    recipients: &[String],
) -> Result<Option<Vec<canvas_db::inbox_store::UserBrief>>, Fallback> {
    use crate::routes::inbox::address_book::AddressBook;
    use crate::routes::inbox::conversations::normalize_recipients;
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let site_admin = crate::site_admin::id(&req.call.ctx).await?;

    let course_id = context_code.strip_prefix("course_").and_then(legacy_id);
    match course_id {
        None => Ok(None),
        Some(cid) => {
            if gdb::find_course(pool, cid).await.map_err(db_err)?.is_none() {
                Ok(None)
            } else {
                let mut ab = AddressBook::load(&req.call, me, &[], &[]).await?;
                let first = match normalize_recipients(&req.call, pool, &mut ab, me, recipients, Some(context_code), None, false, false, site_admin).await? {
                    Ok(u) => u,
                    Err(_) => Vec::new(),
                };
                let ids: Vec<i64> = first.iter().map(|u| u.id).collect();
                let obs: Vec<String> = if ids.is_empty() {
                    Vec::new()
                } else {
                    rdb::active_observer_ids_of(pool, cid, &ids)
                        .await
                        .map_err(db_err)?
                        .into_iter()
                        .map(|i| i.to_string())
                        .collect()
                };
                let users = if obs.is_empty() {
                    vec![]
                } else {
                    match normalize_recipients(&req.call, pool, &mut ab, me, &obs, Some(context_code), None, false, false, site_admin).await? {
                        Ok(u) => u,
                        Err(_) => Vec::new(),
                    }
                };
                Ok(Some(users))
            }
        }
    }
}

/// `GetRecipientsObservers` (inbox compose "include observers"):
/// `User#recipients_observers(context_code:, recipient_ids:)`.
async fn get_recipients_observers(req: &GqlRequest) -> Outcome {
    let me = req.user_id;
    let Some(raw_uid) = var_id_str(req, "userID")? else {
        return required_variable(req, "userID");
    };
    let Some(target_uid) = super::helpers::loader_id(req, &raw_uid, "User").await? else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    if target_uid != me {
        let visible = legacy_user_visible(req, target_uid).await?;
        let mut data = Map::new();
        if visible {
            let user = obj(
                vec![("id", Value::String(encode_relay_id("User", target_uid))), ("recipientsObservers", Value::Null)],
                "User",
            );
            data.insert("legacyNode".into(), user);
        } else {
            data.insert("legacyNode".into(), Value::Null);
        }
        return Ok(req.call.json(data_response(data)));
    }
    let Some(context_code) = var_str(&req.variables, "contextCode") else {
        return required_variable(req, "contextCode");
    };
    let recipients: Vec<String> = super::helpers::list_items(req.variables.get("recipientIds"))
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let after = var_str(&req.variables, "after");
    let observers_val = match observer_recipients(req, context_code, &recipients).await? {
        None => Value::Null,
        Some(users) => {
                let page = paginate_connection(&users, Some(20), after, None, None, DEFAULT_MAX_PAGE_SIZE);
                let nodes: Vec<Value> = page
                    .edges
                    .iter()
                    .map(|(_, u)| {
                        obj(
                            vec![
                                ("id", Value::String(encode_relay_id("MessageableUser", u.id))),
                                ("name", str_val(u.name.as_deref())),
                                ("_id", Value::String(u.id.to_string())),
                            ],
                            "MessageableUser",
                        )
                    })
                    .collect();
                let pi = obj(
                    vec![
                        ("endCursor", str_val(page.end_cursor.as_deref())),
                        ("hasNextPage", Value::Bool(page.has_next_page)),
                    ],
                    "PageInfo",
                );
                obj(vec![("nodes", Value::Array(nodes)), ("pageInfo", pi)], "MessageableUserConnection")
        }
    };
    let user = obj(
        vec![("id", Value::String(encode_relay_id("User", me))), ("recipientsObservers", observers_val)],
        "User",
    );
    let mut data = Map::new();
    data.insert("legacyNode".into(), user);
    Ok(req.call.json(data_response(data)))
}

/// `ViewableSubmissionsQuery` (inbox "Submission Comments"):
/// `User#viewable_submissions_connection(filter:)`.
async fn viewable_submissions(req: &GqlRequest) -> Outcome {
    use canvas_db::inbox_store;
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let Some(raw_uid) = var_id_str(req, "userID")? else {
        return required_variable(req, "userID");
    };
    let Some(target_uid) = super::helpers::loader_id(req, &raw_uid, "User").await? else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    if target_uid != me {
        let visible = legacy_user_visible(req, target_uid).await?;
        let mut data = Map::new();
        if visible {
            let user = obj(
                vec![
                    ("_id", Value::String(target_uid.to_string())),
                    ("id", Value::String(encode_relay_id("User", target_uid))),
                    ("viewableSubmissionsConnection", Value::Null),
                ],
                "User",
            );
            data.insert("legacyNode".into(), user);
        } else {
            data.insert("legacyNode".into(), Value::Null);
        }
        return Ok(req.call.json(data_response(data)));
    }
    let all_comments = req.variables.get("allComments").and_then(Value::as_bool).unwrap_or(true);
    let desc = var_str(&req.variables, "sort") == Some("desc");
    let after = var_str(&req.variables, "afterSubmission");
    let (mut course_filter, mut user_filter) = (None, None);
    for f in super::helpers::list_items(req.variables.get("filter")) {
        let f = f.as_str().unwrap_or_default();
        // Ruby regex `/.*(course|user)_(\d+)/` finds the rightmost `(course|user)_<digits>` match.
        let mut best: Option<(usize, &str, i64)> = None;
        for (prefix, kind) in [("course_", "course"), ("user_", "user")] {
            let mut pos = 0;
            while let Some(idx) = f[pos..].find(prefix) {
                let abs = pos + idx;
                let rest = &f[abs + prefix.len()..];
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                if let Ok(n) = digits.parse::<i64>() {
                    if best.is_none_or(|(b, _, _)| abs >= b) {
                        best = Some((abs, kind, n));
                    }
                }
                pos = abs + 1;
            }
        }
        if let Some((_, kind, n)) = best {
            if kind == "course" {
                course_filter = Some(n);
            } else {
                user_filter = Some(n);
            }
        }
    }

    let prefs = rdb::user_preferences_raw(pool, me).await.map_err(db_err)?;
    let prefs_map = crate::routes::users::decode_prefs_hash(prefs.as_deref())?;
    let nicks = crate::routes::dashboard::read_all_nicknames(pool, me, &prefs_map).await?;

    let mut subs = rdb::viewable_submissions(pool, me, course_filter, user_filter).await.map_err(db_err)?;
    // `submissions.sort_by { |t| t.submission_comments.last.created_at || t.last_comment_at }.reverse rescue []`
    let key = |s: &rdb::ViewableSubRow| s.last_comment_created_at.or(s.last_comment_at);
    if subs.iter().any(|s| key(s).is_none()) {
        subs.clear();
    } else {
        subs.sort_by(|a, b| key(b).cmp(&key(a)).then(b.id.cmp(&a.id)));
    }
    let total = subs.len();
    let page = paginate_connection(&subs, Some(20), after, None, None, DEFAULT_MAX_PAGE_SIZE);

    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");
    let origin = req.call.origin.as_str();

    let mut course_cache: HashMap<i64, Option<String>> = HashMap::new();
    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, s) in &page.edges {
        let (read_state, cnodes) =
            inbox_comment_nodes(req, s, &mut course_cache, &nicks, &root, can_add_pronouns, origin, desc, all_comments).await?;
        nodes.push(obj(
            vec![
                ("_id", Value::String(s.id.to_string())),
                ("readState", Value::String(read_state.into())),
                ("commentsConnection", obj(vec![("nodes", Value::Array(cnodes))], "SubmissionCommentConnection")),
            ],
            "Submission",
        ));
    }
    let end_cursor = page.edges.last().map(|(_, last)| {
        let secs = |s: &rdb::ViewableSubRow| s.submitted_at.map_or(0, |t| t.and_utc().timestamp());
        let idx = subs.iter().position(|x| secs(x) == secs(last)).unwrap_or(0);
        super::helpers::encode_cursor(idx + 1)
    });
    let pi = obj(
        vec![
            ("endCursor", str_val(end_cursor.as_deref())),
            ("hasNextPage", Value::Bool(page.has_next_page)),
            ("totalCount", json!(total)),
        ],
        "TotalCountPageInfo",
    );
    let conn = obj(vec![("nodes", Value::Array(nodes)), ("pageInfo", pi)], "SubmissionConnection");
    let user = obj(
        vec![
            ("_id", Value::String(me.to_string())),
            ("id", Value::String(encode_relay_id("User", me))),
            ("viewableSubmissionsConnection", conn),
        ],
        "User",
    );
    let mut data = Map::new();
    data.insert("legacyNode".into(), user);
    Ok(req.call.json(data_response(data)))
}

/// `GetExternalToolsQuery` (modules "add item" tool list):
/// `Lti::ContextToolFinder.all_tools_for(course, placements: [link_selection,
/// resource_selection])`.
async fn get_external_tools(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let after = var_str(&req.variables, "after");
    let Some(raw) = var_id_str(req, "courseId")? else {
        return required_variable(req, "courseId");
    };
    let Some(course_id) = super::helpers::loader_id(req, &raw, "Course").await? else {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let course = gdb::find_course(pool, course_id).await.map_err(db_err)?;
    let readable = match &course {
        Some(_) => course_rights(req, course_id).await?.0,
        None => false,
    };
    let Some(course) = course.filter(|_| readable) else {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let chain: Vec<i64> = canvas_db::accounts_rows::account_chain(pool, course.account_id)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let all_tools = if rdb::any_external_tool(pool, course_id, &chain).await.map_err(db_err)? {
        external_tool_nodes(pool, course_id, &chain).await?
    } else {
        vec![]
    };
    let page = paginate_connection(&all_tools, Some(100), after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let after_offset = after.and_then(super::helpers::decode_cursor).unwrap_or(0);
    let has_prev = after_offset > 0;
    let tools: Vec<Value> = page.edges.iter().map(|(_, t)| (*t).clone()).collect();
    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert("hasPreviousPage".into(), Value::Bool(has_prev));
    pi.insert("endCursor".into(), str_val(page.end_cursor.as_deref()));
    pi.insert("startCursor".into(), str_val(page.start_cursor.as_deref()));
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(tools));
    conn.insert("pageInfo".into(), Value::Object(pi));
    let mut c = Map::new();
    c.insert("externalToolsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(c));
    Ok(req.call.json(data_response(data)))
}

/// The `ExternalTool` nodes of [`get_external_tools`], in `all_tools_for`'s order
/// (`best_unicode_collation_key(name), id`).
async fn external_tool_nodes(pool: &canvas_db::PgPool, course_id: i64, chain: &[i64]) -> Result<Vec<Value>, Fallback> {
    use crate::routes::lti::settings as ls;
    let all = canvas_db::lti_rows::list_active_tools_for_contexts(pool, &[course_id], chain, &[])
        .await
        .map_err(db_err)?;
    let ids: Vec<i64> = all.iter().map(|t| t.id).collect();
    let placements = canvas_db::lti_rows::placements_for_tools(pool, &ids).await.map_err(db_err)?;
    let has_row = |id: i64| {
        placements
            .iter()
            .any(|(t, p)| *t == id && (p == "link_selection" || p == "resource_selection"))
    };
    let blank = |s: &Option<String>| s.as_deref().is_none_or(str::is_empty);
    let mut tools: Vec<_> = all
        .into_iter()
        .filter(|t| {
            has_row(t.id) || (t.lti_version == "1.1" && !t.not_selectable && !(blank(&t.url) && blank(&t.domain)))
        })
        .collect();
    if tools.len() > 1 {
        let names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
        let order = rdb::icu_order(pool, &names).await.map_err(db_err)?;
        tools.sort_by_key(|t| (order.iter().position(|n| n == &t.name), t.id));
    }
    let mut out = Vec::with_capacity(tools.len());
    for t in &tools {
        let settings = ls::parse_settings(t.settings.as_deref())?;
        let str_or_null = |v: Option<&str>| v.map_or(Value::Null, |s| Value::String(s.to_string()));
        let url = settings
            .get("url")
            .and_then(Value::as_str)
            .or(t.url.as_deref());
        let place = |ty: &str| -> Value {
            if !placements.iter().any(|(id, p)| *id == t.id && p == ty) {
                return Value::Null;
            }
            let u = match ls::extension_setting_prop(t, &settings, ty, "url") {
                Value::Null => ls::extension_default_value(t, ty, "url"),
                v => v,
            };
            json!({"title": ls::label_for(t, &settings, Some(ty), "en"), "url": u})
        };
        out.push(json!({
            "_id": t.id.to_string(),
            "name": t.name,
            "description": str_or_null(t.description.as_deref()),
            "domain": str_or_null(t.domain.as_deref()),
            "url": str_or_null(url),
            "placements": {
                "courseAssignmentsMenu": place("course_assignments_menu"),
                "moduleIndexMenuModal": place("module_index_menu_modal"),
                "assignmentSelection": place("assignment_selection"),
                "linkSelection": place("link_selection"),
                "moduleMenuModal": place("module_menu_modal"),
            },
        }));
    }
    Ok(out)
}

/// `Course#users_visible_to(current_user)` for roster queries: `None` when the
/// user sees every section, or the visible sections (`Some(vec![])` for `:restricted`).
pub(super) async fn section_visibility(req: &GqlRequest, course_id: i64) -> Result<Option<Vec<i64>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let vis = rdb::user_section_visibilities(pool, course_id, req.user_id).await.map_err(db_err)?;
    if vis.is_empty() || !vis.iter().all(|(_, limited)| *limited) {
        return Ok(None);
    }
    let (r1, r2) = course_rights_pair(req, course_id, "manage_grades", "view_all_grades").await?;
    let (r3, r4) = course_rights_pair(req, course_id, "read_as_admin", "manage_students").await?;
    let (r5, roster) = course_rights_pair(req, course_id, "allow_course_admin_actions", "read_roster").await?;
    if !roster && !(r1 || r2 || r3 || r4 || r5) {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(vis.iter().map(|(s, _)| *s).collect()))
}

/// Users with an enrollment in the sections from [`section_visibility`].
pub(super) async fn section_visible_user_ids(req: &GqlRequest, course_id: i64) -> Result<Option<HashSet<i64>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(sections) = section_visibility(req, course_id).await? else {
        return Ok(None);
    };
    Ok(Some(rdb::users_in_sections(pool, course_id, &sections).await.map_err(db_err)?.into_iter().collect()))
}

/// Enrollment ids `apply_enrollment_visibility` keeps (students in visible sections).
pub(super) async fn section_visible_enrollment_ids(req: &GqlRequest, course_id: i64) -> Result<Option<HashSet<i64>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(sections) = section_visibility(req, course_id).await? else {
        return Ok(None);
    };
    Ok(Some(rdb::enrollment_ids_in_sections(pool, course_id, &sections).await.map_err(db_err)?.into_iter().collect()))
}

/// One submission's `commentsConnection` nodes (`InboxSubmissionComment`) and
/// `readState`.
#[allow(clippy::too_many_arguments)]
async fn inbox_comment_nodes(
    req: &GqlRequest,
    s: &rdb::ViewableSubRow,
    course_cache: &mut HashMap<i64, Option<String>>,
    nicks: &HashMap<i64, String>,
    root: &canvas_db::inbox_store::AccountBrief,
    can_add_pronouns: bool,
    origin: &str,
    desc: bool,
    all_comments: bool,
) -> Result<(&'static str, Vec<Value>), Fallback> {
    use canvas_db::inbox_store;
    use canvas_policy::coursework_facts::{self, CourseworkScope};
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let now = req.call.ctx.clock.now_naive();
    let is_owner = s.user_id == me;
    if !course_cache.contains_key(&s.course_id) {
        let name = rdb::course_conclusion(pool, s.course_id)
            .await
            .map_err(db_err)?
            .and_then(|(n, _, _, _)| n);
        course_cache.insert(s.course_id, name);
    }
    let course_name = course_cache.get(&s.course_id).cloned().flatten();
    let course_nick = nicks.get(&s.course_id).cloned();

    let scope = GroupScope {
        users: vec![UserId(me), UserId(s.user_id)],
        courses: vec![CourseId(s.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let cw = CourseworkScope { submissions: vec![s.id], assignments: vec![s.assignment_id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let (can_comment, can_view_all_grades) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(me));
            let cc = facts.coursework.submissions.get(&s.id).is_some_and(|sf| p.grants(sf, u, "comment"));
            let vag = facts.courses.get(&CourseId(s.course_id)).is_some_and(|c| p.grants(c, u, "view_all_grades"));
            (cc, vag)
        })
        .await
        .map_err(db_err)?;
    let can_reply = s.assignment_published && can_comment;

    let comments = rdb::submission_comments(pool, &[s.id]).await.map_err(db_err)?;
    let posted = s.posted_at.is_some();
    let mut visible: Vec<&rdb::SubCommentRow> = comments
        .iter()
        .filter(|c| c.draft != Some(true))
        .filter(|c| all_comments || c.attempt.is_none() || c.attempt == s.attempt)
        .filter(|c| {
            if can_view_all_grades {
                return true;
            }
            c.hidden != Some(true)
                && (c.author_id == Some(me) || s.posted_comments_at.is_some() || posted)
        })
        .collect();
    visible.sort_by_key(|c| (c.created_at.and_utc().timestamp(), c.id));
    if desc {
        visible.reverse();
    }
    let ids: Vec<i64> = visible.iter().map(|c| c.id).collect();
    let viewed: HashSet<i64> = rdb::viewed_comment_ids(pool, me, &ids).await.map_err(db_err)?.into_iter().collect();
    let author_ids: Vec<i64> = visible.iter().filter_map(|c| c.author_id).collect();
    let authors: HashMap<i64, canvas_db::inbox_store::UserBrief> = inbox_store::users_by_ids(pool, &author_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|u| (u.id, u))
        .collect();

    let parts: Vec<String> = rdb::submission_participations(pool, &[s.id], me)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(_, _, ws)| ws)
        .collect();
    let read_state = if !parts.is_empty() {
        if parts.iter().any(|w| w == "unread") { "unread" } else { "read" }
    } else if !posted {
        "read"
    } else if s.grade.is_some() || s.score.is_some() {
        "unread"
    } else if comments
        .iter()
        .any(|c| c.draft != Some(true) && c.hidden != Some(true) && c.author_id != Some(s.user_id))
    {
        "unread"
    } else {
        "read"
    };

    let anonymize_peer = s.anonymous_peer_reviews == Some(true);
    let anonymize_student = s.anonymous_grading == Some(true) && !posted;
    let mut cnodes = Vec::with_capacity(visible.len());
    for c in &visible {
        let hide_author = match c.author_id {
            None => true,
            Some(aid) if aid == me => false,
            Some(aid) if aid == s.user_id && anonymize_student => true,
            Some(_) => !can_view_all_grades && (c.anonymous == Some(true) || (c.assessment_request_id.is_some() && anonymize_peer)),
        };
        let author = if hide_author {
            Value::Null
        } else {
            match c.author_id.and_then(|a| authors.get(&a)) {
                Some(u) => super::ops_inbox_outcomes::inbox_user_json(req, u, origin, root, can_add_pronouns, true).await?,
                None => Value::Null,
            }
        };
        let text = plain_comment(c.comment.as_deref());
        let html = match c.comment.as_deref() {
            None => Value::Null,
            Some(raw) => Value::String(crate::user_content::sanitize(raw)?),
        };
        let ctx_name = course_name.as_deref();
        cnodes.push(obj(
            vec![
                ("_id", Value::String(c.id.to_string())),
                ("id", Value::String(encode_relay_id("SubmissionComment", c.id))),
                ("submissionId", Value::String(s.id.to_string())),
                ("createdAt", Value::String(iso8601(c.created_at))),
                ("attempt", json!(c.attempt.unwrap_or(0))),
                ("canReply", Value::Bool(can_reply)),
                ("author", author),
                (
                    "assignment",
                    obj(
                        vec![
                            ("id", Value::String(encode_relay_id("Assignment", s.assignment_id))),
                            ("_id", Value::String(s.assignment_id.to_string())),
                            ("name", str_val(s.assignment_title.as_deref())),
                        ],
                        "Assignment",
                    ),
                ),
                ("comment", text),
                ("htmlComment", html),
                (
                    "course",
                    obj(
                        vec![
                            ("_id", Value::String(s.course_id.to_string())),
                            ("courseNickname", str_val(course_nick.as_deref())),
                            ("contextName", str_val(ctx_name)),
                            ("assetString", Value::String(format!("course_{}", s.course_id))),
                        ],
                        "Course",
                    ),
                ),
                ("read", Value::Bool(read_state == "read" || viewed.contains(&c.id))),
            ],
            "SubmissionComment",
        ));
    }
    let _ = is_owner;
    Ok((read_state, cnodes))
}

/// The `InboxSubmissionComment` node of comment `cid` on submission `sid`,
/// for `CreateInboxSubmissionComment`'s payload.
pub(super) async fn inbox_comment_node(req: &GqlRequest, sid: i64, cid: Option<i64>) -> Result<Option<Value>, Fallback> {
    use canvas_db::inbox_store;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(s) = rdb::viewable_submission_by_id(pool, sid).await.map_err(db_err)? else {
        return Ok(None);
    };
    let prefs = rdb::user_preferences_raw(pool, req.user_id).await.map_err(db_err)?;
    let prefs_map = crate::routes::users::decode_prefs_hash(prefs.as_deref())?;
    let nicks = crate::routes::dashboard::read_all_nicknames(pool, req.user_id, &prefs_map).await?;
    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");
    let mut cache = HashMap::new();
    let (_, nodes) =
        inbox_comment_nodes(req, &s, &mut cache, &nicks, &root, can_add_pronouns, req.call.origin.as_str(), false, true).await?;
    let Some(cid) = cid else { return Ok(None) };
    let id = Value::String(cid.to_string());
    Ok(nodes.into_iter().find(|n| n.get("_id") == Some(&id)))
}

/// `GetInboxSubmissionComments` (inbox submission comment thread).
async fn inbox_submission_comments(req: &GqlRequest) -> Outcome {
    use canvas_db::inbox_store;
    let pool = req.call.ctx.app.db.default_pool();
    let all_comments = req.variables.get("allComments").and_then(Value::as_bool).unwrap_or(true);
    let after = var_str(&req.variables, "afterComment");
    let desc = var_str(&req.variables, "sort") == Some("desc");
    let Some(raw) = var_id_str(req, "submissionID")? else {
        return required_variable(req, "submissionID");
    };
    let sid = match super::helpers::legacy_node_id(req, &raw, "Submission").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(s) = rdb::viewable_submission_by_id(pool, sid).await.map_err(db_err)? else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    // `legacyNode(type: Submission)` checks `:read`.
    let Some(st) = rdb::student_submission(pool, sid).await.map_err(db_err)? else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let (readable, _) = submission_rights(req, s.course_id, s.assignment_id, &st).await?;
    if !readable {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }
    let prefs = rdb::user_preferences_raw(pool, req.user_id).await.map_err(db_err)?;
    let prefs_map = crate::routes::users::decode_prefs_hash(prefs.as_deref())?;
    let nicks = crate::routes::dashboard::read_all_nicknames(pool, req.user_id, &prefs_map).await?;
    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");
    let mut cache = HashMap::new();
    let (_, nodes) =
        inbox_comment_nodes(req, &s, &mut cache, &nicks, &root, can_add_pronouns, req.call.origin.as_str(), desc, all_comments).await?;
    let total = nodes.len();
    let page = paginate_connection(&nodes, Some(20), after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_nodes: Vec<Value> = page.edges.iter().map(|(_, v)| (*v).clone()).collect();
    let pi = obj(
        vec![
            ("endCursor", str_val(page.end_cursor.as_deref())),
            ("hasNextPage", Value::Bool(page.has_next_page)),
            ("totalCount", json!(total)),
        ],
        "TotalCountPageInfo",
    );
    let node = obj(
        vec![
            ("_id", Value::String(s.id.to_string())),
            ("id", Value::String(encode_relay_id("Submission", s.id))),
            ("commentsConnection", obj(vec![("nodes", Value::Array(page_nodes)), ("pageInfo", pi)], "SubmissionCommentConnection")),
            ("user", obj(vec![("_id", Value::String(s.user_id.to_string()))], "User")),
        ],
        "Submission",
    );
    let mut data = Map::new();
    data.insert("legacyNode".into(), node);
    Ok(req.call.json(data_response(data)))
}
