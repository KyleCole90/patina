//! Student & teacher-for-student grade summary HTML pages:
//! - `GET /courses/{course_id}/grades` (`gradebooks#grade_summary`)
//! - `GET /courses/{course_id}/grades/`
//! - `GET /courses/{course_id}/grades/{user_id}`

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::feature_flags::ContextRef;
use canvas_db::gradebook_rows::{
    self as db, CourseRow, GradeSummaryAssignmentRow, GradeSummaryCommentRow,
    GradeSummaryGroupRow, GradeSummaryRubricAssessmentRow, GradeSummaryRubricAssociationRow,
    GradeSummaryRubricRow, GradeSummaryStatRow, GradeSummaryStudentRow, GradeSummarySubmissionRow,
    GradingPeriodRow,
};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::pages::{
    build_grading_periods_json, custom_grade_status_as_json, flag_on,
    resolve_course_grading_standard_row, resolve_outcome_proficiency_json,
    restrict_quantitative_data,
};
use super::{PrefSubKey, get_user_preference};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Crumb, Owner, Page, Req, Shell};
use crate::redirect::{found, html_escape};

const GRADE_SUMMARY_RIGHTS: &[&'static str] = &[
    "read",
    "manage",
    "manage_grades",
    "manage_rubrics",
    "view_all_grades",
    "manage_students",
    "manage_grading_schemes",
    "read_roster",
    "read_as_admin",
];

pub async fn grade_summary_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    if crate::api::format::segment(&course_id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        handle_grade_summary(req, headers, course_id, None)
    })
    .await
}

pub async fn grade_summary_show(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    // the format is routed before `require_user`: `3.xml` logged out is a 401
    let user_id = match crate::api::format::segment(&course_id)
        .and_then(|_| crate::api::format::split(&user_id).map(|(id, _)| id))
    {
        Ok(id) => id.to_string(),
        Err(_) => return crate::api::format::no_route(&app, req).await,
    };
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        handle_grade_summary(req, headers, course_id, Some(user_id))
    })
    .await
}

/// Ruby `Float#to_s` (`94.0`, `9.5`)
fn ruby_float_to_s(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn ruby_round_if_whole(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if (rounded - rounded.trunc()).abs() < 1e-9 {
        format!("{}", rounded.trunc() as i64)
    } else {
        // Trim trailing zeros after decimal point (e.g. 85.50 -> "85.5")
        let s = format!("{rounded:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn ruby_pct(v: f64) -> String {
    format!("{}%", ruby_round_if_whole(v))
}

fn replace_dash_with_minus(s: &str) -> String {
    s.replace('-', "\u{2212}")
}

fn format_datetime_string(dt: NaiveDateTime, now: NaiveDateTime, is_due_date: bool) -> String {
    if is_due_date {
        crate::page::dates::due(dt, now)
    } else {
        crate::page::dates::event(dt, now)
    }
}

fn parse_rules_hash(rules: Option<&str>) -> Map<String, Value> {
    let mut m = Map::new();
    let mut never_drop: Vec<Value> = Vec::new();
    for line in rules.unwrap_or("").split('\n') {
        if let Some((k, v)) = line.split_once(':') {
            if k == "never_drop" {
                never_drop.push(Value::String(v.to_string()));
            } else if let Ok(n) = v.trim().parse::<i64>() {
                m.insert(k.to_string(), json!(n));
            }
        }
    }
    if !never_drop.is_empty() {
        m.insert("never_drop".into(), Value::Array(never_drop));
    }
    m
}

fn submission_types_vec(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn expects_submission(sub_types: &[String]) -> bool {
    sub_types.iter().any(|t| {
        matches!(
            t.as_str(),
            "online_quiz"
                | "online_text_entry"
                | "online_url"
                | "online_upload"
                | "media_recording"
                | "student_annotation"
                | "discussion_topic"
                | "external_tool"
                | "basic_lti_launch"
        )
    })
}

fn submission_post_manually(a: &GradeSummaryAssignmentRow, course_post_manually: bool) -> bool {
    a.post_manually.unwrap_or(course_post_manually)
}

fn submission_hide_grade_from_student(
    sub: Option<&GradeSummarySubmissionRow>,
    a: &GradeSummaryAssignmentRow,
    course_post_manually: bool,
) -> bool {
    let Some(s) = sub else {
        return true;
    };
    hide_grade(s, submission_post_manually(a, course_post_manually))
}

/// `Submission#hide_grade_from_student?` under the assignment's `post_manually?`.
fn hide_grade(s: &GradeSummarySubmissionRow, post_manually: bool) -> bool {
    if post_manually {
        s.posted_at.is_none()
    } else {
        let graded_or_resub = s.workflow_state == "graded"
            || (s.workflow_state == "submitted" && s.grade.is_some());
        graded_or_resub && s.posted_at.is_none()
    }
}

fn submission_seconds_late(
    sub: &GradeSummarySubmissionRow,
    effective_due_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> i64 {
    if let Some(ov) = sub.seconds_late_override {
        return ov.max(0);
    }
    let due = sub.cached_due_date.or(effective_due_at);
    let Some(due) = due else {
        return 0;
    };
    let compare_at = sub.submitted_at.unwrap_or(now);
    let secs = (compare_at - due).num_seconds();
    secs.max(0)
}

fn submission_late(
    sub: &GradeSummarySubmissionRow,
    effective_due_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> bool {
    if sub.excused.unwrap_or(false) || sub.custom_grade_status_id.is_some() {
        return false;
    }
    if let Some(ref lps) = sub.late_policy_status {
        if !lps.is_empty() {
            return lps == "late";
        }
    }
    sub.submitted_at.is_some() && submission_seconds_late(sub, effective_due_at, now) > 0
}

fn submission_missing(
    sub: &GradeSummarySubmissionRow,
    a: &GradeSummaryAssignmentRow,
    effective_due_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> bool {
    if sub.excused.unwrap_or(false) || sub.custom_grade_status_id.is_some() {
        return false;
    }
    let lps = sub.late_policy_status.as_deref().filter(|s| !s.is_empty());
    if sub.grader_id.is_some() && lps.is_none() {
        return false;
    }
    if let Some(lps) = lps {
        return lps == "missing";
    }
    if sub.submitted_at.is_some() {
        return false;
    }
    if submission_seconds_late(sub, effective_due_at, now) <= 0 {
        return false;
    }
    let st = submission_types_vec(a.submission_types.as_deref());
    sub.cached_quiz_lti || expects_submission(&st)
}

fn submission_extended(sub: &GradeSummarySubmissionRow) -> bool {
    if sub.excused.unwrap_or(false) || sub.custom_grade_status_id.is_some() {
        return false;
    }
    sub.late_policy_status.as_deref() == Some("extended")
}

fn ungraded_submission_icon_html(submission_type: &str, is_new_quizzes: bool) -> String {
    let attrs: Option<(&str, &str)> = if is_new_quizzes {
        Some(("icon-quiz icon-Solid", "New Quizzes Submission"))
    } else {
        match submission_type {
            "online_url" => Some(("icon-link", "Online Url Submission")),
            "online_text_entry" => Some(("icon-text", "Text Entry Submission")),
            "online_upload" => Some(("icon-document", "File Upload Submission")),
            "discussion_topic" => Some(("icon-discussion", "Discussion Submission")),
            "online_quiz" => Some(("icon-quiz", "Quiz Submission")),
            "media_recording" => Some(("icon-filmstrip", "Media Submission")),
            "student_annotation" => Some(("icon-annotate", "Student Annotation")),
            _ => None,
        }
    };
    match attrs {
        Some((cls, text)) => format!(
            "<i class=\"submission_icon {cls}\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">{text}</span>"
        ),
        None => "-".to_string(),
    }
}

fn student_score_display_html(
    sub: Option<&GradeSummarySubmissionRow>,
    grading_type: &str,
    student_view: bool,
) -> String {
    let Some(s) = sub else {
        return "-".to_string();
    };
    let (score, grade) = if student_view {
        (s.published_score, s.published_grade.as_deref())
    } else {
        (s.score, s.grade.as_deref())
    };
    if s.excused.unwrap_or(false) {
        return "EX".to_string();
    }
    if let Some(g) = grade {
        if s.workflow_state != "pending_review" {
            return match grading_type {
                "pass_fail" => {
                    let pass = score.is_some_and(|v| v > 0.0) || g == "complete";
                    if pass {
                        "<i class=\"graded_icon icon-check\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Complete</span>".to_string()
                    } else {
                        "<i class=\"graded_icon icon-x\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Incomplete</span>".to_string()
                    }
                }
                "percent" => {
                    let f = g.trim_end_matches('%').parse::<f64>().unwrap_or(0.0);
                    ruby_pct(f)
                }
                "points" => ruby_round_if_whole(score.unwrap_or(0.0)),
                "gpa_scale" | "letter_grade" => String::new(),
                _ => String::new(),
            };
        }
    }
    if let Some(ref st) = s.submission_type {
        if !st.is_empty() {
            return ungraded_submission_icon_html(st, s.cached_quiz_lti);
        }
    }
    "-".to_string()
}

fn comment_author_name(c: &GradeSummaryCommentRow) -> String {
    if let Some(ref n) = c.author_short_name {
        if !n.is_empty() {
            return n.clone();
        }
    }
    if let Some(ref n) = c.author_full_name {
        if !n.is_empty() {
            return n.clone();
        }
    }
    if let Some(ref n) = c.author_name {
        if !n.is_empty() {
            return n.clone();
        }
    }
    "Unknown User".to_string()
}

fn display_score_str(
    sub: Option<&GradeSummarySubmissionRow>,
    grading_type: &str,
    hide: bool,
    points_based: bool,
) -> String {
    if hide {
        return String::new();
    }
    let Some(s) = sub else {
        return String::new();
    };
    let pub_score = match s.published_score {
        Some(v) => {
            if points_based {
                format!("{:.2}", (v * 100.0).round() / 100.0)
            } else {
                ruby_round_if_whole(v)
            }
        }
        None => String::new(),
    };
    let is_letter_or_gpa = matches!(grading_type, "letter_grade" | "gpa_scale");
    let pub_grade = if is_letter_or_gpa {
        match s.published_grade.as_deref() {
            Some(g) => format!("({})", replace_dash_with_minus(g)),
            None => String::new(),
        }
    } else {
        String::new()
    };
    format!("{pub_score} {pub_grade}")
}

fn trunc_minute(dt: NaiveDateTime) -> NaiveDateTime {
    dt.date()
        .and_hms_opt(dt.hour(), dt.minute(), 0)
        .unwrap_or(dt)
}

fn period_in_date_range(p: &GradingPeriodRow, now: NaiveDateTime) -> bool {
    let cur = trunc_minute(now);
    trunc_minute(p.start_date) < cur && cur <= trunc_minute(p.end_date)
}

/// Checks `student_enrollment.grants_right?(me, :read_grades)` for a batch of enrollments.
async fn read_grades_permissions(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    shell: &Shell,
    course: &CourseRow,
    enrollment_ids: &[i64],
    student_user_ids: &[i64],
    now: NaiveDateTime,
) -> Result<HashMap<i64, bool>, Fallback> {
    let mut users = vec![UserId(shell.user.id)];
    for &uid in student_user_ids {
        if uid != shell.user.id {
            users.push(UserId(uid));
        }
    }
    let scope = GroupScope {
        users,
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
            AccountId(shell.site_admin),
        ],
        courses: vec![CourseId(course.id)],
        enrollments: enrollment_ids.to_vec(),
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut pf = crate::policy_flags::PolicyFlags::new(fenv.registry);
    let me = Some(UserId(shell.user.id));
    pf.settle(fenv, |f| {
        let pol = Policy::new(&facts, f, now);
        let mut out = HashMap::with_capacity(enrollment_ids.len());
        for &eid in enrollment_ids {
            let ok = facts
                .group_facts
                .enrollments
                .get(&eid)
                .is_some_and(|enr| pol.grants(enr, me, "read_grades"));
            out.insert(eid, ok);
        }
        out
    })
    .await
    .map_err(crate::api::raised::db_err)
}

/// The users `course.grants_any_right?(user, *rights)` holds for, via `canvas_policy`.
async fn users_granted_any(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    shell: &Shell,
    course: &CourseRow,
    author_ids: &[i64],
    rights: &[&str],
    now: NaiveDateTime,
) -> Result<HashSet<i64>, Fallback> {
    if author_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut users: Vec<UserId> = author_ids.iter().copied().map(UserId).collect();
    users.sort_unstable_by_key(|u| u.0);
    users.dedup();
    let scope = GroupScope {
        users: users.clone(),
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
            AccountId(shell.site_admin),
        ],
        courses: vec![CourseId(course.id)],
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut pf = crate::policy_flags::PolicyFlags::new(fenv.registry);
    pf.settle(fenv, |f| {
        let pol = Policy::new(&facts, f, now);
        let mut allowed = HashSet::new();
        if let Some(c) = facts.courses.get(&CourseId(course.id)) {
            for uid in &users {
                if rights.iter().any(|r| pol.grants(c, Some(*uid), r)) {
                    allowed.insert(uid.0);
                }
            }
        }
        allowed
    })
    .await
    .map_err(crate::api::raised::db_err)
}

/// Checks `student_enrollment.grants_right?(me, :read_grades)` via `canvas_policy`.
async fn can_read_enrollment_grades(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    shell: &Shell,
    course: &CourseRow,
    enrollment_id: i64,
    student_user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let map = read_grades_permissions(
        pool,
        fenv,
        shell,
        course,
        &[enrollment_id],
        &[student_user_id],
        now,
    )
    .await?;
    Ok(map.get(&enrollment_id).copied().unwrap_or(false))
}

struct EffectiveAssignment<'a> {
    row: &'a GradeSummaryAssignmentRow,
    due_at: Option<NaiveDateTime>,
}

/// `render_unauthorized_action` in the course, on the grades tab.
async fn refuse(req: &Req, shell: &Shell, headers: &axum::http::HeaderMap, ctx: CourseShell) -> Result<Response, Fallback> {
    if crate::page::page_suffix(&req.path).is_some_and(|f| !matches!(f, "html" | "pdf")) {
        return Err(Fallback::UNAUTHORIZED);
    }
    let pool = req.ctx.app.db.default_pool();
    let env = canvas_db::page_env_store::course_env(pool, ctx.course.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let public = env.is_public.unwrap_or(false).then(|| env.name.clone().unwrap_or_default());
    crate::routes::groups_collab::pages::render_unauthorized_page(
        req,
        shell,
        headers,
        // nothing calls `js_env` before the refusal: the view's call is the first
        Box::new(move |p| Page { js_env_from_view: true, ..ctx.page(p) }),
        public.as_deref(),
        Some("grades"),
        false,
    )
    .await
}

async fn handle_grade_summary(
    req: Req,
    headers: axum::http::HeaderMap,
    raw_course_id: String,
    raw_user_id: Option<String>,
) -> Result<Response, Fallback> {
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course_id, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };
    let shell = Shell::load_k5_nicknames(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let course = db::find_course_by_id(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let now = req.ctx.clock.now_naive();
    let me = shell.user.id;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    // `GradeSummaryPresenter#user_needs_redirection?`, before the layout's
    // course shell (Rails renders no page, so writes no badge count row)
    if raw_user_id.is_none()
        && !shell.anonymous
        && course.workflow_state != "deleted"
        && course.root_account_id == shell.root.id
        && !users_granted_any(pool, &fenv, &shell, &course, &[me], &["manage_grades", "view_all_grades"], now)
            .await?
            .is_empty()
    {
        return Ok(found(&format!("{}/courses/{course_id}/gradebook", shell.base_url)));
    }
    let ctx = CourseShell::load(&req, &shell, course_id, GRADE_SUMMARY_RIGHTS).await?;
    ctx.configure_dates(&shell)?;
    let elevated = ctx.can("manage_grades") || ctx.can("view_all_grades");

    // Resolve target student enrollment (matching `GradeSummaryPresenter#student_enrollment`)
    let observed_raw = db::grade_summary_observed_students(pool, course_id, me).await?;
    let mut observed_by_user: Vec<(GradeSummaryStudentRow, Vec<i64>)> = Vec::new();
    let mut obs_idx: HashMap<i64, usize> = HashMap::new();
    for row in observed_raw {
        if let Some(&idx) = obs_idx.get(&row.user_id) {
            observed_by_user[idx].1.push(row.enrollment_id);
        } else {
            let idx = observed_by_user.len();
            obs_idx.insert(row.user_id, idx);
            let eid = row.enrollment_id;
            observed_by_user.push((row, vec![eid]));
        }
    }
    let student: GradeSummaryStudentRow = if let Some(ref uid_str) = raw_user_id {
        let raw = crate::routes::gradebook::strip_json_ext(uid_str);
        let id_regex = (1..=19).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit());
        // past i64 no user can match
        let Some(target_uid) = id_regex.then(|| raw.parse::<i64>().unwrap_or(0)) else {
            // `validate_id`: an id that isn't `Api::ID_REGEX` raises `RecordNotFound`
            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades"))));
        };
        let Some(st) =
            db::find_grade_summary_student(pool, course_id, target_uid, elevated).await?
        else {
            return refuse(&req, &shell, &headers, ctx).await;
        };
        st
    } else if !observed_by_user.is_empty() {
        let mut sorted: Vec<&GradeSummaryStudentRow> =
            observed_by_user.iter().map(|(r, _)| r).collect();
        sorted.sort_by(|a, b| {
            a.sortable_name
                .as_deref()
                .unwrap_or("")
                .cmp(b.sortable_name.as_deref().unwrap_or(""))
        });
        sorted[0].clone()
    } else {
        let Some(st) = db::find_grade_summary_student(pool, course_id, me, false).await? else {
            return refuse(&req, &shell, &headers, ctx).await;
        };
        st
    };

    // Authorization: `authorized_action(@context, @current_user, :read)` AND
    // `authorized_action(student_enrollment, @current_user, :read_grades)`
    if !ctx.can("read") {
        return refuse(&req, &shell, &headers, ctx).await;
    }
    if !can_read_enrollment_grades(
        pool,
        &fenv,
        &shell,
        &course,
        student.enrollment_id,
        student.user_id,
        now,
    )
    .await?
    {
        return refuse(&req, &shell, &headers, ctx).await;
    }

    // Grading periods (`set_current_grading_period`)
    let (gp_group, gp_rows) =
        db::course_grading_periods(pool, course.id, course.enrollment_term_id).await?;
    let has_gp = !gp_rows.is_empty();
    let current_gp_id: Option<i64> = if has_gp {
        if let Some(raw_gpid) = req.params.get("grading_period_id").filter(|s| !s.is_empty()) {
            Some(crate::api::paginate::ruby_to_i(raw_gpid))
        } else {
            let cur = gp_rows
                .iter()
                .find(|p| period_in_date_range(p, now))
                .map(|p| p.id)
                .unwrap_or(0);
            Some(cur)
        }
    } else {
        None
    };
    let view_all_gp = current_gp_id == Some(0);
    let active_gp_id = if has_gp && !view_all_gp {
        current_gp_id
    } else {
        None
    };
    let weighted_gp = has_gp
        && gp_group
            .as_ref()
            .is_some_and(|g| g.course_id.is_none() && g.weighted.unwrap_or(false));
    let aggregate_by_gp = has_gp && view_all_gp && weighted_gp;

    let course_ref = ContextRef::Course(course.id);
    let root_ref = ContextRef::Account(course.root_account_id);
    let sa_ref = ContextRef::Account(shell.site_admin);

    let student_is_user = student.user_id == me;
    let user_is_observer = obs_idx.contains_key(&student.user_id);
    let multiple_observed = observed_by_user.len() > 1;
    let mut course_nicknames: HashMap<i64, String> = HashMap::new();
    for (sk, val) in db::grade_summary_user_nicknames(pool, me).await? {
        if let Ok(cid) = sk.parse::<i64>() {
            if let Some(raw) = val {
                let decoded = match canvas_core::yaml::decode(&raw) {
                    Ok(Yaml::Str(s)) => s,
                    Ok(Yaml::Symbol(s)) => s,
                    Ok(Yaml::Int(n)) => n.to_string(),
                    Ok(Yaml::Float(f)) => f.to_string(),
                    Ok(Yaml::Nil) => continue,
                    _ => raw,
                };
                if !decoded.is_empty() {
                    course_nicknames.insert(cid, decoded);
                }
            }
        }
    }

    let account_chain = db::account_chain_settings(pool, course.account_id).await?;
    let account_chain_ids: Vec<i64> = account_chain.iter().map(|(id, _)| *id).collect();
    let course_settings = Settings::parse(course.settings.as_deref());
    let root_settings = Settings::parse(course.root_account_settings.as_deref());

    let rqd = restrict_quantitative_data(
        pool,
        &fenv,
        &req.ctx.app.flags,
        &course_settings,
        course.root_account_id,
        course.account_id,
        me,
        now,
    )
    .await?;
    let summary_upgrade = flag_on(&fenv, sa_ref, "student_grade_summary_upgrade").await?;
    let custom_statuses_enabled = flag_on(&fenv, sa_ref, "custom_gradebook_statuses").await?;
    let hide_zero_quizzes = flag_on(&fenv, sa_ref, "hide_zero_point_quizzes_option").await?;
    let peer_review_flag = flag_on(&fenv, course_ref, "peer_review_allocation_and_grading").await?;
    let a2_student = flag_on(&fenv, course_ref, "assignments_2_student").await?;
    let ignore_unposted_anon =
        flag_on(&fenv, root_ref, "grade_calc_ignore_unposted_anonymous").await?;
    let non_scoring_rubrics = flag_on(&fenv, root_ref, "non_scoring_rubrics").await?;
    let new_gb_plagiarism_icon =
        flag_on(&fenv, root_ref, "new_gradebook_plagiarism_indicator").await?;
    let range_rating_enabled = flag_on(&fenv, root_ref, "rubric_criterion_range").await?;
    let student_og_enabled = flag_on(&fenv, course_ref, "student_outcome_gradebook").await?;
    let default_lmgb = flag_on(&fenv, course_ref, "default_to_learning_mastery_gradebook").await?;
    let os_results = flag_on(&fenv, course_ref, "outcome_service_results_to_canvas").await?;
    let enhanced_stats = flag_on(&fenv, sa_ref, "enhanced_grade_statistics").await?;
    let final_grade_override_flag = flag_on(&fenv, course_ref, "final_grades_override").await?;
    let allow_fgo = final_grade_override_flag
        && course_settings
            .get("allow_final_grade_override")
            .and_then(|v| v.as_str())
            == Some("true");
    let suppress_assignments = root_settings.truthy("suppress_assignments");

    // Assignment order preference (uses `course.id` as sub_key per Rails line 1897!)
    let assignment_order = match get_user_preference(
        pool,
        me,
        "course_grades_assignment_order",
        &PrefSubKey::Int(course.id),
    )
    .await?
    {
        Some(Yaml::Str(s) | Yaml::Symbol(s))
            if matches!(s.as_str(), "due_at" | "title" | "module" | "assignment_group") =>
        {
            s
        }
        _ => "due_at".to_string(),
    };

    // Load assignment groups, assignments, overrides, submissions
    let groups = db::grade_summary_assignment_groups(pool, course.id).await?;
    let group_map: HashMap<i64, &GradeSummaryGroupRow> = groups.iter().map(|g| (g.id, g)).collect();
    let mut raw_assignments = db::grade_summary_assignments(pool, course.id, hide_zero_quizzes).await?;

    if peer_review_flag {
        let pr_parent_ids: Vec<i64> = raw_assignments
            .iter()
            .filter(|a| a.peer_reviews.unwrap_or(false))
            .map(|a| a.id)
            .collect();
        if !pr_parent_ids.is_empty() {
            let pr_subs = db::grade_summary_peer_review_sub_assignments(pool, &pr_parent_ids).await?;
            raw_assignments.extend(pr_subs);
        }
    }
    let course_has_tii_creds =
        canvas_db::submissions_rows::turnitin_account_creds(pool, course.account_id)
            .await?
            .is_some();
    let presenter_turnitin_enabled = course_has_tii_creds
        && raw_assignments
            .iter()
            .any(|a| a.turnitin_enabled.unwrap_or(false));

    let raw_aids: Vec<i64> = raw_assignments.iter().map(|a| a.id).collect();
    let student_sections = db::student_active_section_ids(pool, course.id, student.user_id).await?;
    let overrides =
        db::grade_summary_overrides(pool, &raw_aids, student.user_id, &student_sections).await?;
    let mut ov_by_asg: HashMap<i64, Vec<&db::GradeSummaryOverrideRow>> = HashMap::new();
    for ov in &overrides {
        ov_by_asg.entry(ov.assignment_id).or_default().push(ov);
    }

    // Filter assignments visible to student & apply overridden `due_at`
    let mut effective_asgs: Vec<EffectiveAssignment<'_>> = Vec::with_capacity(raw_assignments.len());
    for a in &raw_assignments {
        if a.assignment_group_id.is_some_and(|gid| !group_map.contains_key(&gid)) {
            continue;
        }
        let ovs = ov_by_asg.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);
        let matching: Vec<_> = ovs.iter().copied().filter(|o| o.student_match).collect();
        if a.only_visible_to_overrides && matching.is_empty() {
            continue;
        }
        // Apply overridden due_at (latest matching overridden due_at, or nil if any matching
        // override explicitly overrides due_at to None; else base due_at)
        let due_at = if matching.is_empty() {
            a.due_at
        } else {
            let overridden_dues: Vec<Option<NaiveDateTime>> = matching
                .iter()
                .filter(|o| o.due_at_overridden)
                .map(|o| o.due_at)
                .collect();
            if overridden_dues.is_empty() {
                a.due_at
            } else if overridden_dues.iter().any(|d| d.is_none()) {
                None
            } else {
                overridden_dues.into_iter().flatten().max()
            }
        };
        effective_asgs.push(EffectiveAssignment { row: a, due_at });
    }

    // Filter by grading period when `GradingPeriodGradeSummaryPresenter` is active
    if let Some(gid) = active_gp_id {
        if gp_rows.iter().any(|p| p.id == gid) {
            let allowed_aids: HashSet<i64> = db::grade_summary_student_period_assignment_ids(
                pool,
                course.id,
                student.user_id,
                gid,
                elevated,
            )
            .await?
            .into_iter()
            .collect();
            effective_asgs.retain(|ea| allowed_aids.contains(&ea.row.id));
        } else {
            effective_asgs.clear();
        }
    }

    // Sort assignments by `assignment_order`
    match assignment_order.as_str() {
        "title" => {
            effective_asgs.sort_by(|a, b| {
                a.row
                    .title
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .cmp(&b.row.title.as_deref().unwrap_or("").to_ascii_lowercase())
                    .then_with(|| a.row.id.cmp(&b.row.id))
            });
        }
        "assignment_group" => {
            effective_asgs.sort_by(|a, b| {
                let gp_a = a
                    .row
                    .assignment_group_id
                    .and_then(|gid| group_map.get(&gid))
                    .and_then(|g| g.position)
                    .unwrap_or(i32::MAX);
                let gp_b = b
                    .row
                    .assignment_group_id
                    .and_then(|gid| group_map.get(&gid))
                    .and_then(|g| g.position)
                    .unwrap_or(i32::MAX);
                gp_a.cmp(&gp_b)
                    .then_with(|| a.row.position.unwrap_or(i32::MAX).cmp(&b.row.position.unwrap_or(i32::MAX)))
                    .then_with(|| a.row.id.cmp(&b.row.id))
            });
        }
        "module" => {
            let eff_ids: Vec<i64> = effective_asgs.iter().map(|a| a.row.id).collect();
            let mod_rows = db::grade_summary_module_positions(pool, course.id, &eff_ids).await?;
            let mut mod_pos: HashMap<i64, (i32, i32)> = HashMap::new();
            for (aid, cm_pos, ct_pos) in mod_rows {
                mod_pos.entry(aid).or_insert((cm_pos, ct_pos));
            }
            effective_asgs.sort_by(|a, b| match (mod_pos.get(&a.row.id), mod_pos.get(&b.row.id)) {
                (Some(pa), Some(pb)) => pa.cmp(pb).then_with(|| a.row.id.cmp(&b.row.id)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a
                    .row
                    .title
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .cmp(&b.row.title.as_deref().unwrap_or("").to_ascii_lowercase())
                    .then_with(|| a.row.id.cmp(&b.row.id)),
            });
        }
        _ => {
            // `due_at` default: nulls last, then title
            effective_asgs.sort_by(|a, b| {
                let da = a.due_at.map(|d| (0u8, d));
                let db_ = b.due_at.map(|d| (0u8, d));
                match (da, db_) {
                    (Some((_, x)), Some((_, y))) => x.cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
                .then_with(|| {
                    a.row
                        .title
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .cmp(&b.row.title.as_deref().unwrap_or("").to_ascii_lowercase())
                })
                .then_with(|| a.row.id.cmp(&b.row.id))
            });
        }
    }

    // Submissions & related rows
    let submissions = db::grade_summary_submissions(pool, course.id, student.user_id).await?;
    let sub_ids: Vec<i64> = submissions.iter().map(|s| s.id).collect();
    let orig_reports_raw =
        canvas_db::speedgrader_rows::originality_reports_for_submissions(pool, &sub_ids).await?;
    let mut orig_reports_by_sub: HashMap<i64, Vec<canvas_db::speedgrader_rows::SgOriginalityRow>> =
        HashMap::new();
    for r in orig_reports_raw {
        if r.workflow_state != "deleted" {
            orig_reports_by_sub.entry(r.submission_id).or_default().push(r);
        }
    }
    let rubric_assocs = db::grade_summary_rubric_associations(pool, &raw_aids).await?;
    let rubric_assessments_raw = db::grade_summary_rubric_assessments(pool, &sub_ids).await?;
    let comments = db::grade_summary_comments(pool, &sub_ids, me).await?;
    let raw_asg_by_id: HashMap<i64, &GradeSummaryAssignmentRow> =
        raw_assignments.iter().map(|a| (a.id, a)).collect();
    let sub_by_id: HashMap<i64, &GradeSummarySubmissionRow> =
        submissions.iter().map(|s| (s.id, s)).collect();
    let mut maybe_anon_author_ids: Vec<i64> = Vec::new();
    let mut comment_att_ids: Vec<i64> = Vec::new();
    for c in &comments {
        if let Some(raw_ids) = c.attachment_ids.as_deref() {
            for part in raw_ids.split(',') {
                if let Ok(id) = part.trim().parse::<i64>() {
                    comment_att_ids.push(id);
                }
            }
        }
        if c.author_maybe_anonymous && c.author_id != Some(me) {
            if let Some(aid) = c.author_id {
                maybe_anon_author_ids.push(aid);
            }
        }
    }
    let comment_att_names: HashMap<i64, String> = if comment_att_ids.is_empty() {
        HashMap::new()
    } else {
        db::grade_summary_attachments_by_ids(pool, &comment_att_ids)
            .await?
            .into_iter()
            .map(|(id, name)| (id, name.unwrap_or_default()))
            .collect()
    };
    let mut anonymize_students_ids: HashSet<i64> = HashSet::new();
    for a in &raw_assignments {
        if a.anonymous_grading.unwrap_or(false) {
            let anon = if a.moderated_grading.unwrap_or(false) {
                a.grades_published_at.is_none()
            } else {
                canvas_db::speedgrader_rows::unposted_anonymous_submissions_exists(pool, a.id, course.id).await?
            };
            if anon {
                anonymize_students_ids.insert(a.id);
            }
        }
    }
    let author_view_all_grades = users_granted_any(
        pool,
        &fenv,
        &shell,
        &course,
        &maybe_anon_author_ids,
        &["view_all_grades"],
        now,
    )
    .await?;
    let viewer_view_all_grades = ctx.can("view_all_grades");
    let mut comment_author_display: HashMap<i64, String> = HashMap::with_capacity(comments.len());
    for c in &comments {
        // `SubmissionComment#can_read_author?(user, session)`
        let can_read = if c.author_id == Some(me) {
            true
        } else {
            let sub = sub_by_id.get(&c.submission_id).copied();
            let asg = sub.and_then(|s| raw_asg_by_id.get(&s.assignment_id).copied());
            let anon_pr = asg.and_then(|a| a.anonymous_peer_reviews).unwrap_or(false);
            if c.author_id == Some(student.user_id)
                && asg.is_some_and(|a| anonymize_students_ids.contains(&a.id))
            {
                false
            } else {
                (!c.anonymous && !anon_pr)
                    || viewer_view_all_grades
                    || c.author_id.is_some_and(|aid| author_view_all_grades.contains(&aid))
            }
        };
        let label = if can_read {
            comment_author_name(c)
        } else {
            "Anonymous User".to_string()
        };
        comment_author_display.insert(c.id, label);
    }
    let mut comments_by_sub: HashMap<i64, Vec<&GradeSummaryCommentRow>> = HashMap::new();
    for c in &comments {
        comments_by_sub.entry(c.submission_id).or_default().push(c);
    }

    let stats_rows = db::grade_summary_stats(pool, &raw_aids).await?;
    // an old row without a median: Rails refreshes the statistics (inline,
    // as `delay_if_production` does outside production) and renders the
    // rows it already read
    if stats_rows.iter().any(|st| st.median.is_none()) {
        canvas_db::score_statistics::update(pool, course.id, now).await?;
    }
    // Rails `Assignment#can_view_score_statistics?`
    let stats_visible_to_all = ctx.can("read_as_admin");
    let hide_distribution_graphs = course_settings.truthy("hide_distribution_graphs");
    let stats_map: HashMap<i64, &GradeSummaryStatRow> = stats_rows
        .iter()
        .filter(|st| stats_visible_to_all || (st.count >= 5 && !hide_distribution_graphs))
        .map(|st| (st.assignment_id, st))
        .collect();
    let unread_items_raw = if student_is_user {
        db::grade_summary_unread_items(pool, &sub_ids, me).await?
    } else {
        vec![]
    };
    let cp_rows = if (student_is_user || user_is_observer) && !sub_ids.is_empty() {
        canvas_db::graphql_reads::submission_participations(pool, &sub_ids, me).await?
    } else {
        vec![]
    };
    let mut cp_states_by_sub: HashMap<i64, Vec<String>> = HashMap::new();
    for (sid, _, st) in cp_rows {
        cp_states_by_sub.entry(sid).or_default().push(st);
    }
    let mut unread_by_sub: HashMap<i64, HashSet<String>> = HashMap::new();
    for (sid, item) in unread_items_raw {
        if let Some(it) = item {
            unread_by_sub.entry(sid).or_default().insert(it);
        }
    }

    let sub_by_asg: HashMap<i64, &GradeSummarySubmissionRow> =
        submissions.iter().map(|s| (s.assignment_id, s)).collect();
    let course_post_manually = db::course_post_manually(pool, course.id).await?;
    let parent_ids: Vec<i64> =
        effective_asgs.iter().filter(|ea| ea.row.has_sub_assignments).map(|ea| ea.row.id).collect();
    let sub_rows = if parent_ids.is_empty() {
        Vec::new()
    } else {
        db::grade_summary_sub_assignments(pool, &parent_ids).await?
    };
    let checkpoints = Checkpoints {
        enabled: !parent_ids.is_empty()
            && flag_on(&fenv, ContextRef::Account(course.account_id), "discussion_checkpoints").await?,
        subs: sub_rows,
    };

    let eff_by_id: HashMap<i64, &EffectiveAssignment<'_>> =
        effective_asgs.iter().map(|ea| (ea.row.id, ea)).collect();

    // Visible rubric assessments per assignment (`Submission#visible_rubric_assessments_for`)
    let mut assoc_by_asg: HashMap<i64, &GradeSummaryRubricAssociationRow> = HashMap::new();
    for ra in &rubric_assocs {
        if let Some(aid) = ra.association_id {
            assoc_by_asg.entry(aid).or_insert(ra);
        }
    }
    let mut raw_ass_by_sub: HashMap<i64, Vec<&GradeSummaryRubricAssessmentRow>> = HashMap::new();
    for ra in &rubric_assessments_raw {
        if let Some(sid_ref) = ra.artifact_id {
            raw_ass_by_sub.entry(sid_ref).or_default().push(ra);
        }
    }
    let can_read_grade_all = ctx.can("manage_grades") || ctx.can("view_all_grades");
    let can_manage_rubrics = ctx.can("manage_rubrics");
    let can_view_all_grades = ctx.can("view_all_grades");
    let can_grade_course = ctx.can("manage_grades");

    let mut visible_rubrics_by_asg: HashMap<i64, Vec<VisibleRubricAssessment>> = HashMap::new();
    let mut flat_visible_assessments: Vec<(VisibleRubricAssessment, &GradeSummaryRubricAssociationRow)> =
        Vec::new();
    let mut needed_rubric_ids: Vec<i64> = Vec::new();
    let mut seen_rubric_ids: HashSet<i64> = HashSet::new();

    for ea in &effective_asgs {
        let a = ea.row;
        let (Some(sub), Some(assoc)) = (sub_by_asg.get(&a.id).copied(), assoc_by_asg.get(&a.id).copied()) else {
            continue;
        };
        let raw_list = raw_ass_by_sub.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
        if raw_list.is_empty() {
            continue;
        }
        let sub_posted = sub.posted_at.is_some();
        let can_read_grade = can_read_grade_all
            || (student_is_user
                && !submission_hide_grade_from_student(Some(sub), a, course_post_manually));
        let moderated_published =
            a.moderated_grading.unwrap_or(false) && a.grades_published_at.is_some();

        let mut vis: Vec<VisibleRubricAssessment> = Vec::new();
        if !sub_posted && !can_read_grade {
            if sub.posted_comments_at.is_some() {
                for ra in raw_list {
                    vis.push(make_visible_rubric_assessment(
                        ra,
                        a,
                        assoc,
                        me,
                        can_view_all_grades,
                        false,
                        true,
                    ));
                }
            } else {
                for ra in raw_list {
                    if ra.assessor_id == me {
                        vis.push(make_visible_rubric_assessment(
                            ra,
                            a,
                            assoc,
                            me,
                            can_view_all_grades,
                            false,
                            false,
                        ));
                    }
                }
            }
        } else if moderated_published {
            if let Some(ra) = raw_list.iter().find(|ra| {
                ra.assessment_type.as_deref() == Some("grading")
                    && ra.rubric_association_id == assoc.id
            }) {
                vis.push(make_visible_rubric_assessment(
                    ra,
                    a,
                    assoc,
                    me,
                    can_view_all_grades,
                    false,
                    false,
                ));
            }
        } else {
            let hide_peer_reviewer = a.anonymous_peer_reviews.unwrap_or(false) && !can_grade_course;
            for ra in raw_list {
                if ra.rubric_association_id != assoc.id {
                    continue;
                }
                let can_read = ra.assessor_id == me
                    || ra.user_id == me
                    || user_is_observer
                    || can_manage_rubrics
                    || can_view_all_grades;
                if !can_read {
                    continue;
                }
                let hide_assessor = hide_peer_reviewer
                    && ra.assessment_type.as_deref() == Some("peer_review")
                    && ra.assessor_id != me;
                vis.push(make_visible_rubric_assessment(
                    ra,
                    a,
                    assoc,
                    me,
                    can_view_all_grades,
                    hide_assessor,
                    false,
                ));
            }
            vis.sort_by(|x, y| {
                let xg = x.row.assessment_type.as_deref() != Some("grading");
                let yg = y.row.assessment_type.as_deref() != Some("grading");
                xg.cmp(&yg)
                    .then_with(|| x.assessor_name.to_lowercase().cmp(&y.assessor_name.to_lowercase()))
            });
        }

        if !vis.is_empty() {
            for item in &vis {
                if seen_rubric_ids.insert(item.row.rubric_id) {
                    needed_rubric_ids.push(item.row.rubric_id);
                }
                flat_visible_assessments.push((item.clone(), assoc));
            }
            visible_rubrics_by_asg.insert(a.id, vis);
        }
    }

    let rubrics_rows = db::grade_summary_rubrics(pool, &needed_rubric_ids).await?;
    let rubric_map: HashMap<i64, &GradeSummaryRubricRow> =
        rubrics_rows.iter().map(|r| (r.id, r)).collect();

    let mut legacy_rubric_html_by_asg: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    if !non_scoring_rubrics && !flat_visible_assessments.is_empty() {
        let find_png = page::assets::get()
            .ok()
            .and_then(|a| a.url_for_tag(&req.scheme, "images/find.png"))
            .unwrap_or_else(|| "/images/find.png".to_string());
        let rubric_comment_png = page::assets::get()
            .ok()
            .and_then(|a| a.url_for_tag(&req.scheme, "images/rubric_comment.png"))
            .unwrap_or_else(|| "/images/rubric_comment.png".to_string());
        for (vis, assoc) in &flat_visible_assessments {
            let Some(aid) = assoc.association_id else {
                continue;
            };
            let Some(r) = rubric_map.get(&vis.row.rubric_id) else {
                continue;
            };
            let sg_assoc = canvas_db::speedgrader_rows::SgRubricAssociation {
                id: assoc.id,
                rubric_id: assoc.rubric_id.unwrap_or(r.id),
                association_id: aid,
                association_type: "Assignment".to_string(),
                use_for_grading: assoc.use_for_grading,
                created_at: None,
                updated_at: None,
                title: None,
                summary_data: None,
                purpose: Some("grading".to_string()),
                url: None,
                context_id: course.id,
                context_type: "Course".to_string(),
                hide_score_total: r.hide_score_total,
                bookmarked: None,
                context_code: Some(format!("course_{}", course.id)),
                hide_points: assoc.hide_points,
                hide_outcome_results: None,
                root_account_id: Some(course.root_account_id),
                workflow_state: "active".to_string(),
            };
            let sg_rubric = canvas_db::speedgrader_rows::SgRubric {
                id: r.id,
                user_id: None,
                rubric_id: None,
                context_id: r.context_id,
                context_type: r.context_type.clone(),
                data: r.data.clone(),
                points_possible: r.points_possible,
                title: r.title.clone(),
                description: None,
                created_at: None,
                updated_at: None,
                reusable: r.reusable,
                public: r.public,
                read_only: r.read_only,
                association_count: None,
                free_form_criterion_comments: r.free_form_criterion_comments,
                context_code: None,
                hide_score_total: r.hide_score_total,
                workflow_state: "active".to_string(),
                root_account_id: Some(course.root_account_id),
                hide_points: assoc.hide_points,
                rating_order: r.rating_order.clone(),
                button_display: r.button_display.clone(),
            };
            let assessments_count =
                canvas_db::speedgrader_rows::rubric_assessment_count_for_association(pool, assoc.id)
                    .await
                    .unwrap_or(0);
            let show_grading_checkbox = raw_asg_by_id
                .get(&aid)
                .map(|a| !matches!(a.submission_types.as_deref(), Some("online_quiz") | Some("not_graded")))
                .unwrap_or(true);
            let hide_points = assoc.hide_points.unwrap_or(false);
            let rendered = crate::routes::speedgrader::page::render_rubric_full_for_show(
                course.id,
                &sg_assoc,
                &sg_rubric,
                &shell.base_url,
                &find_png,
                &rubric_comment_png,
                false,
                ctx.can("manage_rubrics"),
                false,
                range_rating_enabled,
                show_grading_checkbox,
                assessments_count,
                false,
                hide_points,
            )?;
            let assessor_label = if vis.can_read_assessor {
                format!("Assessment by {}", html_escape(&vis.assessor_name))
            } else {
                "Anonymous User".to_string()
            };
            legacy_rubric_html_by_asg
                .entry(aid)
                .or_default()
                .push((assessor_label, rendered));
        }
    }

    let mut rubric_assessments_env = Vec::with_capacity(flat_visible_assessments.len());
    for (vis, assoc) in &flat_visible_assessments {
        rubric_assessments_env.push(serialize_grade_summary_rubric_assessment(
            vis, assoc, rqd,
        )?);
    }
    let mut rubrics_env = Vec::with_capacity(needed_rubric_ids.len());
    for rid in &needed_rubric_ids {
        if let Some(r) = rubric_map.get(rid) {
            rubrics_env.push(serialize_grade_summary_rubric(r)?);
        }
    }

    // Build `submissions` JSON for ENV
    let mut submissions_json = Vec::with_capacity(submissions.len());
    for sub in &submissions {
        let mut sj = Map::new();
        sj.insert("assignment_id".into(), json!(sub.assignment_id));
        let can_read_grade = match eff_by_id.get(&sub.assignment_id) {
            Some(ea) => !submission_hide_grade_from_student(Some(sub), ea.row, course_post_manually),
            None => match checkpoints.subs.iter().find(|sa| sa.row.id == sub.assignment_id) {
                Some(sa) => !submission_hide_grade_from_student(Some(sub), &sa.row, course_post_manually),
                // an assignment the student can't see: `hide_grade_from_student?` on its own policy
                None => !hide_grade(sub, sub.assignment_post_manually.unwrap_or(course_post_manually)),
            },
        };
        if can_read_grade {
            sj.insert("excused".into(), json!(sub.excused.unwrap_or(false)));
            sj.insert("score".into(), json!(sub.score));
            sj.insert("workflow_state".into(), json!(sub.workflow_state));
            sj.insert("submission_type".into(), json!(sub.submission_type));
            sj.insert("auto_grade_result_present".into(), json!(false));
            if custom_statuses_enabled {
                sj.insert("custom_grade_status_id".into(), json!(sub.custom_grade_status_id));
            }
        }
        let t = |dt: NaiveDateTime| crate::api::json::time(dt.and_utc());
        let sub_is_read = match cp_states_by_sub.get(&sub.id) {
            Some(states) if !states.is_empty() => !states.iter().any(|s| s == "unread"),
            _ => {
                if sub.posted_at.is_none() {
                    true
                } else if sub.grade.is_some() || sub.score.is_some() {
                    false
                } else {
                    !comments_by_sub
                        .get(&sub.id)
                        .is_some_and(|list| list.iter().any(|c| c.author_id != Some(sub.user_id)))
                }
            }
        };
        let sub_comments: Vec<Value> = comments_by_sub
            .get(&sub.id)
            .map(|list| {
                list.iter()
                    .map(|c| {
                        let is_read = sub_is_read
                            || c.viewed_by_me
                            || (!student_is_user && !user_is_observer);
                        let author_name = comment_author_display
                            .get(&c.id)
                            .cloned()
                            .unwrap_or_else(|| comment_author_name(c));
                        json!({
                            "id": c.id,
                            "attachments": [],
                            "attempt": c.attempt,
                            "author_name": author_name,
                            "created_at": t(c.created_at),
                            "edited_at": c.edited_at.map(t),
                            "updated_at": t(c.updated_at),
                            "comment": c.comment,
                            "display_updated_at": format_datetime_string(c.updated_at, now, false),
                            "is_read": is_read,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        sj.insert("submission_comments".into(), Value::Array(sub_comments));
        sj.insert(
            "assignment_url".into(),
            json!(format!("/courses/{}/assignments/{}", course.id, sub.assignment_id)),
        );
        submissions_json.push(Value::Object(sj));
    }

    // `@presenter.groups`: when filtering to a single grading period,
    // `GradingPeriodGradeSummaryPresenter#groups` returns only the unique groups
    // of the filtered `assignments`, in their order of appearance.
    let visible_groups: Vec<GradeSummaryGroupRow> = if active_gp_id.is_some() {
        let mut seen_gids = HashSet::new();
        let mut vg = Vec::new();
        for ea in &effective_asgs {
            if let Some(gid) = ea.row.assignment_group_id {
                if seen_gids.insert(gid) {
                    if let Some(&g) = group_map.get(&gid) {
                        vg.push(g.clone());
                    }
                }
            }
        }
        vg
    } else {
        groups.clone()
    };

    // Build `assignment_groups` JSON for ENV (`light_weight_ags_json`)
    let mut asgs_by_group: HashMap<i64, Vec<Value>> = HashMap::new();
    for ea in &effective_asgs {
        if let Some(gid) = ea.row.assignment_group_id {
            asgs_by_group.entry(gid).or_default().push(json!({
                "id": ea.row.id,
                "submission_types": submission_types_vec(ea.row.submission_types.as_deref()),
                "points_possible": ea.row.points_possible,
                "due_at": ea.due_at.map(|d| crate::api::json::time(d.and_utc())),
                "omit_from_final_grade": ea.row.omit_from_final_grade.unwrap_or(false),
                "muted": ea.row.muted.unwrap_or(false),
            }));
        }
    }
    let ags_json: Vec<Value> = visible_groups
        .iter()
        .map(|g| {
            json!({
                "id": g.id,
                "rules": Value::Object(parse_rules_hash(g.rules.as_deref())),
                "group_weight": g.group_weight.unwrap_or(0.0),
                "assignments": asgs_by_group.remove(&g.id).unwrap_or_default(),
            })
        })
        .collect();

    let hide_final_grades = course_settings.truthy("hide_final_grade");
    let exclude_total = hide_final_grades
        || (has_gp
            && view_all_gp
            && gp_group
                .as_ref()
                .is_some_and(|g| !g.display_totals_for_all_grading_periods));

    // `sort_options`: Rails computes `assignments.uniq(&:assignment_group_id).length > 1`
    // AFTER `aggregate_assignments` appends group/period totals
    // and the course total (`assignment_group_id = nil` when `!exclude_total`).
    let mut sort_opts: Vec<(&str, &str)> = vec![("Due Date", "due_at"), ("Name", "title")];
    let mut distinct_groups: HashSet<Option<i64>> = effective_asgs
        .iter()
        .map(|ea| ea.row.assignment_group_id)
        .collect();
    if aggregate_by_gp {
        for p in &gp_rows {
            distinct_groups.insert(Some(p.id));
        }
    } else {
        for g in &visible_groups {
            distinct_groups.insert(Some(g.id));
        }
    }
    if !exclude_total {
        distinct_groups.insert(None);
    }
    if distinct_groups.len() > 1 && db::grade_summary_has_any_active_assignments(pool, course.id).await? {
        sort_opts.push(("Assignment Group", "assignment_group"));
    }
    if db::course_has_modules(pool, course.id).await? {
        sort_opts.push(("Module", "module"));
    }
    sort_opts.sort_by(|a, b| a.0.cmp(b.0));
    let sort_options_json: Vec<Value> = sort_opts.iter().map(|(l, v)| json!([l, v])).collect();

    // `courses_with_grades`
    let courses_list = if student_is_user {
        db::grade_summary_student_courses(pool, student.user_id).await?
    } else if user_is_observer {
        db::grade_summary_observed_courses(pool, me, student.user_id).await?
    } else {
        vec![]
    };
    let courses_with_grades_json: Vec<Value> = if courses_list.is_empty() {
        let nick = course_nicknames.get(&course.id).cloned().or_else(|| course.name.clone());
        vec![json!({
            "id": course.id,
            "nickname": nick,
            "url": format!("/courses/{}/grades", course.id),
            "grading_period_set_id": gp_group.as_ref().map(|g| g.id.to_string()),
        })]
    } else {
        courses_list
            .iter()
            .map(|c| {
                let nick = course_nicknames.get(&c.id).cloned().or_else(|| c.name.clone());
                json!({
                    "id": c.id,
                    "nickname": nick,
                    "url": format!("/courses/{}/grades", c.id),
                    "grading_period_set_id": c.grading_period_group_id.map(|id| id.to_string()),
                })
            })
            .collect()
    };

    // Custom grade statuses, outcome proficiency, course active grading scheme
    let custom_statuses_json: Vec<Value> = db::custom_grade_statuses(pool, course.root_account_id)
        .await?
        .iter()
        .map(custom_grade_status_as_json)
        .collect();
    let outcome_prof =
        resolve_outcome_proficiency_json(pool, &fenv, &course, &account_chain_ids, now).await?;

    let (grading_standard_enabled, active_std_row) =
        resolve_course_grading_standard_row(pool, &course, &account_chain_ids, now).await?;
    let course_active_grading_scheme: Value = match course.grading_standard_id {
        None => {
            if rqd {
                default_scheme_base_json(&course, ctx.can("manage_grading_schemes"))
            } else {
                Value::Null
            }
        }
        Some(0) => default_scheme_base_json(&course, ctx.can("manage_grading_schemes")),
        Some(_) => match &active_std_row {
            Some(s) => standard_base_scheme_json(pool, s, &course, ctx.can("manage_grading_schemes")).await?,
            None => default_scheme_base_json(&course, ctx.can("manage_grading_schemes")),
        },
    };

    let show_total_as_points = course_settings.truthy("show_total_grade_as_points")
        && course.group_weighting_scheme.as_deref() != Some("percent")
        && !gp_group.as_ref().is_some_and(|g| g.weighted.unwrap_or(false));
    let default_tab = if default_lmgb
        && student_og_enabled
        && course_settings.truthy("default_student_gradebook_view")
    {
        json!("outcomes")
    } else {
        Value::Null
    };

    // `can_clear_badge_counts`: `Account.site_admin.grants_right?(@current_user, :manage_students)`
    // `site_admin_update`: `Account.site_admin.grants_right?(@current_user, :update)`
    let (can_clear_badge, site_admin_update) = {
        use canvas_policy::load::{Scope, load};
        let sa_facts = load(
            pool,
            &Scope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(shell.site_admin)],
                courses: vec![],
            },
        )
        .await?;
        let mut pf = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
        if let Some(sa) = sa_facts.accounts.get(&AccountId(shell.site_admin)) {
            let manage = pf
                .settle(&fenv, |f| Policy::new(&sa_facts, f, now).grants(sa, Some(UserId(me)), "manage_students"))
                .await
                .map_err(crate::api::raised::db_err)?;
            let upd = pf
                .settle(&fenv, |f| Policy::new(&sa_facts, f, now).grants(sa, Some(UserId(me)), "update"))
                .await
                .map_err(crate::api::raised::db_err)?;
            (manage, upd)
        } else {
            (false, false)
        }
    };

    // Grading period ENV JSON (`grading_periods`, `grading_period_set`, `grading_period`, `effective_due_dates`)
    let (grading_periods_env, gp_set_env, grading_period_env, effective_due_dates_env) = if has_gp {
        let (gps, gp_set) = build_grading_periods_json(
            pool,
            &fenv,
            &shell,
            &ctx,
            gp_group.as_ref(),
            &gp_rows,
            now,
        )
        .await?;
        // In `grade_summary`, `GradingPeriod#as_json_with_user_permissions` produces integer `id`
        // (and Rails finds `grading_period` by `period[:id] == gp_id`).
        let gps_int_id: Vec<Value> = gps
            .into_iter()
            .map(|mut v| {
                if let Some(obj) = v.as_object_mut() {
                    if let Some(id_num) = obj.get("id").and_then(Value::as_str).and_then(|s| s.parse::<i64>().ok()) {
                        obj.insert("id".into(), json!(id_num));
                    }
                }
                v
            })
            .collect();
        let gp_set_val = match gp_set {
            Some(mut set_v) => {
                if let Some(obj) = set_v.as_object_mut() {
                    obj.insert("grading_periods".into(), Value::Array(gps_int_id.clone()));
                }
                set_v
            }
            None => Value::Null,
        };
        let selected_gp = active_gp_id
            .and_then(|gid| {
                gps_int_id
                    .iter()
                    .find(|p| p.get("id").and_then(Value::as_i64) == Some(gid))
                    .cloned()
            })
            .unwrap_or(Value::Null);
        let eff_rows = db::grade_summary_effective_due_dates(pool, course.id, student.user_id).await?;
        let mut eff_map = Map::new();
        let uid_key = student.user_id.to_string();
        for (aid, cached_due, gp_id) in eff_rows {
            let mut inner = Map::new();
            inner.insert(
                uid_key.clone(),
                json!({
                    "due_at": cached_due.map(|d| crate::api::json::time(d.and_utc())),
                    "grading_period_id": gp_id,
                }),
            );
            eff_map.insert(aid.to_string(), Value::Object(inner));
        }
        (
            Value::Array(gps_int_id),
            gp_set_val,
            selected_gp,
            Value::Object(eff_map),
        )
    } else {
        (Value::Null, Value::Null, Value::Null, Value::Null)
    };

    let mut env = Map::new();
    env.insert("course_id".into(), json!(course.id));
    env.insert("restrict_quantitative_data".into(), json!(rqd));
    env.insert("student_grade_summary_upgrade".into(), json!(summary_upgrade));
    env.insert("can_clear_badge_counts".into(), json!(can_clear_badge));
    env.insert("custom_grade_statuses".into(), json!(custom_statuses_json));
    env.insert("submissions".into(), Value::Array(submissions_json));
    env.insert("assignment_groups".into(), Value::Array(ags_json));
    env.insert("assignment_sort_options".into(), Value::Array(sort_options_json));
    env.insert("group_weighting_scheme".into(), json!(course.group_weighting_scheme));
    env.insert("show_total_grade_as_points".into(), json!(show_total_as_points));
    env.insert(
        "grade_calc_ignore_unposted_anonymous_enabled".into(),
        json!(ignore_unposted_anon),
    );
    env.insert("current_grading_period_id".into(), json!(current_gp_id));
    env.insert("current_assignment_sort_order".into(), json!(assignment_order));
    env.insert("grading_period_set".into(), gp_set_env);
    env.insert("grading_period".into(), grading_period_env);
    env.insert("grading_periods".into(), grading_periods_env);
    env.insert("hide_final_grades".into(), json!(hide_final_grades));
    env.insert("courses_with_grades".into(), Value::Array(courses_with_grades_json));
    env.insert("effective_due_dates".into(), effective_due_dates_env);
    env.insert("exclude_total".into(), json!(exclude_total));
    env.insert("gradebook_non_scoring_rubrics_enabled".into(), json!(non_scoring_rubrics));
    env.insert("rubric_assessments".into(), Value::Array(rubric_assessments_env));
    env.insert("rubrics".into(), Value::Array(rubrics_env));
    env.insert(
        "save_assignment_order_url".into(),
        json!(format!("{}/courses/{}/save_assignment_order", shell.base_url, course.id)),
    );
    env.insert("student_outcome_gradebook_enabled".into(), json!(student_og_enabled));
    env.insert("default_student_grade_summary_tab".into(), default_tab);
    env.insert("student_id".into(), json!(student.user_id));
    let students_env: Vec<Value> = if multiple_observed {
        let all_eids: Vec<i64> = observed_by_user
            .iter()
            .flat_map(|(_, eids)| eids.iter().copied())
            .collect();
        let all_uids: Vec<i64> = observed_by_user.iter().map(|(r, _)| r.user_id).collect();
        let perms = read_grades_permissions(
            pool,
            &fenv,
            &shell,
            &course,
            &all_eids,
            &all_uids,
            now,
        )
        .await?;
        let linkable_uids: Vec<i64> = observed_by_user
            .iter()
            .filter(|(_, eids)| eids.iter().all(|eid| perms.get(eid).copied().unwrap_or(false)))
            .map(|(r, _)| r.user_id)
            .collect();
        let user_rows = db::find_grade_summary_users_json_rows(pool, &linkable_uids).await?;
        let user_map: HashMap<i64, db::GradeSummaryUserJsonRow> =
            user_rows.into_iter().map(|u| (u.id, u)).collect();
        linkable_uids
            .iter()
            .filter_map(|uid| user_map.get(uid).map(user_as_json))
            .collect()
    } else {
        let student_user_json = match db::find_grade_summary_user_json_row(pool, student.user_id).await? {
            Some(u) => user_as_json(&u),
            None => json!({
                "id": student.user_id,
                "name": student.user_name,
                "sortable_name": student.sortable_name,
                "short_name": student.short_name.as_deref().or(student.user_name.as_deref()),
            }),
        };
        vec![student_user_json]
    };
    env.insert("students".into(), Value::Array(students_env));
    env.insert("outcome_proficiency".into(), outcome_prof);
    env.insert("outcome_service_results_to_canvas".into(), json!(os_results));
    env.insert("course_active_grading_scheme".into(), course_active_grading_scheme);
    if allow_fgo {
        let score_opt = if let Some(gid) = active_gp_id {
            db::grade_summary_enrollment_period_score(pool, student.enrollment_id, gid).await?
        } else {
            db::grade_summary_enrollment_score(pool, student.enrollment_id).await?
        };
        if let Some((ov_score, custom_status)) = score_opt {
            if let Some(sc) = ov_score {
                env.insert("effective_final_score".into(), json!(sc));
            }
            if let Some(csid) = custom_status {
                if custom_statuses_enabled {
                    env.insert("final_override_custom_grade_status_id".into(), json!(csid));
                }
            }
        }
    }
    env.insert("assignments_2_student_enabled".into(), json!(a2_student));

    // Render HTML body + right_side
    let no_calculations = if aggregate_by_gp {
        gp_rows.is_empty() && exclude_total
    } else {
        visible_groups.is_empty() && exclude_total
    };
    let editable = student_is_user && !no_calculations;
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let use_responsive = shell.flag(Owner::Root, "responsive_student_grades_page");
    let student_name = student.user_name.as_deref().unwrap_or("");
    let course_name = course.name.as_deref().unwrap_or("");
    let is_weighted = course.group_weighting_scheme.as_deref() == Some("percent");
    let total_weight: f64 = if is_weighted {
        visible_groups.iter().map(|g| g.group_weight.unwrap_or(0.0)).sum()
    } else {
        0.0
    };

    let l = shell.locale.as_str();
    let right_side = render_right_side(
        l,
        exclude_total,
        rqd,
        grading_standard_enabled,
        editable,
        no_calculations,
        is_weighted,
        &visible_groups,
        aggregate_by_gp,
        &gp_rows,
    );

    let mut any_hidden_published = false;
    for s in &submissions {
        let Some(a) = raw_asg_by_id.get(&s.assignment_id) else {
            continue;
        };
        let pm = submission_post_manually(a, course_post_manually);
        if pm {
            any_hidden_published = s.posted_at.is_none();
            break;
        }
        if s.workflow_state == "graded" && s.posted_at.is_none() {
            any_hidden_published = true;
            break;
        }
    }

    let (content, needs_progress_pill) = render_grade_summary_body(
        l,
        &checkpoints,
        &course,
        &student,
        &visible_groups,
        &group_map,
        &effective_asgs,
        &sub_by_asg,
        &comments_by_sub,
        &comment_author_display,
        &comment_att_names,
        &stats_map,
        &unread_by_sub,
        &visible_rubrics_by_asg,
        &rubric_map,
        &legacy_rubric_html_by_asg,
        non_scoring_rubrics,
        presenter_turnitin_enabled,
        new_gb_plagiarism_icon,
        elevated,
        &orig_reports_by_sub,
        &anonymize_students_ids,
        &shell.base_url,
        now,
        instui_nav,
        use_responsive,
        editable,
        rqd,
        summary_upgrade,
        exclude_total,
        is_weighted,
        total_weight,
        aggregate_by_gp,
        &gp_rows,
        student_og_enabled,
        custom_statuses_enabled,
        suppress_assignments,
        a2_student,
        student_is_user,
        user_is_observer,
        site_admin_update,
        ctx.can("manage_grades"),
        course_post_manually,
        any_hidden_published,
        enhanced_stats,
        stats_visible_to_all,
    );

    let mut js_bundles = vec!["grade_summary", "rubric_assessment"];
    if needs_progress_pill {
        js_bundles.push("progress_pill");
    }
    let grades_crumb = crate::i18n::t_inferred(l, "Grades", &[]);
    let mut crumbs = vec![Crumb::link(grades_crumb, format!("/courses/{}/grades", course.id))];
    if !instui_nav {
        crumbs.push(Crumb::link(
            student_name,
            format!("/courses/{}/grades/{}", course.id, student.user_id),
        ));
    }
    let page_title_prefix = crate::i18n::t(
        l,
        "gradebooks.grade_summary.page_title",
        "Grades for %{student}",
        &[("student", student_name)],
    );
    let page_title = crate::i18n::join_title(l, &[&page_title_prefix, course_name]);

    let mut page = ctx.page_k5_mode(&shell, Page {
        title: Some(page_title),
        js_bundles,
        css_bundles: vec!["grade_summary"],
        env,
        crumbs,
        active_tab: Some("grades".into()),
        context_in_env: true,
        content,
        right_side: Some(right_side),
        ..Default::default()
    });
    // Grades adds its styles before the html_render K5 callback.
    page.css_bundles.rotate_right(1);
    if let Some(res) = crate::page::missing_stream(&req, &shell, course_id) {
        return Ok(res);
    }
    let res = page::render(&req, &shell, page).await?;
    // `log_asset_access(["grades", @context], "grades", "other")`
    canvas_db::courses_rows::log_course_context_access(pool, me, course.id, course.root_account_id, "grades", "other", now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(res)
}

fn user_as_json(u: &db::GradeSummaryUserJsonRow) -> Value {
    let t = |dt: NaiveDateTime| crate::api::json::time(dt.and_utc());
    let prefs = u
        .preferences
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode(s).ok())
        .and_then(|y| crate::routes::gradebook::yaml_to_json(&y))
        .unwrap_or_else(|| json!({}));
    let stuck: Vec<&str> = u
        .stuck_sis_fields
        .as_deref()
        .map(|s| s.split(',').filter(|x| !x.is_empty()).collect())
        .unwrap_or_default();
    json!({
        "id": u.id,
        "name": u.name,
        "sortable_name": u.sortable_name,
        "workflow_state": u.workflow_state,
        // `time_zone_attribute`: an `ActiveSupport::TimeZone`, whose JSON is its TZInfo name
        "time_zone": u.time_zone.as_deref().and_then(crate::time_parse::tzinfo_name),
        "created_at": u.created_at.map(t),
        "updated_at": u.updated_at.map(t),
        "avatar_image_url": u.avatar_image_url,
        "avatar_image_source": u.avatar_image_source,
        "avatar_image_updated_at": u.avatar_image_updated_at.map(t),
        "school_name": u.school_name,
        "school_position": u.school_position,
        "short_name": u.short_name.as_deref().or(u.name.as_deref()),
        "deleted_at": u.deleted_at.map(t),
        "show_user_services": u.show_user_services,
        "reminder_time_for_due_dates": u.reminder_time_for_due_dates,
        "reminder_time_for_grading": u.reminder_time_for_grading,
        "storage_quota": u.storage_quota,
        "visible_inbox_types": u.visible_inbox_types,
        "subscribe_to_emails": u.subscribe_to_emails,
        "preferences": prefs,
        "avatar_state": u.avatar_state.as_deref().unwrap_or("none"),
        "locale": u.locale,
        "browser_locale": u.browser_locale,
        "unread_conversations_count": u.unread_conversations_count,
        "stuck_sis_fields": stuck,
        "public": u.public,
        "initial_enrollment_type": u.initial_enrollment_type,
        "crocodoc_id": u.crocodoc_id,
        "last_logged_out": u.last_logged_out.map(t),
        "lti_context_id": u.lti_context_id,
        "turnitin_id": u.turnitin_id,
        "lti_id": u.lti_id,
        "pronouns": u.pronouns,
        "root_account_ids": u.root_account_ids,
        "merged_into_user_id": u.merged_into_user_id,
        "instructure_identity_id": u.instructure_identity_id,
    })
}

fn default_scheme_base_json(course: &CourseRow, manage: bool) -> Value {
    let data: Vec<Value> = canvas_db::grading_config_rows::DEFAULT_GRADING_SCHEME
        .iter()
        .map(|(n, v)| json!({ "name": n, "value": v }))
        .collect();
    json!({
        "id": "",
        "title": "Default Canvas Grading Scheme",
        "scaling_factor": 1.0,
        "points_based": false,
        "context_type": "Course",
        "context_id": course.id,
        "workflow_state": Value::Null,
        "context_name": course.name.as_deref().unwrap_or(""),
        "permissions": { "manage": manage },
        "data": data,
    })
}

async fn standard_base_scheme_json(
    pool: &canvas_db::PgPool,
    s: &db::GradingStandardRow,
    course: &CourseRow,
    manage: bool,
) -> Result<Value, Fallback> {
    let parsed = match canvas_db::grading_config_rows::parse_standard_data(s.data.as_deref(), s.version) {
        Some(v) => v,
        None => {
            if let Some(raw) = s.data.as_deref().filter(|raw| !raw.trim().is_empty()) {
                let _ = crate::api::raised::yaml(raw)?;
            }
            vec![]
        }
    };
    let data: Vec<Value> = parsed
        .iter()
        .map(|(n, v)| json!({ "name": n, "value": v }))
        .collect();
    let ctx_name = if s.context_type == "Course" && s.context_id == course.id {
        course.name.clone().unwrap_or_default()
    } else {
        canvas_db::grading_config_rows::name_of(pool, &s.context_type, s.context_id)
            .await?
            .flatten()
            .unwrap_or_default()
    };
    Ok(json!({
        "id": s.id.to_string(),
        "title": s.title,
        "scaling_factor": s.scaling_factor,
        "points_based": s.points_based,
        "context_type": s.context_type,
        "context_id": s.context_id,
        "workflow_state": s.workflow_state,
        "context_name": ctx_name,
        "permissions": { "manage": manage },
        "data": data,
    }))
}

fn render_right_side(
    l: &str,
    exclude_total: bool,
    rqd: bool,
    grading_standard_enabled: bool,
    editable: bool,
    no_calculations: bool,
    is_weighted: bool,
    groups: &[GradeSummaryGroupRow],
    aggregate_by_gp: bool,
    gp_rows: &[GradingPeriodRow],
) -> String {
    let mut out = String::from("<div id=\"student-grades-right-content\" style=\"display: none;\">\n");
    if exclude_total {
        let disabled_msg = html_escape(&crate::i18n::t(
            l,
            "gradebooks.grade_summary.labels.final_grade_hidden",
            "Calculation of totals has been disabled",
            &[],
        ));
        out.push_str(&format!(
            "  <div id=\"student-grades-final\" class=\"student_assignment final_grade\" style=\"font-size: 1.2em;\">\n\
             {disabled_msg}\n\
             </div>\n"
        ));
    } else {
        let total_lbl = html_escape(&crate::i18n::before_label(
            l,
            &crate::i18n::t(l, "gradebooks.grade_summary.total", "Total", &[]),
        ));
        out.push_str(&format!("  <div class=\"student_assignment final_grade\">\n    {total_lbl}\n"));
        if !rqd {
            out.push_str("    <span class=\"grade\"></span>\n");
            if grading_standard_enabled {
                out.push_str("    (<span class=\"letter_grade\" id=\"final_letter_grade_text\">\u{2013}</span>)\n");
            }
        } else {
            out.push_str("    <span class=\"letter_grade\" id=\"final_letter_grade_text\">\u{2013}</span>\n");
        }
        out.push_str("  </div>\n");
    }
    if editable {
        let show_whatif = html_escape(&crate::i18n::t_inferred(l, "Show Saved \"What-If\" Scores", &[]));
        let note_official = html_escape(&crate::i18n::t_inferred(l, "*NOTE*: This is NOT your official score.", &[]));
        let revert_actual = html_escape(&crate::i18n::t_inferred(l, "Revert to Actual Score", &[]));
        out.push_str(&format!(
            "  <div id=\"student-grades-whatif\" class=\"show_guess_grades student-grades-revert-guess-button\">\n\
             <button type=\"button\" class=\"btn button-sidebar-wide show_guess_grades_link\"> <i class=\"icon-check-plus\"></i> {show_whatif}</button>\n\
             </div>\n\
             <div id=\"student-grades-revert\" class=\"revert_all_scores student-grades-revert-guess-button\">\n\
             {note_official}<br/>\n\
             <button href=\"#\" id=\"revert-all-to-actual-score\" class=\"btn revert_all_scores_link\"><i class=\"icon-reply-2\"></i> {revert_actual}</button>\n\
             </div>\n"
        ));
    }
    let show_all = html_escape(&crate::i18n::t_inferred(l, "Show All Details", &[]));
    out.push_str(&format!(
        "  <div id=\"student-grades-show-all\" class=\"show_all_details\">\n\
         <button type=\"button\" class=\"Button\" id=\"show_all_details_button\">{show_all}</button>\n\
         </div>\n\
         <div id=\"assignments-not-weighted\">\n"
    ));
    if aggregate_by_gp {
        let gp_weights_aria = html_escape(&crate::i18n::t_inferred(l, "Grading Period Weights", &[]));
        let gp_weighted_h2 = html_escape(&crate::i18n::t_inferred(l, "Grading periods are weighted", &[]));
        let gp_col = html_escape(&crate::i18n::t_inferred(l, "Grading Period", &[]));
        let wt_col = html_escape(&crate::i18n::t_inferred(l, "Weight", &[]));
        let no_gp = html_escape(&crate::i18n::t_inferred(l, "No Grading Periods Set Up", &[]));
        out.push_str(&format!(
            "<div aria-label=\"{gp_weights_aria}\">\n\
             <h2>{gp_weighted_h2}</h2>\n\
             <table class=\"summary\">\n\
             <thead><tr><th scope='col'>{gp_col}</th><th scope='col'>{wt_col}</th></tr></thead>\n\
             <tbody>\n"
        ));
        if gp_rows.is_empty() {
            out.push_str(&format!("<tr><th scope='row' colspan=\"2\">{no_gp}</th></tr>\n"));
        } else {
            let none_lbl = html_escape(&crate::i18n::t(l, "courses.sidebar_periods_weighting.none", "none", &[]));
            for p in gp_rows {
                let pname = p.title.as_deref().map(html_escape).unwrap_or_else(|| gp_col.clone());
                let w_str = match p.weight {
                    Some(w) => ruby_pct(w),
                    None => none_lbl.clone(),
                };
                out.push_str(&format!(
                    "<tr><th scope='row'>{pname}</th><td>{w_str}</td></tr>\n"
                ));
            }
        }
        out.push_str("</tbody></table>\n</div>\n");
    } else {
        let aw_aria = html_escape(&crate::i18n::t_inferred(l, "Assignment Weights", &[]));
        out.push_str(&format!("<div aria-label=\"{aw_aria}\">\n"));
        if is_weighted {
            let weighted_h2 = html_escape(&crate::i18n::before_label(
                l,
                &crate::i18n::t(l, "courses.sidebar_weighting.assignments_weighting", "Assignments are weighted by group", &[]),
            ));
            let grp_col = html_escape(&crate::i18n::t(l, "courses.sidebar_weighting.headings.group", "Group", &[]));
            let wt_col = html_escape(&crate::i18n::t(l, "courses.sidebar_weighting.headings.weight", "Weight", &[]));
            let no_grps = html_escape(&crate::i18n::t(l, "courses.sidebar_weighting.no_groups", "No Groups Set Up", &[]));
            let def_grp = html_escape(&crate::i18n::t(l, "courses.sidebar_weighting.default_name", "Group", &[]));
            let none_lbl = html_escape(&crate::i18n::t(l, "courses.sidebar_weighting.none", "None", &[]));
            let total_col = html_escape(&crate::i18n::t(l, "courses.sidebar_weighting.headings.total", "Total", &[]));
            out.push_str(&format!(
                "<h2>{weighted_h2}</h2>\n\
                 <table class=\"summary\">\n\
                 <thead><tr><th scope='col'>{grp_col}</th><th scope='col'>{wt_col}</th></tr></thead>\n\
                 <tbody>\n"
            ));
            if groups.is_empty() {
                out.push_str(&format!("<tr><th scope='row' colspan=\"2\">{no_grps}</th></tr>\n"));
            } else {
                let mut tally = 0.0_f64;
                for g in groups {
                    let gname = g.name.as_deref().map(html_escape).unwrap_or_else(|| def_grp.clone());
                    let w_str = match g.group_weight {
                        Some(w) => {
                            tally += w;
                            ruby_pct(w)
                        }
                        None => none_lbl.clone(),
                    };
                    out.push_str(&format!(
                        "<tr><th scope='row'>{gname}</th><td>{w_str}</td></tr>\n"
                    ));
                }
                out.push_str(&format!(
                    "<tr style=\"font-weight: bold;\"><th scope='row'>{total_col}</th><td>{}</td></tr>\n",
                    ruby_pct(tally)
                ));
            }
            out.push_str("</tbody></table>\n");
        } else {
            let not_w = html_escape(&crate::i18n::t(
                l,
                "courses.sidebar_weighting.not_weighted",
                "Course assignments are not weighted.",
                &[],
            ));
            out.push_str(&format!("<h2>{not_w}</h2>\n"));
        }
        out.push_str("</div>\n");
    }
    if !no_calculations {
        let only_graded = html_escape(&crate::i18n::t(
            l,
            "gradebooks.grade_summary.labels.only_graded",
            "Calculate based only on graded assignments",
            &[],
        ));
        out.push_str(&format!(
            "<div id=\"only_consider_graded_assignments_wrapper\" class=\"ic-Form-control ic-Form-control--checkbox\">\n\
             <input type=\"checkbox\" id=\"only_consider_graded_assignments\" checked=\"true\"/>\n\
             <label class=\"ic-Label\" for=\"only_consider_graded_assignments\">{only_graded}</label>\n\
             </div>\n"
        ));
    }
    out.push_str("</div>\n");
    if editable && !rqd {
        let whatif_instructions = html_escape(&crate::i18n::t_inferred(
            l,
            "You can view your grades based on What-If scores so that you know how grades will be affected by upcoming or resubmitted assignments. You can test scores for an assignment that already includes a score, or an assignment that has yet to be graded.",
            &[],
        ));
        out.push_str(&format!(
            "<div id=\"whatif-score-description\">\n\
             {whatif_instructions}\n\
             </div>\n"
        ));
    }
    out.push_str("</div>");
    out
}

#[allow(clippy::too_many_arguments)]
/// One `sub_assignment_row` of `grade_summary.html.erb`.
#[allow(clippy::too_many_arguments)]
fn render_sub_assignment_row(
    parent_id: i64,
    sa: &db::GradeSummarySubAssignmentRow,
    sub: Option<&GradeSummarySubmissionRow>,
    editable: bool,
    student_view: bool,
    hidden_text: &str,
    custom_statuses_enabled: bool,
    course_post_manually: bool,
    unread_by_sub: &HashMap<i64, HashSet<String>>,
    now: NaiveDateTime,
) -> String {
    let a = &sa.row;
    let topic = sa.sub_assignment_tag.as_deref() == Some("reply_to_topic");
    let last = if sa.sub_assignment_tag.as_deref() == Some("reply_to_entry") { " last_sub_assignment_row" } else { "" };
    let title = if topic {
        "<td class=\"title\" scope=\"row\"> Reply To Topic </td>".to_string()
    } else {
        format!("<td> Reply To Entry ({}) </td>", sa.reply_to_entry_required_count)
    };
    let due = sub.and_then(|s| s.cached_due_date);
    let due_str = due.map(|d| format_datetime_string(d, now, true)).unwrap_or_default();
    let sub_str = sub.and_then(|s| s.submitted_at).map(|d| format_datetime_string(d, now, false)).unwrap_or_default();
    let status = match sub {
        Some(s) if custom_statuses_enabled && s.custom_grade_status_id.is_some() => format!(
            "<span class=\"submission-custom-grade-status-pill-{}\"></span>",
            s.custom_grade_status_id.unwrap_or_default()
        ),
        Some(s) if submission_missing(s, a, due, now) => "<span class=\"submission-missing-pill\"></span>".into(),
        Some(s) if submission_late(s, due, now) => "<span class=\"submission-late-pill\"></span>".into(),
        Some(s) if submission_extended(s) => "<span class=\"submission-extended-pill\"></span>".into(),
        _ => String::new(),
    };
    let hide = submission_hide_grade_from_student(sub, a, course_post_manually);
    let pending = sub.is_some_and(|s| s.workflow_state == "pending_review");
    let gtype = a.grading_type.as_deref().unwrap_or("points");
    let tabindex = if editable { " tabindex=\"0\"" } else { "" };
    let mut out = format!(
        "<tr id=\"sub_assignment_{}\" class=\"sub_assignment_row parent_assignment_id_{parent_id}{last}\" style=\"display: none;\" aria-label=\"discussion checkpoint row\">\n\
         {title}\n<td class=\"due\">{due_str}</td>\n<td class=\"submitted\">{sub_str}</td>\n\
         <td class=\"status\" scope=\"row\">{status}</td>\n\
         <td class=\"assignment_score\">\n<div style=\"position: relative; height: 100%;\" class=\"score_holder\">\n\
         <span class=\"assignment_presenter_for_submission\" style=\"display: none;\"></span>\n\
         <span class=\"react_pill_container\"></span>\n\
         <span>\n<span class=\"grade\"{tabindex}>\n<span class=\"tooltip_wrap right\">",
        a.id
    );
    if editable {
        let teaser = if hide || pending { hidden_text } else { "" };
        out.push_str(&format!("<span class=\"tooltip_text score_teaser\">{teaser}</span>"));
    }
    out.push_str("</span>");
    if hide {
        out.push_str(&format!("<i class=\"icon-off\" title=\"{hidden_text}\"></i>"));
    } else {
        if pending {
            out.push_str(&format!("<span class=\"screenreader-only\">{hidden_text}</span>"));
        }
        out.push_str(&student_score_display_html(sub, gtype, student_view));
    }
    out.push_str("</span>");
    if matches!(gtype, "letter_grade" | "gpa_scale") {
        out.push_str(&format!(
            "<span class=\"score_value\">{}</span>",
            html_escape(&display_score_str(sub, gtype, hide, false))
        ));
    }
    if gtype == "points" {
        if let Some(pp) = a.points_possible {
            out.push_str(&format!("<span>/ {}</span>", ruby_round_if_whole(pp)));
        }
    }
    let graded = sub.is_some_and(|s| (s.grade.is_some() || s.excused.unwrap_or(false)) && !hide);
    if let Some(s) = sub.filter(|s| graded && unread_by_sub.get(&s.id).is_some_and(|u| u.contains("grade"))) {
        out.push_str(&format!(
            "<span class=\"unread_dot grade_dot\" id=\"submission_unread_dot_{}\" aria-label=\"This grade is unread\">&nbsp;</span>\n",
            s.id
        ));
    }
    out.push_str("</span>\n</div>\n</td>\n<td></td>\n<td></td>\n</tr>\n");
    out
}

/// Sub-assignment rows for checkpointed discussions.
struct Checkpoints {
    /// `Course#discussion_checkpoints_enabled?`
    enabled: bool,
    subs: Vec<db::GradeSummarySubAssignmentRow>,
}

fn render_grade_summary_body(
    l: &str,
    checkpoints: &Checkpoints,
    course: &CourseRow,
    student: &GradeSummaryStudentRow,
    groups: &[GradeSummaryGroupRow],
    group_map: &HashMap<i64, &GradeSummaryGroupRow>,
    effective_asgs: &[EffectiveAssignment<'_>],
    sub_by_asg: &HashMap<i64, &GradeSummarySubmissionRow>,
    comments_by_sub: &HashMap<i64, Vec<&GradeSummaryCommentRow>>,
    comment_author_display: &HashMap<i64, String>,
    comment_att_names: &HashMap<i64, String>,
    stats_map: &HashMap<i64, &GradeSummaryStatRow>,
    unread_by_sub: &HashMap<i64, HashSet<String>>,
    visible_rubrics_by_asg: &HashMap<i64, Vec<VisibleRubricAssessment>>,
    rubric_map: &HashMap<i64, &GradeSummaryRubricRow>,
    legacy_rubric_html_by_asg: &HashMap<i64, Vec<(String, String)>>,
    non_scoring_rubrics: bool,
    presenter_turnitin_enabled: bool,
    new_gb_plagiarism_icon: bool,
    elevated: bool,
    orig_reports_by_sub: &HashMap<i64, Vec<canvas_db::speedgrader_rows::SgOriginalityRow>>,
    anonymize_students_ids: &HashSet<i64>,
    base_url: &str,
    now: NaiveDateTime,
    instui_nav: bool,
    use_responsive: bool,
    editable: bool,
    rqd: bool,
    summary_upgrade: bool,
    exclude_total: bool,
    is_weighted: bool,
    total_weight: f64,
    aggregate_by_gp: bool,
    gp_rows: &[GradingPeriodRow],
    student_og_enabled: bool,
    custom_statuses_enabled: bool,
    suppress_assignments: bool,
    a2_student: bool,
    student_is_user: bool,
    user_is_observer: bool,
    site_admin_update: bool,
    can_manage_grades: bool,
    course_post_manually: bool,
    any_hidden_published: bool,
    enhanced_stats: bool,
    stats_visible_to_all: bool,
) -> (String, bool) {
    let student_name_raw = student.user_name.as_deref().unwrap_or("");
    let cid = course.id;
    let sid = student.user_id;
    let mut out = String::with_capacity(8192);
    out.push_str("<div id=\"grade-summary-content\" style=\"display: none;\">\n");
    out.push_str("<div id=\"print-grades-container\" class=\"ic-Action-header\" style=\"margin-bottom: 2.25rem\">\n");
    out.push_str("  <div class=\"ic-Action-header__Primary\">\n");
    if instui_nav {
        let grades_h1 = html_escape(&crate::i18n::t_inferred(l, "Grades", &[]));
        out.push_str(&format!("    <h1 class=\"ic-Action-header__Heading ic-Action-header-title\">\n      {grades_h1}\n    </h1>\n"));
    } else {
        let grades_for_h1 = html_escape(&crate::i18n::t_inferred(l, "Grades for %{student}", &[("student", student_name_raw)]));
        out.push_str(&format!(
            "    <h1 class=\"ic-Action-header__Heading\">\n      {grades_for_h1}\n    </h1>\n"
        ));
    }
    if !use_responsive {
        out.push_str("    <div class=\"col-xs-6\" ></div>\n");
    }
    let print_grades = html_escape(&crate::i18n::t_inferred(l, "Print Grades", &[]));
    out.push_str("  </div>\n");
    out.push_str(&format!(
        "  <div id=\"print-grades-button-container\" class=\"ic-Action-header__Secondary\">\n\
         <a role=\"button\" id=\"print-grades-button\" class=\"Button print-grades icon-printer\" href=\"javascript:window.print()\">\n  {print_grades}\n</a>\n\
         </div>\n\
         <div id=\"ClearBadgeCountsButton\" class=\"ic-Action-header__Secondary\"></div>\n\
         </div>\n\
         <div id=\"GradeSummarySelectMenuGroup\"></div>\n"
    ));
    if student_og_enabled {
        let asgs_tab = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.assignments", "Assignments", &[]));
        let lm_tab = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.learning_outcomes", "Learning Mastery", &[]));
        let col_t = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.collapse_title", "Collapse", &[]));
        let col_sr = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.collapse", "Collapse all learning mastery outcome groups.", &[]));
        let exp_t = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.expand_title", "Expand", &[]));
        let exp_sr = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.expand", "Expand all learning mastery outcome groups.", &[]));
        out.push_str(&format!(
            "<ul id=\"navpills\">\n\
             <li><a href=\"#assignments\">{asgs_tab}</a></li>\n\
             <li><a href=\"#outcomes\">{lm_tab}</a></li>\n\
             </ul>\n\
             <div class=\"outcome-toggles\">\n\
             <a class=\"btn btn-small icon-collapse\" title=\"{col_t}\" disabled='disabled' aria-disabled='true' aria-controls='groups' href=\"#\"><span class=\"screenreader-only\">{col_sr}</span></a>\n\
             <a class=\"btn btn-small icon-expand\" title=\"{exp_t}\" aria-controls='groups' aria-disabled='false' href=\"#\"><span class=\"screenreader-only\">{exp_sr}</span></a>\n\
             </div>\n\
             <div id=\"outcomes\"></div>\n\
             <div id=\"outcome-detail-view-mount-point\"></div>\n"
        ));
    }

    let mut needs_progress_pill = false;
    let hidden_text_owned = html_escape(&crate::i18n::t_inferred(l, "Instructor has not posted this grade", &[]));
    let hidden_text = hidden_text_owned.as_str();
    let click_to_change = html_escape(&crate::i18n::t(
        l,
        "gradebooks.grade_summary.click_to_change",
        "Click to test a different score",
        &[],
    ));
    let total_label = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.total", "Total", &[]));
    out.push_str("<div id=\"assignments\">\n");
    if summary_upgrade || rqd {
        out.push_str("  <div id=\"grade-summary-react\"></div>\n");
    } else {
        let edit_cls = if editable { "editable" } else { "" };
        let resp_cls = if use_responsive { "ic-Table--grades-summary-table" } else { "" };
        out.push_str(&format!(
            "<span id=\"aria-announcer\" class=\"hide-text affix\" aria-live=\"polite\"></span>\n\
             <table id=\"grades_summary\" class=\"{edit_cls} ic-Table ic-Table--hover-row {resp_cls}\" >\n"
        ));
        if suppress_assignments
            && effective_asgs
                .iter()
                .any(|ea| ea.row.suppress_assignment.unwrap_or(false))
        {
            let sup_msg = html_escape(&crate::i18n::t_inferred(
                l,
                "* Some items are hidden from grades view. For more information, contact your teacher.",
                &[],
            ));
            out.push_str(&format!("<p data-testid=\"suppressed-assignment-notification\">{sup_msg}</p>\n"));
        }
        if editable && !rqd {
            let whatif_instructions = html_escape(&crate::i18n::t_inferred(
                l,
                "You can view your grades based on What-If scores so that you know how grades will be affected by upcoming or resubmitted assignments. You can test scores for an assignment that already includes a score, or an assignment that has yet to be graded.",
                &[],
            ));
            out.push_str(&format!("<caption class=\"screenreader-only\">{whatif_instructions}</caption>\n"));
        }
        let th_name = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.headers.name", "Name", &[]));
        let th_due = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.headers.due", "Due", &[]));
        let th_submitted = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.headers.submitted", "Submitted", &[]));
        let th_status = html_escape(&crate::i18n::t_inferred(l, "Status", &[]));
        let th_score = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.headers.score", "Score", &[]));
        let th_details = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.headers.details", "Details", &[]));
        let th_progress = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.headers.submission_progress_status", "Submission Progress Status", &[]));
        out.push_str(&format!(
            "<thead>\n<tr>\n\
             <th scope=\"col\">{th_name}</th>\n\
             <th scope=\"col\">{th_due}</th>\n\
             <th scope=\"col\">{th_submitted}</th>\n\
             <th scope=\"col\" class=\"status\">{th_status}</th>\n\
             <th scope=\"col\" class=\"assignment_score\">{th_score}</th>\n\
             <th scope=\"col\" id=\"asset_processors_header\"> <!-- React content --></th>\n\
             <th scope=\"col\"><span class=\"screenreader-only\">{th_details}</span></th>\n\
             <th scope=\"col\"><span class=\"screenreader-only\">{th_progress}</span></th>\n\
             </tr>\n</thead>\n"
        ));

        let student_view = !can_manage_grades;
        let fake_student = student.enrollment_type == "StudentViewEnrollment";

        for ea in effective_asgs {
            let a = ea.row;
            if suppress_assignments && a.suppress_assignment.unwrap_or(false) {
                continue;
            }
            needs_progress_pill = true;
            let sub = sub_by_asg.get(&a.id).copied();
            let hide = submission_hide_grade_from_student(sub, a, course_post_manually);
            let excused = sub.is_some_and(|s| s.excused.unwrap_or(false));
            let extended = sub.is_some_and(submission_extended);
            let graded = sub.is_some_and(|s| (s.grade.is_some() || excused) && !hide);
            let pending_quiz = sub.is_some_and(|s| {
                s.submission_type.as_deref() == Some("online_quiz")
                    && s.workflow_state == "pending_review"
            });
            let mut tr_classes = vec!["student_assignment"];
            if graded {
                tr_classes.push("assignment_graded");
            }
            tr_classes.push("editable");
            if excused {
                tr_classes.push("excused");
            }
            if extended {
                tr_classes.push("extended");
            }
            if a.has_sub_assignments {
                tr_classes.push("has_sub_assignments");
            }
            let excused_attrs = if excused {
                " aria-label=\"This assignment is excused and will not be considered in the total calculation\" title=\"This assignment is excused and will not be considered in the total calculation\""
            } else {
                ""
            };
            out.push_str(&format!(
                "<tr class=\"{}\" data-muted=\"{hide}\" data-pending_quiz=\"{pending_quiz}\" id=\"submission_{}\"{excused_attrs} >\n",
                tr_classes.join(" "),
                a.id
            ));

            // Title cell
            let title_esc = html_escape(a.title.as_deref().unwrap_or(""));
            let show_sub_details = sub.is_some()
                && (!anonymize_students_ids.contains(&a.id)
                    || student_is_user
                    || user_is_observer
                    || site_admin_update);
            // Only peer review subassignments are added to this list, and
            // only when peer_review_allocation_and_grading is enabled.
            let link_html = if let Some(parent) = a.parent_assignment_id
                && (student_is_user || user_is_observer)
            {
                format!("<a href=\"/courses/{cid}/assignments/{parent}/peer_reviews\">{title_esc}</a>")
            } else if show_sub_details {
                if a2_student {
                    if student_is_user || user_is_observer {
                        format!("<a href=\"/courses/{cid}/assignments/{}\">{title_esc}</a>", a.id)
                    } else {
                        format!(
                            "<a href=\"/courses/{cid}/gradebook/speed_grader?assignment_id={}&amp;student_id={sid}\" target=\"_blank\" rel=\"noopener\">{title_esc}</a>",
                            a.id
                        )
                    }
                } else {
                    format!(
                        "<a href=\"/courses/{cid}/assignments/{}/submissions/{sid}\">{title_esc}</a>",
                        a.id
                    )
                }
            } else {
                title_esc.clone()
            };
            let group_div = a
                .assignment_group_id
                .and_then(|gid| group_map.get(&gid))
                .map(|g| {
                    format!(
                        "<div class=\"context\">{}</div>",
                        html_escape(g.name.as_deref().unwrap_or(""))
                    )
                })
                .unwrap_or_default();
            let toggle = if a.has_sub_assignments && checkpoints.enabled {
                format!(
                    "<button id=\"parent_assignment_id_{}\" class=\"Button Button--icon-action toggle_sub_assignments screenreader-toggle\" aria-label=\"Show discussion checkpoints information\" aria-expanded='false' aria-details=\"show/hide the discussion checkpoints information reply to topic and required replies\"><i class=\"icon-arrow-open-end\"></i><span class=\"screenreader-only\">Expand or Collapse</span></button>",
                    a.id
                )
            } else {
                String::new()
            };
            out.push_str(&format!("<th class=\"title\" scope=\"row\">\n{toggle}{link_html}\n{group_div}\n</th>\n"));

            // Due & Submitted
            let due_str = ea
                .due_at
                .map(|d| format_datetime_string(d, now, true))
                .unwrap_or_default();
            let sub_str = sub
                .and_then(|s| s.submitted_at)
                .map(|d| format_datetime_string(d, now, false))
                .unwrap_or_default();
            out.push_str(&format!("<td class=\"due\">\n  {due_str}\n</td>\n"));
            out.push_str(&format!("<td class=\"submitted\">\n  {sub_str}\n</td>\n"));

            // Status pill
            let status_html = if let Some(s) = sub {
                if custom_statuses_enabled && s.custom_grade_status_id.is_some() {
                    format!(
                        "<span class=\"submission-custom-grade-status-pill-{}\"></span>",
                        s.custom_grade_status_id.unwrap()
                    )
                } else if submission_missing(s, a, ea.due_at, now) {
                    "<span class=\"submission-missing-pill\"></span>".to_string()
                } else if submission_late(s, ea.due_at, now) {
                    "<span class=\"submission-late-pill\"></span>".to_string()
                } else if extended {
                    "<span class=\"submission-extended-pill\"></span>".to_string()
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            out.push_str(&format!("<td class=\"status\" scope=\"row\">\n{status_html}\n</td>\n"));

            // Score cell
            let unchangeable = !editable;
            let td_title = if unchangeable {
                " title=\"\"".to_string()
            } else {
                format!(" title=\"{click_to_change}\"")
            };
            let tabindex = if unchangeable { "" } else { " tabindex=\"0\"" };
            let gtype = a.grading_type.as_deref().unwrap_or("points");
            let disp_score = display_score_str(sub, gtype, hide, false);
            let orig_pts = if hide {
                String::new()
            } else {
                sub.and_then(|s| s.published_score)
                    .map(ruby_float_to_s)
                    .unwrap_or_default()
            };
            let entered_sc = sub
                .and_then(|s| s.student_entered_score)
                .map(ruby_float_to_s)
                .unwrap_or_default();
            let sub_status = sub.map(|s| s.workflow_state.as_str()).unwrap_or("none");
            let ag_id_str = a
                .assignment_group_id
                .map(|g| g.to_string())
                .unwrap_or_default();

            let has_upload_status = sub
                .and_then(|s| s.attachment_ids.as_deref())
                .is_some_and(|raw| !raw.trim().is_empty());
            out.push_str(&format!(
                "<td class=\"assignment_score\"{td_title}>\n\
                 <div style=\"position: relative; height: 100%;\" class=\"score_holder\">\n"
            ));
            if !has_upload_status {
                out.push_str(
                    "<span class=\"assignment_presenter_for_submission\" style=\"display: none;\"></span>\n\
                     <span class=\"react_pill_container\"></span>\n",
                );
            }
            out.push_str(&format!(
                "<span class=\"tooltip\">\n\
                 <span class=\"grade\"{tabindex} >\n\
                 <span class=\"tooltip_wrap right\">\n"
            ));
            if editable {
                let teaser = if hide || sub.is_some_and(|s| s.workflow_state == "pending_review") {
                    hidden_text
                } else {
                    click_to_change.as_str()
                };
                out.push_str(&format!("<span class=\"tooltip_text score_teaser\">\n  {teaser}\n</span>\n"));
            }
            out.push_str("</span>\n");
            if hide {
                out.push_str(&format!("<i class=\"icon-off\" title=\"{hidden_text}\"></i>\n"));
            } else {
                let sr_click = if unchangeable { "" } else { click_to_change.as_str() };
                out.push_str(&format!(
                    "<span class=\"screenreader-only\" role=\"button\">\n  {sr_click}\n</span>\n"
                ));
                if sub.is_some_and(|s| s.workflow_state == "pending_review") {
                    out.push_str(&format!("<span class=\"screenreader-only\">{hidden_text}</span>\n"));
                }
                out.push_str(&student_score_display_html(sub, gtype, student_view));
                out.push('\n');
            }
            out.push_str("</span>\n");
            if matches!(gtype, "letter_grade" | "gpa_scale") {
                out.push_str(&format!(
                    "<span class=\"score_value\">{}</span>\n",
                    html_escape(&disp_score)
                ));
            }
            if gtype == "points" {
                if let Some(pp) = a.points_possible {
                    out.push_str(&format!("<span>/ {}</span>\n", ruby_round_if_whole(pp)));
                }
            }
            if graded
                && sub.is_some_and(|s| {
                    unread_by_sub
                        .get(&s.id)
                        .is_some_and(|set| set.contains("grade"))
                })
            {
                let sub_id = sub.unwrap().id;
                out.push_str(&format!(
                    "<span class=\"unread_dot grade_dot\" id=\"submission_unread_dot_{sub_id}\" aria-label=\"This grade is unread\">&nbsp;</span>\n"
                ));
            }
            out.push_str(&format!(
                "</span>\n\
                 <div style=\"display: none;\">\n\
                 <!-- Store the original points so we don't need to parse and guess at locale -->\n\
                 <span class=\"original_points\">\n  {orig_pts}\n</span>\n\
                 <!-- Store the original score so that we can retrieve it after any \"What-If\" calculations -->\n\
                 <span class=\"original_score\">\n  {}\n</span>\n\
                 <!-- Store the current score so that it can persist between multiple \"What-If\" calculations -->\n\
                 <span class=\"what_if_score\">\n  {}\n</span>\n\
                 <!-- Load any previously saved \"What-If\" scores -->\n\
                 <span class=\"student_entered_score\">\n  {entered_sc}\n</span>\n\
                 <span class=\"submission_status\">\n  {sub_status}\n</span>\n\
                 <span class=\"assignment_group_id\">{ag_id_str}</span>\n\
                 <span class=\"assignment_id\">{}</span>\n\
                 <span class=\"group_weight\"></span>\n\
                 <span class=\"rules\"></span>\n\
                 </div>\n</div>\n</td>\n",
                html_escape(&disp_score),
                html_escape(&disp_score),
                a.id
            ));

            let sub_id_attr = sub.map(|s| s.id.to_string()).unwrap_or_default();
            out.push_str(&format!(
                "<td class=\"asset_processors_cell\" data-assignment-id=\"{}\" data-submission-id=\"{sub_id_attr}\" data-assignment-name=\"{title_esc}\"></td>\n",
                a.id
            ));

            // Details column (omit_from_final_grade, score details, rubric, comments)
            let omit = a.omit_from_final_grade.unwrap_or(false) && !hide;
            let stat = stats_map.get(&a.id).copied();
            // `show_distribution_graph?`: an admin sees it without statistics too
            let show_graph = stat.is_some() || stats_visible_to_all;
            let has_scoring_details = sub.is_some_and(|s| s.score.is_some())
                && a.points_possible.is_some_and(|p| p > 0.0)
                && !hide;
            let sub_comments = sub
                .and_then(|s| comments_by_sub.get(&s.id))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let has_comments = !sub_comments.is_empty();

            let omit_attrs = if omit {
                format!("aria-expanded=\"false\" aria-controls=\"final_grade_info_{}\"", a.id)
            } else {
                "aria-hidden='true' role='presentation' tabindex='-1' style='visibility: hidden;'".to_string()
            };
            let score_attrs = if has_scoring_details && show_graph {
                format!("aria-expanded=\"false\" aria-controls=\"grade_info_{}\"", a.id)
            } else {
                "aria-hidden='true' role='presentation' tabindex='-1' style='visibility: hidden;'".to_string()
            };
            let cmt_attrs = if has_comments {
                "aria-expanded=\"false\" role=\"button\""
            } else {
                "aria-hidden='true' role='presentation' tabindex='-1' style='visibility: hidden;'"
            };
            let cmt_count_text = html_escape(&crate::i18n::t_count_inferred(
                l,
                "1 comment",
                "%{count} comments",
                sub_comments.len() as i64,
                &[],
            ));
            let cmt_count_span = if sub.is_some() {
                sub_comments.len().to_string()
            } else {
                String::new()
            };
            let comment_unread_dot = if sub.is_some_and(|s| {
                unread_by_sub
                    .get(&s.id)
                    .is_some_and(|set| set.contains("comment"))
            }) {
                format!(
                    "<div class=\"unread_dot comment_dot\" data-href=\"{base_url}/api/v1/courses/{cid}/assignments/{}/submissions/{sid}/read/comment\">&nbsp;</div>\n",
                    a.id
                )
            } else {
                String::new()
            };

            let asg_rubrics = visible_rubrics_by_asg
                .get(&a.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let has_rubric_assessments = !asg_rubrics.is_empty();
            let rubric_link_style = if has_rubric_assessments {
                ""
            } else {
                "visibility: hidden;"
            };
            let rubric_unread_dot = if sub.is_some_and(|s| {
                unread_by_sub
                    .get(&s.id)
                    .is_some_and(|set| set.contains("rubric"))
            }) {
                format!(
                    "<div class=\"unread_dot rubric_dot\" data-href=\"{base_url}/api/v1/courses/{cid}/assignments/{}/submissions/{sid}/read/rubric\">&nbsp;</div>\n",
                    a.id
                )
            } else {
                String::new()
            };

            let plagiarism_html = if show_sub_details {
                if let Some(s) = sub {
                    render_grade_summary_plagiarism_html(
                        cid,
                        a.id,
                        sid,
                        s,
                        orig_reports_by_sub.get(&s.id).map(Vec::as_slice).unwrap_or(&[]),
                        presenter_turnitin_enabled,
                        new_gb_plagiarism_icon,
                        elevated,
                        crate::cdn::scheme_of(base_url),
                    )
                } else {
                    String::new()
                }
            } else {
                String::new()
            };

            let lbl_omit = html_escape(&crate::i18n::t_inferred(l, "This assignment does not count toward the final grade.", &[]));
            let lbl_grade_info = html_escape(&crate::i18n::t_inferred(l, "Grade Info", &[]));
            let lbl_scoring = html_escape(&crate::i18n::t_inferred(l, "See scoring details", &[]));
            let lbl_rubric = html_escape(&crate::i18n::t_inferred(l, "See rubric results", &[]));
            let lbl_comments = html_escape(&crate::i18n::t_inferred(l, "Read comments", &[]));
            out.push_str(&format!(
                "<td class=\"details\">\n\
                 <a href=\"#\" class=\"toggle_final_grade_info tooltip\" aria-label=\"{lbl_omit}\" {omit_attrs} >\n\
                 <span class=\"tooltip_wrap right\">\n<span class=\"tooltip_text\">{lbl_grade_info}</span>\n</span>\n<i class=\"icon-warning standalone-icon\"></i>\n</a>\n\
                 <a href=\"#\" class=\"toggle_score_details_link tooltip\" aria-label=\"{lbl_scoring}\" {score_attrs} >\n\
                 <span class=\"tooltip_wrap right\">\n<span class=\"tooltip_text\">{lbl_scoring}</span>\n</span>\n<i class=\"icon-check-plus standalone-icon\"></i>\n</a>\n\
                 <a href=\"#\" role=\"button\" class=\"toggle_rubric_assessments_link tooltip\" aria-label=\"{lbl_rubric}\" aria-expanded='false' aria-controls=\"rubric_{}\" tabindex='0' style=\"{rubric_link_style}\">\n\
                 <span class=\"tooltip_wrap right\">\n<span class=\"tooltip_text\">{lbl_rubric}</span>\n</span>\n<i class=\"icon-rubric\"></i>\n{rubric_unread_dot}</a>\n\
                 <a href=\"#\" id=\"assignment_comment_{}\" class=\"toggle_comments_link tooltip\" aria-label=\"{lbl_comments}\" aria-haspopup=\"true\" aria-describedby=\"comment_count_for_assignment_{}\" {cmt_attrs} >\n\
                 <span class=\"tooltip_wrap right\">\n<span class=\"tooltip_text\" id=\"comment_count_for_assignment_{}\">\n  {cmt_count_text}\n</span>\n</span>\n<i class=\"icon-discussion standalone-icon\"></i>\n<span class=\"comment_count\">\n  {cmt_count_span}\n</span>\n{comment_unread_dot}</a>\n\
                 {plagiarism_html}</td>\n<td></td>\n</tr>\n",
                a.id, a.id, a.id, a.id
            ));

            if a.has_sub_assignments {
                let mut subs: Vec<_> =
                    checkpoints.subs.iter().filter(|sa| sa.parent_assignment_id == a.id).collect();
                subs.sort_by_key(|sa| sa.sub_assignment_tag.as_deref() != Some("reply_to_topic"));
                for sa in subs {
                    let sa_sub = sub_by_asg.get(&sa.row.id).copied();
                    out.push_str(&render_sub_assignment_row(
                        a.id, sa, sa_sub, editable, student_view, hidden_text, custom_statuses_enabled,
                        course_post_manually, unread_by_sub, now,
                    ));
                }
            }

            // Hidden detail rows
            let graded_cls = if graded { "assignment_graded" } else { "" };
            out.push_str(&format!(
                "<tr id=\"final_grade_info_{}\" class=\"comments {graded_cls}\" style=\"display: none;\">\n",
                a.id
            ));
            if a.omit_from_final_grade.unwrap_or(false) {
                out.push_str(&format!(
                    "<td colspan=\"6\"><table class=\"score_details_table ic-Table ic-Table--condensed\">\n\
                     <thead>\n<tr>\n<th colspan=\"3\">Final Grade Info</th>\n<th><a href=\"#\" data-aria=\"final_grade_info_{}\" aria-label=\"Close grade info\" class=\"screenreader-toggle pull-right\">Close</a></th>\n</tr>\n</thead>\n\
                     <tbody>\n<tr><td colspan=\"7\">This assignment does not count toward the final grade.</td></tr>\n</tbody>\n</table>\n</td>\n",
                    a.id
                ));
            }
            out.push_str("</tr>\n");

            // `grade_info_X`
            out.push_str(&format!(
                "<tr id=\"grade_info_{}\" class=\"comments grade_details {graded_cls}\" style=\"display: none;\">\n",
                a.id
            ));
            // `should_display_details?` wraps both the details cell and the
            // whole comments_thread row; without it the row is `</td></tr>`
            let should_display_details = has_comments || has_scoring_details;
            if should_display_details {
                let dist = a.points_possible.is_some_and(|p| p > 0.0) && !hide;
                if dist && show_graph {
                    out.push_str(&render_score_details_td(a, sub, stat, fake_student, enhanced_stats));
                } else {
                    out.push_str("<td colspan=\"6\" style=\"padding-bottom: 20px;\">\n");
                }
                out.push_str("</tr>\n");
                // `comments_thread_X`
                out.push_str(&format!(
                    "<tr id=\"comments_thread_{}\" class=\"comments comments_thread {graded_cls}\" style=\"display: none;\">\n<td colspan=\"6\">\n",
                    a.id
                ));
                if has_comments {
                    out.push_str(&format!(
                        "<table class=\"score_details_table ic-Table ic-Table--condensed\">\n\
                         <thead>\n<tr>\n<th>Comments</th>\n<th>\n<a href=\"#\" data-aria=\"comments_thread_{}\" aria-label=\"Close comments\" class=\"screenreader-toggle pull-right\">Close</a>\n</th>\n</tr>\n</thead>\n<tbody>\n",
                        a.id
                    ));
                    for c in sub_comments {
                        let author_label = comment_author_display
                            .get(&c.id)
                            .map(String::as_str)
                            .unwrap_or("Unknown User");
                        let author = html_escape(author_label);
                        let created = format_datetime_string(c.created_at, now, false);
                        out.push_str("<tr>\n<td>\n");
                        if let (Some(mid), Some(mtype)) = (
                            c.media_comment_id.as_deref().filter(|s| !s.is_empty()),
                            c.media_comment_type.as_deref().filter(|s| !s.is_empty()),
                        ) {
                            out.push_str("<div class=\"comment_media\">\n");
                            if let Some(txt) = c.comment.as_deref() {
                                out.push_str(&format!(
                                    "<span style=\"white-space: pre-wrap;\">{}</span><br/>\n",
                                    html_escape(txt)
                                ));
                            }
                            out.push_str(&format!(
                                "This is a media comment,<br/>\n\
                                 <a href=\"#\" class=\"play_comment_link {}_comment\">click here to view</a>\n\
                                 <span class=\"media_comment_id\" style=\"display: none;\">{}</span>\n\
                                 <div class=\"media_comment_content\"></div>\n</div>\n",
                                html_escape(mtype),
                                html_escape(mid)
                            ));
                        } else {
                            let raw_c = c.comment.as_deref().unwrap_or("");
                            let body = crate::user_content::sanitize(raw_c)
                                .unwrap_or_else(|_| html_escape(raw_c));
                            out.push_str(&format!("<span style=\"white-space: pre-wrap;\">{body}</span>\n"));
                        }
                        out.push_str("<div style=\"text-align: right; font-size: 0.8em; margin-right: 10px; clear: both;\">\n");
                        if let Some(raw_ids) = c.attachment_ids.as_deref() {
                            let file_png = page::assets::get()
                                .ok()
                                .and_then(|a| a.url_for_tag(crate::cdn::scheme_of(base_url), "images/file.png"))
                                .unwrap_or_else(|| "/images/file.png".to_string());
                            for part in raw_ids.split(',') {
                                if let Ok(att_id) = part.trim().parse::<i64>() {
                                    if let Some(dname) = comment_att_names.get(&att_id) {
                                        out.push_str(&format!(
                                            "<div>\n<a href=\"/courses/{cid}/assignments/{}/submissions/{sid}?comment_id={}&amp;download={att_id}\"><img style=\"height: 12px;\" alt=\"\" src=\"{}\" />Download {}</a>\n</div>\n",
                                            a.id,
                                            c.id,
                                            html_escape(&file_png),
                                            html_escape(dname)
                                        ));
                                    }
                                }
                            }
                        }
                        out.push_str(&format!("</div>\n</td>\n<td>\n{author},\n{created}\n</td>\n"));
                    }
                    out.push_str("</tr>\n</tbody>\n</table>\n");
                }
            }
            out.push_str("</td>\n</tr>\n");

            // `rubric_X`
            let rubric_graded_cls = if sub.is_some_and(|s| s.grade.is_some()) {
                "assignment_graded"
            } else {
                ""
            };
            out.push_str(&format!(
                "<tr id=\"rubric_{}\" class=\"rubric_assessments {rubric_graded_cls}\" style=\"display: none;\">\n",
                a.id
            ));
            if has_rubric_assessments {
                out.push_str("<td colspan=\"6\">\n");
                if non_scoring_rubrics {
                    for vis in asg_rubrics {
                        let assessor_label = if vis.can_read_assessor {
                            format!("Assessment by {}", html_escape(&vis.assessor_name))
                        } else {
                            "Anonymous User".to_string()
                        };
                        let for_grading = if vis.use_for_grading { "for_grading" } else { "" };
                        let has_rubric = rubric_map.contains_key(&vis.row.rubric_id);
                        let div_id = if has_rubric {
                            format!("rubric_{}", vis.row.rubric_id)
                        } else {
                            "default_rubric".to_string()
                        };
                        let data_rid = if has_rubric {
                            vis.row.rubric_id.to_string()
                        } else {
                            "default".to_string()
                        };
                        out.push_str(&format!(
                            "<div class=\"assessor\" style=\"text-align: right; margin-bottom: 5px\">\n{assessor_label}\n</div>\n\
                             <div class=\"rubric-toggle\"><a href=\"#\" data-aria=\"rubric_{}\" class=\"screenreader-toggle pull-left\">Close Rubric</a></div>\n\
                             <div class=\"react_rubric_container rubric {for_grading}\" id=\"{div_id}\" data-rubric-id=\"{data_rid}\" data-rubric-assessment-id=\"{}\" data-assignment-id=\"{}\" tabindex=\"0\"></div>\n",
                            a.id, vis.row.id, a.id
                        ));
                    }
                } else if let Some(items) = legacy_rubric_html_by_asg.get(&a.id) {
                    for (assessor_label, rendered) in items {
                        out.push_str(&format!(
                            "<div class=\"assessor\" style=\"text-align: right; margin-bottom: 5px\">\n{assessor_label}\n</div>\n\
                             <div class=\"rubric-toggle\"><a href=\"#\" data-aria=\"rubric_{}\" class=\"screenreader-toggle pull-left\">Close Rubric</a></div>\n\
                             {rendered}\n",
                            a.id
                        ));
                    }
                }
                out.push_str("</td>\n");
            }
            out.push_str("</tr>\n");
        }

        // Pseudo-assignment rows: grading period totals (when viewing all weighted GPs)
        // OR assignment group totals + final-grade total
        if aggregate_by_gp {
            for p in gp_rows {
                needs_progress_pill = true;
                let pname = html_escape(p.title.as_deref().unwrap_or(""));
                let pw_str = p.weight.map(ruby_float_to_s).unwrap_or_default();
                let pct = ruby_pct(p.weight.unwrap_or(0.0));
                let pp_label = html_escape(&crate::i18n::t(
                    l,
                    "gradebooks.grade_summary.group_weight_of_final",
                    "%{weight} of Final",
                    &[("weight", &pct)],
                ));
                out.push_str(&format!(
                    "<tr class=\"student_assignment hard_coded group_total\" data-muted=\"true\" data-pending_quiz=\"false\" id=\"submission_period-{}\" >\n\
                     <th class=\"title\" scope=\"row\">\n  {pname}\n</th>\n\
                     <td class=\"due\">\n</td>\n<td class=\"submitted\">\n</td>\n<td class=\"status\" scope=\"row\">\n</td>\n\
                     <td class=\"assignment_score\" title=\"\">\n\
                     <div style=\"position: relative; height: 100%;\" class=\"score_holder\">\n\
                     <span class=\"assignment_presenter_for_submission\" style=\"display: none;\"></span>\n\
                     <span class=\"react_pill_container\"></span>\n\
                     <span class=\"tooltip\">\n<span class=\"grade\" >\n\
                     <span class=\"tooltip_wrap right\">\n<span class=\"tooltip_text score_teaser\">\n  {hidden_text}\n</span>\n</span>\n\
                     <i class=\"icon-off\" title=\"{hidden_text}\"></i>\n\
                     </span>\n</span>\n\
                     <div style=\"display: none;\">\n\
                     <!-- Store the original points so we don't need to parse and guess at locale -->\n\
                     <span class=\"original_points\">\n</span>\n\
                     <!-- Store the original score so that we can retrieve it after any \"What-If\" calculations -->\n\
                     <span class=\"original_score\">\n</span>\n\
                     <!-- Store the current score so that it can persist between multiple \"What-If\" calculations -->\n\
                     <span class=\"what_if_score\">\n</span>\n\
                     <!-- Load any previously saved \"What-If\" scores -->\n\
                     <span class=\"student_entered_score\">\n</span>\n\
                     <span class=\"submission_status\">\n  none\n</span>\n\
                     <span class=\"assignment_group_id\">{}</span>\n\
                     <span class=\"assignment_id\">period-{}</span>\n\
                     <span class=\"group_weight\">{pw_str}</span>\n\
                     <span class=\"rules\">[]</span>\n\
                     </div>\n</div>\n</td>\n\
                     <td class=\"asset_processors_cell\" data-assignment-id=\"period-{}\" data-submission-id=\"\" data-assignment-name=\"{pname}\"></td>\n\
                     <td class=\"details\">\n<span class=\"possible points_possible\">{pp_label}</span>\n</td>\n<td></td>\n\
                     </tr>\n\
                     <tr id=\"final_grade_info_period-{}\" class=\"comments \" style=\"display: none;\">\n</tr>\n\
                     <tr id=\"grade_info_period-{}\" class=\"comments grade_details \" style=\"display: none;\">\n</td>\n</tr>\n\
                     <tr id=\"rubric_period-{}\" class=\"rubric_assessments \" style=\"display: none;\">\n</tr>\n",
                    p.id, p.id, p.id, p.id, p.id, p.id, p.id
                ));
            }
        } else {
            for g in groups {
                needs_progress_pill = true;
                let gname = html_escape(g.name.as_deref().unwrap_or(""));
                let gw_str = g.group_weight.map(ruby_float_to_s).unwrap_or_default();
                let rules_esc = html_escape(g.rules.as_deref().unwrap_or(""));
                let pp_label = if is_weighted {
                    let pct = ruby_pct(g.group_weight.unwrap_or(0.0));
                    html_escape(&crate::i18n::t(
                        l,
                        "gradebooks.grade_summary.group_weight_of_final",
                        "%{weight} of Final",
                        &[("weight", &pct)],
                    ))
                } else {
                    String::new()
                };
                out.push_str(&format!(
                    "<tr class=\"student_assignment hard_coded group_total\" data-muted=\"true\" data-pending_quiz=\"false\" id=\"submission_group-{}\" >\n\
                     <th class=\"title\" scope=\"row\">\n  {gname}\n</th>\n\
                     <td class=\"due\">\n</td>\n<td class=\"submitted\">\n</td>\n<td class=\"status\" scope=\"row\">\n</td>\n\
                     <td class=\"assignment_score\" title=\"\">\n\
                     <div style=\"position: relative; height: 100%;\" class=\"score_holder\">\n\
                     <span class=\"assignment_presenter_for_submission\" style=\"display: none;\"></span>\n\
                     <span class=\"react_pill_container\"></span>\n\
                     <span class=\"tooltip\">\n<span class=\"grade\" >\n\
                     <span class=\"tooltip_wrap right\">\n<span class=\"tooltip_text score_teaser\">\n  {hidden_text}\n</span>\n</span>\n\
                     <i class=\"icon-off\" title=\"{hidden_text}\"></i>\n\
                     </span>\n</span>\n\
                     <div style=\"display: none;\">\n\
                     <!-- Store the original points so we don't need to parse and guess at locale -->\n\
                     <span class=\"original_points\">\n</span>\n\
                     <!-- Store the original score so that we can retrieve it after any \"What-If\" calculations -->\n\
                     <span class=\"original_score\">\n</span>\n\
                     <!-- Store the current score so that it can persist between multiple \"What-If\" calculations -->\n\
                     <span class=\"what_if_score\">\n</span>\n\
                     <!-- Load any previously saved \"What-If\" scores -->\n\
                     <span class=\"student_entered_score\">\n</span>\n\
                     <span class=\"submission_status\">\n  none\n</span>\n\
                     <span class=\"assignment_group_id\">{}</span>\n\
                     <span class=\"assignment_id\">group-{}</span>\n\
                     <span class=\"group_weight\">{gw_str}</span>\n\
                     <span class=\"rules\">{rules_esc}</span>\n\
                     </div>\n</div>\n</td>\n\
                     <td class=\"asset_processors_cell\" data-assignment-id=\"group-{}\" data-submission-id=\"\" data-assignment-name=\"{gname}\"></td>\n\
                     <td class=\"details\">\n<span class=\"possible points_possible\">{pp_label}</span>\n</td>\n<td></td>\n\
                     </tr>\n\
                     <tr id=\"final_grade_info_group-{}\" class=\"comments \" style=\"display: none;\">\n</tr>\n\
                     <tr id=\"grade_info_group-{}\" class=\"comments grade_details \" style=\"display: none;\">\n</td>\n</tr>\n\
                     <tr id=\"rubric_group-{}\" class=\"rubric_assessments \" style=\"display: none;\">\n</tr>\n",
                    g.id, g.id, g.id, g.id, g.id, g.id, g.id
                ));
            }
        }

        if !exclude_total {
            needs_progress_pill = true;
            out.push_str(&format!(
                "<tr class=\"student_assignment hard_coded final_grade\" data-muted=\"true\" data-pending_quiz=\"false\" id=\"submission_final-grade\" >\n\
                 <th class=\"title\" scope=\"row\">\n  {total_label}\n</th>\n\
                 <td class=\"due\">\n</td>\n<td class=\"submitted\">\n</td>\n<td class=\"status\" scope=\"row\">\n</td>\n\
                 <td class=\"assignment_score\" title=\"\">\n\
                 <div style=\"position: relative; height: 100%;\" class=\"score_holder\">\n\
                 <span class=\"assignment_presenter_for_submission\" style=\"display: none;\"></span>\n\
                 <span class=\"react_pill_container\"></span>\n\
                 <span class=\"tooltip\">\n<span class=\"grade\" >\n\
                 <span class=\"tooltip_wrap right\">\n<span class=\"tooltip_text score_teaser\">\n  {hidden_text}\n</span>\n</span>\n\
                 <i class=\"icon-off\" title=\"{hidden_text}\"></i>\n\
                 </span>\n</span>\n\
                 <div style=\"display: none;\">\n\
                 <!-- Store the original points so we don't need to parse and guess at locale -->\n\
                 <span class=\"original_points\">\n</span>\n\
                 <!-- Store the original score so that we can retrieve it after any \"What-If\" calculations -->\n\
                 <span class=\"original_score\">\n</span>\n\
                 <!-- Store the current score so that it can persist between multiple \"What-If\" calculations -->\n\
                 <span class=\"what_if_score\">\n</span>\n\
                 <!-- Load any previously saved \"What-If\" scores -->\n\
                 <span class=\"student_entered_score\">\n</span>\n\
                 <span class=\"submission_status\">\n  none\n</span>\n\
                 <span class=\"assignment_group_id\"></span>\n\
                 <span class=\"assignment_id\">final-grade</span>\n\
                 <span class=\"group_weight\"></span>\n\
                 <span class=\"rules\"></span>\n\
                 </div>\n</div>\n</td>\n\
                 <td class=\"asset_processors_cell\" data-assignment-id=\"final-grade\" data-submission-id=\"\" data-assignment-name=\"{total_label}\"></td>\n\
                 <td class=\"details\">\n<span class=\"possible points_possible\"></span>\n</td>\n<td></td>\n\
                 </tr>\n\
                 <tr id=\"final_grade_info_final-grade\" class=\"comments \" style=\"display: none;\">\n</tr>\n\
                 <tr id=\"grade_info_final-grade\" class=\"comments grade_details \" style=\"display: none;\">\n</td>\n</tr>\n\
                 <tr id=\"rubric_final-grade\" class=\"rubric_assessments \" style=\"display: none;\">\n</tr>\n"
            ));
        }
        out.push_str("</table>\n");
    }

    out.push_str("<div id=\"GradeSummarySubmissionCommentsTray\"></div>\n</div>\n");
    if any_hidden_published {
        out.push_str("<small><i class=\"icon-off\" role=\"presentation\"></i>Your instructor has not posted the grade. While your instructor has not posted the grade, grade and comment information is unavailable.</small>\n");
    }
    let tw_str = if is_weighted {
        format!("{total_weight}")
    } else {
        "0".to_string()
    };
    let enter_score_title = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.titles.enter_score", "Enter a score to test", &[]));
    let revert_score_title = html_escape(&crate::i18n::t(l, "gradebooks.grade_summary.titles.revert_score", "Revert to original score", &[]));
    out.push_str(&format!(
        "<div id=\"total_groups_weight\" style=\"display: none;\">{tw_str}</div>\n\
         {RUBRIC_CRITERION_DIALOG}\n\
         <input type=\"text\" style=\"width: 40px; display: none;\" id=\"grade_entry\" title=\"{enter_score_title}\"/>\n\
         <a href=\"#\" id=\"revert_score_template\" class=\"revert_score_link\" title=\"{revert_score_title}\"><i class=\"icon-reply-2\"></i></a>\n\
         <a href=\"/courses/{cid}/assignments/%7B%7B%20assignment_id%20%7D%7D/submissions/{sid}\" class=\"update_submission_url\" style=\"display: none;\">&nbsp;</a>\n\
         </div>"
    ));

    (out, needs_progress_pill)
}

/// Ruby `Float#to_s` for the graph's pixel positions.
fn ruby_float(x: f64) -> String {
    if x == 0.0 {
        return "0.0".into();
    }
    if x.is_finite() && (1e-4..1e16).contains(&x.abs()) {
        return format!("{x:?}");
    }
    let s = format!("{x:e}");
    match s.split_once('e') {
        Some((m, e)) => {
            let m = if m.contains('.') { m.to_string() } else { format!("{m}.0") };
            let e = match e.strip_prefix('-') {
                Some(n) => format!("-{n:0>2}"),
                None => format!("+{e:0>2}"),
            };
            format!("{m}e{e}")
        }
        None => s,
    }
}

/// `I18n.n(x)` (`number_to_delimited`); `nil` renders as nothing.
fn n_delimited(v: Option<NumOrFloat>) -> String {
    let s = match v {
        None => return String::new(),
        Some(NumOrFloat::Int(i)) => i.to_string(),
        Some(NumOrFloat::Float(f)) => ruby_float(f),
    };
    let (sign, rest) = s.strip_prefix('-').map_or(("", s.as_str()), |r| ("-", r));
    let (int, frac) = rest.split_once('.').map_or((rest, None), |(i, f)| (i, Some(f)));
    if int.contains('e') || int.len() <= 3 {
        return s;
    }
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

#[derive(Clone, Copy)]
enum NumOrFloat {
    Int(i64),
    Float(f64),
}

/// `round_if_whole`: a whole `Float` becomes an `Integer`.
fn if_whole(v: Option<f64>) -> Option<NumOrFloat> {
    v.map(|f| {
        if f.is_finite() && f.trunc() == f && f.abs() < 9e15 {
            NumOrFloat::Int(f as i64)
        } else {
            NumOrFloat::Float(f)
        }
    })
}

/// The score details row (`grade_summary.html.erb`) with
/// `GradeSummaryGraph`; an admin can see it with no statistics row, when
/// every value is `nil`.
fn render_score_details_td(
    a: &GradeSummaryAssignmentRow,
    sub: Option<&GradeSummarySubmissionRow>,
    st: Option<&GradeSummaryStatRow>,
    fake_student: bool,
    enhanced_stats: bool,
) -> String {
    let mut out = format!(
        "<td colspan=\"6\" style=\"padding-bottom: 20px;\">\n\
         <table id=\"score_details_{}\" class=\"ic-Table ic-Table--condensed score_details_table\">\n\
         <thead>\n<tr>\n<th colspan=\"5\">\nScore Details\n</th>\n\
         <th>\n<a href=\"#\" data-aria=\"grade_info_{}\" aria-label=\"Close score details\" class=\"screenreader-toggle pull-right\">Close</a>\n</th>\n</tr>\n</thead>\n\
         <tbody>\n<tr>\n",
        a.id, a.id
    );
    if fake_student {
        out.push_str("<td colspan=\"6\">\nTest Student scores are not included in grade statistics.\n</td>\n");
    } else {
        // `grade_distribution`: each stat `&.to_f&.round(2)`
        let r2 = |v: Option<f64>| v.map(|x| canvas_db::grade_calculator::ruby_round(x, 2));
        let (high, low, mean, median, low_q, high_q) = match st {
            Some(st) => (
                r2(st.maximum),
                r2(st.minimum),
                r2(st.mean),
                r2(st.median),
                r2(st.lower_q),
                r2(st.upper_q),
            ),
            None => (None, None, None, None, None, None),
        };
        let show_adv = enhanced_stats && median.is_some();
        let stat = |v: Option<f64>| n_delimited(if_whole(v));
        out.push_str(&format!("<td>\nMean: {}\n", stat(mean)));
        if show_adv {
            out.push_str(&format!("<br/>\nMedian: {}\n", stat(median)));
        }
        out.push_str(&format!("</td>\n<td>\nHigh: {}\n", stat(high)));
        if show_adv {
            out.push_str(&format!("<br/>\nUpper Quartile: {}\n", stat(high_q)));
        }
        out.push_str(&format!("</td>\n<td>\nLow: {}\n", stat(low)));
        if show_adv {
            out.push_str(&format!("<br/>\nLower Quartile: {}\n", stat(low_q)));
        }
        out.push_str("</td>\n");
        let deduction = sub.and_then(|s| s.points_deducted).filter(|&d| d > 0.0);
        if let Some(d) = deduction {
            let entered = sub.and_then(|s| s.score).unwrap_or(0.0) + d;
            out.push_str(&format!(
                "<td>\nScore: {}\n</td>\n<td>\nLate Penalty:\n<span class=\"error\">\n{}\n</span>\n</td>\n",
                ruby_round_if_whole(entered),
                ruby_round_if_whole(-d)
            ));
        }
        let colspan = if deduction.is_some() { 1 } else { 3 };
        // `GradeSummaryGraph`; `legacy` unless advanced statistics show
        let pp = a.points_possible.unwrap_or(0.0);
        let legacy = !show_adv;
        let px = |v: Option<f64>| v.unwrap_or(0.0) / pp * 150.0;
        let low_pos = px(if legacy { Some(0.0) } else { low });
        let lq_pos = px(if legacy { low } else { low_q });
        let uq_pos = px(if legacy { high } else { high_q });
        let med_pos = px(if legacy { mean } else { median });
        let high_pos = px(if legacy { Some(pp) } else { high });
        let fl = |v: Option<f64>| n_delimited(v.map(NumOrFloat::Float));
        let title = if legacy {
            format!("Mean {}, High {}, Low {}", fl(mean), fl(high), fl(low))
        } else {
            format!("Median {}, High {}, Low {}", fl(median), fl(high), fl(low))
        };
        let (low_pos, lq_pos, uq_pos, high_pos, med_pos, width) = (
            ruby_float(low_pos),
            ruby_float(lq_pos),
            ruby_float(uq_pos),
            ruby_float(high_pos),
            ruby_float(med_pos),
            ruby_float(uq_pos - lq_pos),
        );
        out.push_str(&format!(
            "<td colspan=\"{colspan}\">\n<svg viewBox=\"-1 0 160 30\" xmlns=\"http://www.w3.org/2000/svg\" style=\"cursor: pointer; float: right; height: 30px; margin-left: 20px; width: 161px; position: relative; margin-right: 30px;\" aria-hidden=\"true\">\n\
             <title>{title}</title>\n\
             <line class=\"zero\" x1=\"0\" y1=\"3\" x2=\"0\" y2=\"27\" stroke=\"#556572\" />\n\
             <line class=\"possible\" x1=\"150.0\" y1=\"3\" x2=\"150.0\" y2=\"27\" stroke=\"#556572\" />\n\
             <line class=\"min\" x1=\"{low_pos}\" y1=\"6\" x2=\"{low_pos}\" y2=\"24\" stroke=\"#556572\" stroke-width=\"2\" />\n\
             <line class=\"bottomQ\" x1=\"{low_pos}\" y1=\"15\" x2=\"{lq_pos}\" y2=\"15\" stroke=\"#556572\" stroke-width=\"2\" />\n\
             <line class=\"topQ\" x1=\"{uq_pos}\" y1=\"15\" x2=\"{high_pos}\" y2=\"15\" stroke=\"#556572\" stroke-width=\"2\" />\n\
             <line class=\"max\" x1=\"{high_pos}\" y1=\"6\" x2=\"{high_pos}\" y2=\"24\" stroke=\"#556572\" stroke-width=\"2\" />\n\
             <rect class=\"mid50\" x=\"{lq_pos}\" y=\"3\" width=\"{width}\" height=\"24\" stroke=\"#556572\" stroke-width=\"2\" rx=\"3\" fill=\"none\" />\n\
             <line class=\"median\" x1=\"{med_pos}\" y1=\"3\" x2=\"{med_pos}\" y2=\"27\" stroke=\"#556572\" stroke-width=\"2\" />\n",
        ));
        if let Some(sc) = sub.and_then(|s| s.score) {
            out.push_str(&format!(
                "<rect class=\"myScore\" x=\"{}\" y=\"8\" width=\"14\" height=\"14\" stroke=\"#224488\" stroke-width=\"2\" rx=\"3\" fill=\"#aabbdd\">\n\
                 <title>Your Score: {} out of {}</title>\n</rect>\n",
                ruby_float(px(Some(sc)) - 7.0),
                n_delimited(Some(NumOrFloat::Float(sc))),
                n_delimited(if_whole(a.points_possible))
            ));
        }
        out.push_str("</svg>\n</td>\n");
    }
    // the outer `<td>` is left open, as the template leaves it
    out.push_str("</tr>\n</tbody>\n</table>\n");
    out
}

const RUBRIC_CRITERION_DIALOG: &str = r#"<div id="rubric_long_description_dialog" style="display: none;">
  <div class="editing">
    <form id="edit_criterion_form" class="no-margin-bottom">
      <div>
        <label class="rating_form_label">Description
          <textarea class="description" rows="1" name="description"></textarea>
        </label>
        <i class="icon-warning icon-Solid description_error_message" aria-hidden="true" style="color: red; display: none"> Please include a description </i>
      </div>
      <div>
        <label class="rating_form_label">Long Description
          <textarea class="long_description" rows="4" name="long_description"></textarea>
        </label>
      </div>
      <div class="button-container">
        <button type="button" class="btn btn button-secondary cancel_button">Cancel</button>
        <button type="button" class="btn save_button btn-primary">Update Criterion</button>
      </div>
    </form>
  </div>
  <div class="displaying">
    <div class="long_description">
    </div>
  </div>
</div>
<div id="rubric_criterion_comments_dialog" style="display: none;">
  <div class="criterion_description" style="border-bottom: 1px solid #ccc; padding: 5px 0; font-size: 1.2em; font-weight: bold; margin-bottom: 5px;" tabindex="-1" ></div>
  <div class="editing">
    <label for="criterion_comments_textarea"> Additional Comments: </label>
    <textarea id="criterion_comments_textarea" class="criterion_comments" name="criterion_comments" style="width: 370px;"></textarea>
    <div class="button-container">
      <button type="button" class="btn btn button-secondary cancel_button">Cancel</button>
      <button type="button" class="btn save_button">Update Comments</button>
    </div>
  </div>
  <div class="displaying"> Additional Comments: <div class="criterion_comments" style="margin-top: 10px;">
    </div>
  </div>
</div>
<div id="rubric_rating_dialog" style="display: none;">
  <div class="description" style="border-bottom: 1px solid #ccc; padding: 5px 0; font-size: 1.2em; font-weight: bold; margin-bottom: 5px;">
    <span id="edit_rating_form_criterion_description"></span>
  </div>
  <div class="editing">
    <form id="edit_rating_form" class="no-margin-bottom">
      <div class="toggle_for_hide_points">
        <div><label id='rating_form_score_label' class="rating_form_label">Rating Score</label></div>
        <span id='rating_form_max_score_label' hidden>Rating max score</span>
        <input id="points" aria-labelledby="rating_form_score_label" type="text" size="2" name="points" class="no-margin-bottom span1" />
        <span class="range_rating">to > <input aria-label="Rating min score" type="text" size="2" name="min_points" class="no-margin-bottom span1 min_points" placeholder="min"/>
        </span>pts
      </div>
      <div>
        <label for="rating_form_title" class="rating_form_label">Rating Title</label>
        <input id="rating_form_title" type="text" class="rating_description" style="width: 90%;" name="description"/>
        <i class="icon-warning icon-Solid description_error_message" aria-hidden="true" style="color: red; display: none"> Please include a rating title </i>
      </div>
      <div>
        <label for="rating_form_description" class="rating_form_label">Rating Description</label>
        <textarea id="rating_form_description" rows="4" style="width: 90%;" class="rating_long_description" name="rating_long_description" form="edit_rating_form"></textarea>
      </div>
      <div class="button-container">
        <button type="button" class="btn button-secondary cancel_button">Cancel</button>
        <button type="button" class="btn btn-primary save_button ok_button">Update Rating</button>
      </div>
    </form>
  </div>
</div>"#;

#[derive(Clone)]
struct VisibleRubricAssessment {
    row: GradeSummaryRubricAssessmentRow,
    assessor_name: String,
    can_read_assessor: bool,
    use_for_grading: bool,
    strip_points: bool,
}

fn make_visible_rubric_assessment(
    ra: &GradeSummaryRubricAssessmentRow,
    a: &GradeSummaryAssignmentRow,
    assoc: &GradeSummaryRubricAssociationRow,
    me: i64,
    can_view_all_grades: bool,
    hide_assessor: bool,
    strip_points: bool,
) -> VisibleRubricAssessment {
    let assessor_name = if hide_assessor {
        "Unknown User".to_string()
    } else {
        ra.assessor_short_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| ra.assessor_name.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("Unknown User")
            .to_string()
    };
    let can_read_assessor = if ra.assessor_id == me {
        true
    } else if !a.grader_names_visible_to_final_grader {
        false
    } else if ra.assessment_type.as_deref() == Some("grading") {
        true
    } else if !a.anonymous_peer_reviews.unwrap_or(false) {
        true
    } else {
        can_view_all_grades
    };
    VisibleRubricAssessment {
        row: ra.clone(),
        assessor_name,
        can_read_assessor,
        use_for_grading: assoc.use_for_grading.unwrap_or(false),
        strip_points,
    }
}

fn decode_rubric_yaml(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Value::Array(vec![]));
    };
    let doc = crate::api::raised::yaml(s)?;
    yaml_to_json_rubric(&doc)
}

fn yaml_to_json_rubric(v: &Yaml) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

fn rubric_assoc_as_json(
    assoc: &GradeSummaryRubricAssociationRow,
    rqd: bool,
) -> Result<Value, Fallback> {
    let mut m = match serde_json::from_str::<Value>(&assoc.row_json) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for key in ["created_at", "updated_at"] {
        if let Some(Value::String(s)) = m.get(key) {
            if let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S"))
            {
                m.insert(key.into(), json!(crate::api::json::time(t.and_utc())));
            }
        }
    }
    if let Some(Value::String(s)) = m.get("summary_data") {
        let doc = crate::api::raised::yaml(s)?;
        m.insert("summary_data".into(), yaml_to_json_rubric(&doc)?);
    }
    let hide_points = rqd || assoc.hide_points.unwrap_or(false);
    m.insert("hide_points".into(), json!(hide_points));
    Ok(Value::Object(m))
}

fn serialize_grade_summary_rubric_assessment(
    vis: &VisibleRubricAssessment,
    assoc: &GradeSummaryRubricAssociationRow,
    rqd: bool,
) -> Result<Value, Fallback> {
    let ra = &vis.row;
    let mut data = decode_rubric_yaml(ra.data.as_deref())?;
    let score = if vis.strip_points {
        if let Value::Array(ref mut items) = data {
            for item in items.iter_mut() {
                if let Value::Object(obj) = item {
                    obj.remove("points");
                }
            }
        }
        Value::Null
    } else {
        ra.score
            .map(|s| json!((s * 10000.0).round() / 10000.0))
            .unwrap_or(Value::Null)
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(ra.id));
    m.insert("rubric_id".into(), json!(ra.rubric_id));
    m.insert("rubric_association_id".into(), json!(ra.rubric_association_id));
    m.insert("score".into(), score);
    m.insert("artifact_type".into(), json!(ra.artifact_type));
    m.insert("artifact_id".into(), json!(ra.artifact_id));
    m.insert("artifact_attempt".into(), json!(ra.artifact_attempt));
    m.insert("assessment_type".into(), json!(ra.assessment_type));
    m.insert("assessor_id".into(), json!(ra.assessor_id));
    m.insert("data".into(), data);
    m.insert("rubric_association".into(), rubric_assoc_as_json(assoc, rqd)?);
    Ok(Value::Object(m))
}

fn serialize_grade_summary_rubric(r: &GradeSummaryRubricRow) -> Result<Value, Fallback> {
    let data = decode_rubric_yaml(r.data.as_deref())?;
    let mut m = Map::new();
    m.insert("id".into(), json!(r.id));
    m.insert("title".into(), json!(r.title));
    m.insert("context_id".into(), json!(r.context_id));
    m.insert("context_type".into(), json!(r.context_type));
    m.insert("points_possible".into(), json!(r.points_possible));
    m.insert("reusable".into(), json!(r.reusable));
    m.insert("public".into(), json!(r.public));
    m.insert("read_only".into(), json!(r.read_only));
    m.insert("free_form_criterion_comments".into(), json!(r.free_form_criterion_comments));
    m.insert("hide_score_total".into(), json!(r.hide_score_total));
    m.insert("data".into(), data.clone());
    m.insert("rating_order".into(), json!(r.rating_order));
    m.insert("button_display".into(), json!(r.button_display));
    m.insert("criteria".into(), data);
    Ok(Value::Object(m))
}

#[allow(clippy::too_many_arguments)]
fn render_grade_summary_plagiarism_html(
    cid: i64,
    aid: i64,
    sid: i64,
    sub: &GradeSummarySubmissionRow,
    orig_reports: &[canvas_db::speedgrader_rows::SgOriginalityRow],
    presenter_turnitin_enabled: bool,
    new_gb_plagiarism_icon: bool,
    elevated: bool,
    scheme: &str,
) -> String {
    let is_text_entry = sub.submission_type.as_deref() == Some("online_text_entry");
    let is_online_upload = sub.submission_type.as_deref() == Some("online_upload");
    let has_orig = !orig_reports.is_empty();

    // Parse legacy turnitin_data YAML if present
    let tii_yaml = sub
        .turnitin_data
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| canvas_core::yaml::decode(s).ok());
    let tii_map = match tii_yaml {
        Some(Yaml::Hash(m) | Yaml::HashWithIndifferentAccess(m)) => Some(m),
        _ => None,
    };

    let att_ids: Vec<i64> = sub
        .attachment_ids
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .filter_map(|p| p.trim().parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default();

    let file_att_id: Option<i64> = att_ids.iter().copied().find(|att_id| {
        orig_reports.iter().any(|o| o.attachment_id == Some(*att_id))
            || tii_map.as_ref().is_some_and(|m| {
                let key = format!("attachment_{att_id}");
                m.iter().any(|(k, _)| matches!(k, Yaml::Str(ks) | Yaml::Symbol(ks) if ks == &key))
            })
    });

    struct PlagEntry {
        state: String,
        status: String,
        similarity_score: Option<f64>,
        error_message: Option<String>,
    }

    let lookup_tii = |key: &str| -> Option<PlagEntry> {
        let m = tii_map.as_ref()?;
        let val = m.iter().find_map(|(k, v)| match k {
            Yaml::Str(ks) | Yaml::Symbol(ks) if ks == key => Some(v),
            _ => None,
        })?;
        let (Yaml::Hash(inner) | Yaml::HashWithIndifferentAccess(inner)) = val else {
            return None;
        };
        let get_str = |name: &str| -> Option<String> {
            inner.iter().find_map(|(k, v)| match (k, v) {
                (Yaml::Str(ks) | Yaml::Symbol(ks), Yaml::Str(vs) | Yaml::Symbol(vs)) if ks == name => {
                    Some(vs.clone())
                }
                _ => None,
            })
        };
        let get_f64 = |name: &str| -> Option<f64> {
            inner.iter().find_map(|(k, v)| match (k, v) {
                (Yaml::Str(ks) | Yaml::Symbol(ks), Yaml::Float(f)) if ks == name => Some(*f),
                (Yaml::Str(ks) | Yaml::Symbol(ks), Yaml::Int(n)) if ks == name => Some(*n as f64),
                _ => None,
            })
        };
        let state = get_str("state")?;
        let status = get_str("status").unwrap_or_else(|| {
            if state == "pending" {
                "pending".into()
            } else if state == "error" || state == "failure" {
                "error".into()
            } else {
                "scored".into()
            }
        });
        Some(PlagEntry {
            state,
            status,
            similarity_score: get_f64("similarity_score"),
            error_message: get_str("error_message"),
        })
    };

    let orig_entry = |o: &canvas_db::speedgrader_rows::SgOriginalityRow| -> PlagEntry {
        let (state, status) = if o.error_message.as_deref().is_some_and(|e| !e.is_empty())
            || o.workflow_state == "error"
        {
            ("error".to_string(), "error".to_string())
        } else if let Some(sc) = o.originality_score {
            let st = if sc >= 75.0 {
                "red"
            } else if sc >= 50.0 {
                "orange"
            } else if sc >= 25.0 {
                "yellow"
            } else if sc > 0.0 {
                "green"
            } else {
                "blue"
            };
            (st.to_string(), "scored".to_string())
        } else {
            ("pending".to_string(), "pending".to_string())
        };
        PlagEntry {
            state,
            status,
            similarity_score: o.originality_score,
            error_message: o.error_message.clone(),
        }
    };

    let plag: Option<PlagEntry> = if is_text_entry {
        orig_reports
            .iter()
            .find(|o| o.attachment_id.is_none())
            .map(orig_entry)
            .or_else(|| lookup_tii(&format!("submission_{}", sub.id)))
    } else if is_online_upload {
        if let Some(fid) = file_att_id {
            orig_reports
                .iter()
                .find(|o| o.attachment_id == Some(fid))
                .map(orig_entry)
                .or_else(|| lookup_tii(&format!("attachment_{fid}")))
        } else {
            None
        }
    } else {
        None
    };

    if !(presenter_turnitin_enabled || has_orig || plag.is_some()) {
        return String::new();
    }

    let can_view = elevated || has_orig || plag.is_some();
    if !can_view {
        return String::new();
    }

    let mut anchor_title = "Similarity score -- more information".to_string();
    let mut alt_text = "See Turnitin results".to_string();
    let url = if is_text_entry && !has_orig {
        Some(format!(
            "/courses/{cid}/assignments/{aid}/submissions/{sid}/turnitin/submission_{}",
            sub.id
        ))
    } else if has_orig && plag.is_some() {
        let asset_string = file_att_id
            .map(|id| format!("attachment_{id}"))
            .unwrap_or_else(|| format!("submission_{}", sub.id));
        let attempt_qs = sub.attempt.map(|a| format!("?attempt={a}")).unwrap_or_default();
        if let Some(ref em) = plag.as_ref().and_then(|p| p.error_message.as_deref()).filter(|s| !s.is_empty()) {
            anchor_title = (*em).to_string();
            alt_text = (*em).to_string();
        } else {
            anchor_title = "Originality Report".to_string();
            alt_text = "Originality Report".to_string();
        }
        Some(format!(
            "/courses/{cid}/assignments/{aid}/submissions/{sid}/originality_report/{asset_string}{attempt_qs}"
        ))
    } else if is_online_upload {
        file_att_id.map(|fid| {
            format!("/courses/{cid}/assignments/{aid}/submissions/{sid}/turnitin/attachment_{fid}")
        })
    } else {
        None
    };

    let Some(url) = url else {
        return String::new();
    };

    if let Some(ref p) = plag {
        if new_gb_plagiarism_icon {
            let score = if p.status == "scored" {
                p.similarity_score
            } else {
                None
            };
            let icon_class = match p.status.as_str() {
                "error" => Some("icon-warning"),
                "pending" => Some("icon-clock"),
                "scored" => score.map(|sc| {
                    if sc > 60.0 {
                        "icon-empty icon-Solid"
                    } else if sc > 20.0 {
                        "icon-oval-half icon-Solid"
                    } else {
                        "icon-certified icon-Solid"
                    }
                }),
                _ => None,
            };
            if let Some(ic) = icon_class {
                let mut h = format!(
                    "<a class=\"turnitin_score_container tooltip\" href=\"{}\" title=\"{}\">\n  <i class=\"{ic}\"></i>",
                    html_escape(&url),
                    html_escape(&anchor_title),
                );
                if let Some(sc) = score {
                    h.push_str(&format!(
                        "\n  <span class=\"turnitin_similarity_score\">{sc:.1}%</span>"
                    ));
                }
                h.push_str("\n</a>\n");
                return h;
            }
            return String::new();
        }
        let img_key = format!("images/turnitin_{}_score.png", p.state);
        let img_src = page::assets::get()
            .ok()
            .and_then(|a| a.url_for_tag(scheme, &img_key))
            .unwrap_or_else(|| format!("/{img_key}"));
        format!(
            "<a title=\"{}\" href=\"{}\" style=\"\" target=\"_blank\" data-tooltip=\"left\">\n  <img alt=\"{}\" src=\"{}\" />\n</a>\n",
            html_escape(&anchor_title),
            html_escape(&url),
            html_escape(&alt_text),
            html_escape(&img_src),
        )
    } else {
        let blank_src = page::assets::get()
            .ok()
            .and_then(|a| a.url_for_tag(scheme, "images/blank.png"))
            .unwrap_or_else(|| "/images/blank.png".to_string());
        format!(
            "<a title=\"{}\" href=\"{}\" style=\"visibility: hidden;\" target=\"_blank\" data-tooltip=\"left\">\n  <img alt=\"\" src=\"{}\" />\n</a>\n",
            html_escape(&anchor_title),
            html_escape(&url),
            html_escape(&blank_src),
        )
    }
}
