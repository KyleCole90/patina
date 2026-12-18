//! GradebookImporter prepares the reconciliation preview. It never posts grades.
use super::{
    Call, Env, JobError, R,
    csv::{self, Row},
};
use canvas_db::{feature_flags::ContextRef, gradebook_rows, modules_rows, quizzes_store as quizzes};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_jobs::progress;
use canvas_policy::{
    Policy,
    facts::Settings,
    ids::{AccountId, CourseId, UserId},
    load::{Scope as PolicyScope, load as load_policy},
};
use canvas_web_core::{
    policy_flags::PolicyFlags,
    routes::quizzes::common::date_in_closed_grading_period,
};
use canvas_web_grading::routes::gradebook::grading_scope;
use chrono::NaiveDateTime;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

fn cell(row: &Row, col: usize) -> Option<&str> {
    row.get(col)?.as_deref()
}
fn header(headers: &Row, title: &str) -> Option<usize> {
    headers.iter().position(|h| h.as_deref() == Some(title))
}
fn normalize(s: &str) -> String {
    let trimmed = s.trim();
    let numeric = trimmed.trim_end_matches('%').trim();
    if numeric.is_empty()
        || !numeric
            .trim_start_matches('-')
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == '.')
    {
        return trimmed.into();
    }
    let mut value = match numeric.rsplit_once([',', '.']) {
        Some((whole, part)) => format!("{}.{part}", whole.replace([',', '.'], "")),
        None => numeric.to_owned(),
    };
    if trimmed.ends_with('%') {
        value.push('%')
    }
    value
}
fn same(new: &str, old: &str) -> bool {
    if new == old || (["", "-"].contains(&new) && ["", "-"].contains(&old)) {
        return true;
    }
    matches!((new.parse::<f64>(),old.parse::<f64>()),(Ok(a),Ok(b)) if (a*100.0).round()==(b*100.0).round())
}

fn decimal_comma_to_period(field: &str) -> String {
    let normalize_number = |value: &str| -> String {
        let mut parts: Vec<&str> = value.split([',', '.']).collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let Some(last) = parts.pop() else {
            return String::new();
        };
        if parts.is_empty() {
            last.to_owned()
        } else {
            format!("{}.{last}", parts.concat())
        }
    };
    let normalized = field.replace(['\u{00A0}', '\u{202F}', '\u{2007}'], " ");
    let trimmed = normalized.trim();
    if let Some(prefix) = trimmed.strip_suffix('%') {
        let num = prefix.trim_end();
        let digits = num.strip_prefix('-').unwrap_or(num);
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.')
        {
            return normalize_number(&format!("{num}%"));
        }
    }
    let raw_num = field.strip_suffix('%').unwrap_or(field);
    let raw_digits = raw_num.strip_prefix('-').unwrap_or(raw_num);
    if !raw_digits.is_empty()
        && raw_digits
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == '.')
    {
        return normalize_number(field);
    }
    field.to_owned()
}

fn parse_override_column(
    prefix: &str,
    title: &str,
    gp_rows: &[gradebook_rows::GradingPeriodRow],
) -> Option<Option<i64>> {
    let rest = title.strip_prefix(prefix)?;
    if rest.is_empty() {
        return Some(None);
    }
    let trimmed = rest.trim_start();
    let inner = trimmed.strip_prefix('(')?.strip_suffix(')')?;
    if inner.contains('\n') {
        return None;
    }
    if inner.trim().is_empty() {
        return Some(None);
    }
    gp_rows
        .iter()
        .find(|p| p.title.as_deref() == Some(inner))
        .map(|p| Some(p.id))
}

fn no_override_score(value: Option<&str>) -> bool {
    match value {
        None => true,
        Some(s) => s.trim().is_empty() || s == "-",
    }
}

fn same_override_score(new: Option<&str>, current: Option<&str>) -> bool {
    if new == current {
        return true;
    }
    if no_override_score(new) && no_override_score(current) {
        return true;
    }
    let (Some(n), Some(c)) = (new, current) else {
        return false;
    };
    if n.trim().is_empty() || c.trim().is_empty() {
        return false;
    }
    matches!((n.parse::<f64>(), c.parse::<f64>()), (Ok(a), Ok(b)) if (a * 100.0).round() == (b * 100.0).round())
}

#[derive(Clone, Serialize)]
struct OverrideScoreChange {
    grading_period_id: Option<i64>,
    student_id: i64,
    current_score: Option<String>,
    new_score: Option<String>,
}

#[derive(Clone, Serialize)]
struct OverrideStatusChange {
    grading_period_id: Option<i64>,
    student_id: i64,
    current_grade_status: Option<String>,
    new_grade_status: Option<String>,
}

async fn flag_enabled(fenv: &FlagEnv<'_>, target: ContextRef, flag: &str) -> Result<bool, JobError> {
    let Some(t) = Target::load(fenv, target)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?
    else {
        return Ok(false);
    };
    fenv.feature_enabled(&t, flag)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))
}

async fn grading_period_permissions(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    gp_group: Option<&gradebook_rows::GradingPeriodGroupRow>,
    root_account_id: i64,
    site_admin_id: Option<i64>,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(bool, bool, bool), JobError> {
    let Some(g) = gp_group else {
        return Ok((false, false, false));
    };
    let root_id = g.root_account_id.or(g.account_id).unwrap_or(root_account_id);
    let mut accounts = vec![AccountId(root_id)];
    if let Some(sa) = site_admin_id {
        accounts.push(AccountId(sa));
    }
    let facts = load_policy(
        pool,
        &PolicyScope {
            users: vec![UserId(user_id)],
            accounts,
            courses: g.course_id.into_iter().map(CourseId).collect(),
        },
    )
    .await?;
    let mut pf = PolicyFlags::new(fenv.registry);
    let me = Some(UserId(user_id));
    let associated = facts
        .user_accounts
        .iter()
        .any(|(u, a, _)| *u == UserId(user_id) && *a == AccountId(root_id));
    let acct_manage = match facts.accounts.get(&AccountId(root_id)) {
        Some(acct) => pf
            .settle(fenv, |f| Policy::new(&facts, f, now).grants(acct, me, "manage"))
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?,
        None => false,
    };
    if let Some(cid) = g.course_id {
        let Some(course_fact) = facts.courses.get(&CourseId(cid)) else {
            return Ok((associated, acct_manage, false));
        };
        let c_read = pf
            .settle(fenv, |f| Policy::new(&facts, f, now).grants(course_fact, me, "read"))
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        let c_manage = pf
            .settle(fenv, |f| Policy::new(&facts, f, now).grants(course_fact, me, "manage"))
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        Ok((c_read || associated, acct_manage, c_manage))
    } else {
        let acct_read = match facts.accounts.get(&AccountId(root_id)) {
            Some(acct) => pf
                .settle(fenv, |f| Policy::new(&facts, f, now).grants(acct, me, "read"))
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?,
            None => false,
        };
        Ok((acct_read || associated, acct_manage, acct_manage))
    }
}

fn grading_periods_as_json(
    gp_rows: &[gradebook_rows::GradingPeriodRow],
    selected_ids: &HashSet<i64>,
    last_gp_id: Option<i64>,
    perms: (bool, bool, bool),
    now: NaiveDateTime,
) -> Vec<Value> {
    let (can_read, can_create, can_update_delete) = perms;
    let t = |dt: NaiveDateTime| canvas_web_core::api::json::time(dt.and_utc());
    gp_rows
        .iter()
        .filter(|p| selected_ids.contains(&p.id))
        .map(|p| {
            let close = p.close_date.unwrap_or(p.end_date);
            json!({
                "id": p.id,
                "title": p.title,
                "start_date": t(p.start_date),
                "end_date": t(p.end_date),
                "close_date": t(close),
                "weight": p.weight,
                "is_last": last_gp_id == Some(p.id),
                "is_closed": now > close,
                "permissions": {
                    "read": can_read,
                    "create": can_create,
                    "update": can_update_delete,
                    "delete": can_update_delete,
                },
            })
        })
        .collect()
}

#[derive(Clone)]
struct Assignment {
    id: i64,
    title: String,
    points: Option<f64>,
    kind: Option<String>,
    anonymous: bool,
    checkpoints: bool,
}
impl Assignment {
    fn preview(&self, listed: bool) -> Value {
        json!({"id":self.id,"previous_id":(listed&&self.id>0).then_some(self.id),"title":self.title,"points_possible":self.points,"grading_type":self.kind})
    }
}
struct Column {
    index: usize,
    assignment: Assignment,
    changed: bool,
    readonly: bool,
    visible: HashSet<i64>,
}
fn student(id: i64, name: &str, sortable: &str, listed: bool) -> Value {
    json!({"last_name_first":sortable,"name":name,"previous_id":(listed&&id>0).then_some(id),"id":id,"submissions":null,"custom_column_data":null})
}

async fn invalid(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let mut conn = env.pool.acquire().await?;
    progress::set_message(&mut conn, id, "Invalid header row", env.now()).await?;
    progress::fire(&mut conn, id, progress::Event::Fail, env.now()).await?;
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [
        R::ActiveRecord { id: p, class: pc },
        R::ActiveRecord {
            id: upload,
            class: gc,
        },
        R::ActiveRecord {
            id: user,
            class: uc,
        },
        R::ActiveRecord {
            id: file,
            class: ac,
        },
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Missing gradebook upload"));
    };
    if pc != "Progress" || gc != "GradebookUpload" || uc != "User" || ac != "Attachment" {
        return Err(JobError::new("Invalid gradebook upload"));
    }
    let pool = env.pool;
    let course: i64 = sqlx::query_scalar(
        "SELECT course_id FROM gradebook_uploads WHERE id=$1 AND progress_id=$2 AND user_id=$3",
    )
    .bind(upload)
    .bind(p)
    .bind(user)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| JobError::not_found("GradebookUpload"))?;
    // `rescue CSV::MalformedCSVError => e`: report at :info, then
    // `raise Delayed::RetriableError, "Gradebook import did not parse cleanly"`.
    let input = csv::gradebook(env, *file).await.map_err(|e| {
        if e.class == "CSV::MalformedCSVError" {
            JobError::retriable("Gradebook import did not parse cleanly").caused_by(&e)
        } else {
            e
        }
    })?;
    let Some((head, rows)) = input.split_first() else {
        return invalid(env, *p).await;
    };
    let split = cell(head, 0).is_some_and(|s| s.contains("LastName"))
        && cell(head, 1).is_some_and(|s| s.contains("FirstName"));
    let id_col = if split { 2 } else { 1 };
    let Some(section) = header(head, "Section") else {
        return invalid(env, *p).await;
    };
    if (!split && !cell(head, 0).is_some_and(|s| s.contains("Student")))
        || !cell(head, id_col).is_some_and(|s| s.contains("ID"))
        || section <= id_col
        || head.len() <= section + 1
    {
        return invalid(env, *p).await;
    }
    let app = super::super::app();
    let scope = grading_scope(app, env, course, *user, true).await?;
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let fenv = FlagEnv {
        pool,
        registry: &app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(scope.course.root_account_id),
        local: app.test_mode,
    };
    let course_settings = Settings::parse(scope.course.settings.as_deref());
    let allow_override_scores = flag_enabled(&fenv, ContextRef::Course(course), "final_grades_override").await?
        && course_settings
            .get("allow_final_grade_override")
            .is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"));
    let allow_override_statuses = allow_override_scores
        && match site_admin {
            Some(sa) => flag_enabled(&fenv, ContextRef::Account(sa), "custom_gradebook_statuses").await?,
            None => false,
        };
    let (gp_group, gp_rows) =
        gradebook_rows::course_grading_periods(pool, course, scope.course.enrollment_term_id).await?;
    let override_score_cols: Vec<(Option<i64>, usize)> = head
        .iter()
        .enumerate()
        .filter_map(|(i, h)| Some((parse_override_column("Override Score", h.as_deref()?, &gp_rows)?, i)))
        .collect();
    let override_status_cols: Vec<(Option<i64>, usize)> = head
        .iter()
        .enumerate()
        .filter_map(|(i, h)| Some((parse_override_column("Override Status", h.as_deref()?, &gp_rows)?, i)))
        .collect();
    let periods = if !scope.admin && quizzes::course_has_grading_periods(pool, course).await? {
        quizzes::course_grading_periods(pool, course).await?
    } else {
        vec![]
    };
    let closed =
        |date: Option<NaiveDateTime>| date_in_closed_grading_period(date, &periods, env.now());
    let custom:Vec<(i64,String,bool)>=sqlx::query_as("SELECT id,title,COALESCE(read_only,false) FROM custom_gradebook_columns WHERE course_id=$1 AND workflow_state='active' ORDER BY position,id").bind(course).fetch_all(pool).await?;
    let existing:Vec<(i64,String,Option<f64>,Option<String>,bool,bool)>=sqlx::query_as("SELECT a.id,a.title,a.points_possible::float8,a.grading_type,
        COALESCE(a.anonymous_grading,false) AND EXISTS(SELECT 1 FROM submissions s WHERE s.assignment_id=a.id AND s.posted_at IS NULL AND s.score IS NOT NULL),
        COALESCE(a.has_sub_assignments,false) FROM assignments a WHERE context_id=$1 AND context_type='Course' AND workflow_state='published' AND submission_types NOT IN ('not_graded','wiki_page') ORDER BY a.id").bind(course).fetch_all(pool).await?;
    let assignments: Vec<_> = existing
        .into_iter()
        .map(
            |(id, title, points, kind, anonymous, checkpoints)| Assignment {
                id,
                title,
                points,
                kind,
                anonymous,
                checkpoints,
            },
        )
        .collect();
    let possible = rows
        .iter()
        .find(|r| cell(r, 0).is_some_and(|s| s.contains("Points Possible")));
    let mut columns = Vec::new();
    let mut negative = 0;
    for (i, raw) in head.iter().enumerate().skip(section + 1) {
        let Some(raw) = raw else { continue };
        if custom.iter().any(|(_, name, _)| name == raw)
            || [
                "Current Score",
                "Current Points",
                "Current Grade",
                "Final Score",
                "Final Points",
                "Final Grade",
                "Override Score",
                "Override Grade",
                "Override Status",
            ]
            .iter()
            .any(|s| raw.contains(*s))
        {
            continue;
        }
        let parts = raw
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once(" ("))
            .and_then(|(title, id)| Some((title, id.parse::<i64>().ok()?)));
        let mut a = assignments
            .iter()
            .find(|a| parts.is_some_and(|(_, id)| a.id == id))
            .or_else(|| assignments.iter().find(|a| a.title == *raw))
            .cloned()
            .unwrap_or_else(|| {
                negative -= 1;
                Assignment {
                    id: negative,
                    title: parts.map_or(raw.as_str(), |p| p.0).into(),
                    points: None,
                    kind: None,
                    anonymous: false,
                    checkpoints: false,
                }
            });
        let old = a.points;
        let pp = possible.and_then(|r| cell(r, i));
        if let Some(points) = pp.and_then(|s| normalize(s).parse().ok()) {
            a.points = Some(points)
        }
        let visible = if a.id > 0 {
            modules_rows::visible_students_for_assignment(pool, course, &scope.visible, a.id)
                .await?
                .into_iter()
                .collect()
        } else {
            HashSet::new()
        };
        columns.push(Column {
            index: i,
            changed: a.id < 0 || old != a.points,
            assignment: a,
            readonly: pp.is_some_and(|s| s.contains("read only")),
            visible,
        });
    }
    let roster:Vec<(i64,String,String,bool)>=sqlx::query_as("SELECT u.id,u.name,u.sortable_name,bool_or(e.workflow_state IN ('active','invited','creation_pending','inactive')) FROM users u JOIN enrollments e ON u.id=e.user_id WHERE e.course_id=$1 AND e.type IN ('StudentEnrollment','StudentViewEnrollment') AND e.workflow_state NOT IN ('deleted','rejected') AND u.id=ANY($2) GROUP BY u.id ORDER BY u.id").bind(course).bind(&scope.visible).fetch_all(pool).await?;
    let mut students = Vec::new();
    let mut enrolled = HashSet::new();
    for row in rows {
        if cell(row, 0).is_some_and(|s| s.contains("Points Possible"))
            || row.iter().flatten().all(|s| {
                let s = s.trim().to_lowercase();
                s.is_empty() || s == "muted" || s.starts_with("manual posting")
            })
        {
            continue;
        }
        let name = if split {
            format!(
                "{} {}",
                cell(row, 1).unwrap_or_default(),
                cell(row, 0).unwrap_or_default()
            )
            .trim()
            .to_owned()
        } else {
            cell(row, 0).unwrap_or_default().to_owned()
        };
        let mut id = cell(row, id_col)
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|id| roster.iter().any(|u| u.0 == *id));
        for (title, kind) in [
            ("SIS User ID", "sis_user_id"),
            ("SIS Login ID", "sis_login_id"),
        ] {
            if id.is_none()
                && let Some(value) = header(head, title).and_then(|i| cell(row, i))
            {
                id = canvas_db::accounts_rows::resolve_user_id_by_sis(
                    pool,
                    scope.course.root_account_id,
                    kind,
                    value,
                )
                .await?
                .filter(|id| roster.iter().any(|u| u.0 == *id));
            }
        }
        if let Some((uid, name, sortable, active)) = roster
            .iter()
            .find(|u| id.map_or(u.1 == name || u.2 == name, |id| id == u.0))
        {
            enrolled.insert(*uid);
            students.push((*uid, student(*uid, name, sortable, true), row, *active));
        } else {
            negative -= 1;
            students.push((negative, student(negative, &name, &name, true), row, true));
        }
    }
    let missing_user = students.iter().any(|s| s.0 < 0);
    let missing_assignment = columns.iter().any(|c| c.assignment.id < 0);
    let user_ids: Vec<_> = roster
        .iter()
        .filter(|u| missing_user || enrolled.contains(&u.0))
        .map(|u| u.0)
        .collect();
    let aids: Vec<_> = assignments
        .iter()
        .filter(|a| missing_assignment || columns.iter().any(|c| c.assignment.id == a.id))
        .map(|a| a.id)
        .collect();
    let originals:Vec<(i64,i64,Option<f64>,bool,Option<NaiveDateTime>)>=sqlx::query_as("SELECT user_id,assignment_id,score::float8,COALESCE(excused,false),cached_due_date FROM submissions WHERE course_id=$1 AND assignment_id=ANY($2) AND user_id=ANY($3) AND workflow_state<>'deleted' ORDER BY updated_at DESC").bind(course).bind(&aids).bind(&user_ids).fetch_all(pool).await?;
    let mut original = Vec::new();
    let mut prior = HashMap::new();
    for (uid, aid, score, excused, due) in originals {
        let value = if excused {
            "EX".to_owned()
        } else {
            score.map(|s| format!("{s:?}")).unwrap_or_default()
        };
        let allowed = scope.manage_grades
            && !closed(due)
            && !assignments.iter().any(|a| a.id == aid && a.anonymous);
        if missing_assignment || missing_user {
            original
                .push(json!({"user_id":uid,"assignment_id":aid,"score":value,"gradeable":allowed}));
        }
        prior.insert((uid, aid), (value, allowed));
    }
    let mut disabled = false;
    let mut skipped = false;
    let mut prevented = false;
    let mut listed = Vec::new();
    for (uid, u, _, _) in &mut students {
        u["submissions"] = json!([]);
        u["custom_column_data"] = json!([]);
        if *uid < 0 {
            u["previous_id"] = Value::Null
        }
    }
    for col in &columns {
        let a = &col.assignment;
        let mut values = Vec::new();
        let mut changed = col.changed;
        for (uid, _, row, _) in &students {
            let mut grade = cell(row, col.index).map(normalize);
            if *uid > 0 && a.id > 0 && !col.visible.contains(uid) {
                grade = Some(String::new())
            }
            if !missing_user
                && grade
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case("EX"))
            {
                grade = Some("EX".into())
            }
            let before = prior.get(&(*uid, a.id));
            let old = before.map(|s| s.0.as_str());
            let allowed = before
                .map_or(scope.manage_grades && !a.anonymous && !closed(None), |s| {
                    s.1
                });
            if !same(
                grade.as_deref().unwrap_or_default(),
                old.unwrap_or_default(),
            ) {
                if a.checkpoints {
                    disabled = true;
                    grade = old.map(str::to_owned)
                } else if !allowed {
                    disabled = true
                } else {
                    changed = true
                }
            }
            values.push(json!({"grade":grade,"assignment_id":a.id,"original_grade":old,"gradeable":allowed}));
        }
        if !missing_user && (col.readonly || !changed) {
            skipped = true;
            continue;
        }
        if a.id < 0 && closed(None) {
            prevented = true
        } else {
            listed.push(a.preview(true))
        }
        for ((_, student, _, _), value) in students.iter_mut().zip(values) {
            if missing_user || value["gradeable"] == true {
                student["submissions"].as_array_mut().unwrap().push(value)
            }
        }
    }
    let mut custom_columns = Vec::new();
    let mut readonly = false;
    for (id, title, read_only) in custom {
        if let Some(i) = header(head, &title) {
            let cells:Vec<(i64,Option<String>)>=sqlx::query_as("SELECT user_id,content FROM custom_gradebook_column_data WHERE custom_gradebook_column_id=$1 AND user_id=ANY($2)").bind(id).bind(&user_ids).fetch_all(pool).await?;
            let data: HashMap<_, _> = cells.into_iter().collect();
            let mut changes = Vec::new();
            let mut changed = false;
            for (uid, _, row, _) in &students {
                let mut current = data.get(uid).and_then(Option::as_deref);
                let mut new = cell(row, i);
                if current.unwrap_or_default().trim().is_empty()
                    && new.unwrap_or_default().trim().is_empty()
                {
                    current = None;
                    new = None
                }
                changed |= current != new;
                changes.push(json!({"new_content":new,"column_id":id,"current_content":current}));
            }
            if !missing_user && (!changed || read_only) {
                readonly |= read_only && changed;
                continue;
            }
            for ((_, student, _, _), change) in students.iter_mut().zip(changes) {
                student["custom_column_data"]
                    .as_array_mut()
                    .unwrap()
                    .push(change);
            }
        } else if !missing_user {
            continue;
        }
        custom_columns.push(json!({"id":id,"title":title,"read_only":read_only}));
    }
    let mut override_scores_by_student: HashMap<i64, Vec<OverrideScoreChange>> = HashMap::new();
    let mut override_statuses_by_student: HashMap<i64, Vec<OverrideStatusChange>> = HashMap::new();
    let mut changed_score_gps: HashSet<Option<i64>> = HashSet::new();
    let mut changed_status_gps: HashSet<Option<i64>> = HashSet::new();
    if allow_override_scores {
        for (uid, _, row, _) in &students {
            let scores = override_score_cols
                .iter()
                .map(|&(gp_id, col_idx)| OverrideScoreChange {
                    grading_period_id: gp_id,
                    student_id: *uid,
                    current_score: None,
                    new_score: cell(row, col_idx).map(decimal_comma_to_period),
                })
                .collect();
            override_scores_by_student.insert(*uid, scores);
            if allow_override_statuses {
                let statuses = override_status_cols
                    .iter()
                    .map(|&(gp_id, col_idx)| OverrideStatusChange {
                        grading_period_id: gp_id,
                        student_id: *uid,
                        current_grade_status: None,
                        new_grade_status: cell(row, col_idx).map(decimal_comma_to_period),
                    })
                    .collect();
                override_statuses_by_student.insert(*uid, statuses);
            }
        }
        let has_override_cols = !override_score_cols.is_empty()
            || (allow_override_statuses && !override_status_cols.is_empty());
        if has_override_cols {
            let mut need_course_score = false;
            let mut query_gp_ids: HashSet<i64> = HashSet::new();
            for &(gp_id, _) in &override_score_cols {
                match gp_id {
                    None => need_course_score = true,
                    Some(id) => {
                        query_gp_ids.insert(id);
                    }
                }
            }
            if allow_override_statuses {
                for &(gp_id, _) in &override_status_cols {
                    match gp_id {
                        None => need_course_score = true,
                        Some(id) => {
                            query_gp_ids.insert(id);
                        }
                    }
                }
            }
            let csv_student_ids: Vec<i64> = students
                .iter()
                .filter_map(|(uid, _, _, _)| (*uid > 0).then_some(*uid))
                .collect();
            if !csv_student_ids.is_empty() && (need_course_score || !query_gp_ids.is_empty()) {
                let status_map: HashMap<i64, String> = if allow_override_statuses {
                    let rows: Vec<(i64, String)> = sqlx::query_as(
                        "SELECT id, name FROM public.custom_grade_statuses
                         WHERE root_account_id = $1 AND workflow_state = 'active'",
                    )
                    .bind(scope.course.root_account_id)
                    .fetch_all(pool)
                    .await?;
                    rows.into_iter().collect()
                } else {
                    HashMap::new()
                };
                let gp_id_vec: Vec<i64> = query_gp_ids.into_iter().collect();
                let existing_scores: Vec<(i64, Option<i64>, Option<f64>, Option<i64>)> =
                    sqlx::query_as(
                        "SELECT e.user_id, s.grading_period_id, s.override_score::float8, s.custom_grade_status_id
                         FROM public.scores s
                         JOIN public.enrollments e ON e.id = s.enrollment_id
                         WHERE s.workflow_state = 'active'
                           AND e.workflow_state <> 'deleted'
                           AND e.course_id = $1
                           AND e.user_id = ANY($2)
                           AND (($3 AND s.course_score = true) OR (s.grading_period_id = ANY($4)))
                         ORDER BY s.id ASC",
                    )
                    .bind(course)
                    .bind(&csv_student_ids)
                    .bind(need_course_score)
                    .bind(&gp_id_vec)
                    .fetch_all(pool)
                    .await?;
                for (uid, gp_id, score_val, status_id) in existing_scores {
                    if let Some(list) = override_scores_by_student.get_mut(&uid)
                        && let Some(entry) = list.iter_mut().find(|c| c.grading_period_id == gp_id)
                    {
                        entry.current_score = score_val.map(|v| format!("{v:?}"));
                    }
                    if allow_override_statuses
                        && let Some(list) = override_statuses_by_student.get_mut(&uid)
                        && let Some(entry) = list.iter_mut().find(|c| c.grading_period_id == gp_id)
                    {
                        entry.current_grade_status =
                            status_id.and_then(|id| status_map.get(&id).cloned());
                    }
                }
            }
        }
        if !missing_user {
            for list in override_scores_by_student.values() {
                for c in list {
                    if !same_override_score(c.new_score.as_deref(), c.current_score.as_deref()) {
                        changed_score_gps.insert(c.grading_period_id);
                    }
                }
            }
            for list in override_scores_by_student.values_mut() {
                list.retain(|c| changed_score_gps.contains(&c.grading_period_id));
            }
            if allow_override_statuses {
                for list in override_statuses_by_student.values() {
                    for c in list {
                        let new_s = c.new_grade_status.as_deref().unwrap_or("");
                        let cur_s = c.current_grade_status.as_deref().unwrap_or("");
                        if !new_s.eq_ignore_ascii_case(cur_s) {
                            changed_status_gps.insert(c.grading_period_id);
                        }
                    }
                }
                for list in override_statuses_by_student.values_mut() {
                    list.retain(|c| changed_status_gps.contains(&c.grading_period_id));
                }
            }
        }
        for (uid, student, _, _) in &mut students {
            let scores = override_scores_by_student.get(uid).cloned().unwrap_or_default();
            student["override_scores"] = json!(scores);
            if allow_override_statuses {
                let statuses = override_statuses_by_student
                    .get(uid)
                    .cloned()
                    .unwrap_or_default();
                student["override_statuses"] = json!(statuses);
            }
        }
    }
    if !missing_user
        && listed.is_empty()
        && custom_columns.is_empty()
        && changed_score_gps.is_empty()
        && changed_status_gps.is_empty()
    {
        students.clear()
    }
    let missing_assignments: Vec<_> = assignments
        .iter()
        .filter(|a| missing_assignment && !columns.iter().any(|c| c.assignment.id == a.id))
        .map(|a| a.preview(false))
        .collect();
    let missing_students: Vec<_> = roster
        .iter()
        .filter(|u| missing_user && !enrolled.contains(&u.0))
        .map(|u| {
            let mut s = student(u.0, &u.1, &u.2, false);
            if allow_override_scores {
                s["override_scores"] = Value::Null;
                if allow_override_statuses {
                    s["override_statuses"] = Value::Null;
                }
            }
            s
        })
        .collect();
    let students: Vec<_> = students.into_iter().filter(|s| s.3).map(|s| s.1).collect();
    let mut result = json!({"students":students,"assignments":listed,"missing_objects":{"assignments":missing_assignments,"students":missing_students},"original_submissions":original,"unchanged_assignments":(!missing_user).then_some(skipped),"warning_messages":{"prevented_new_assignment_creation_in_closed_period":prevented,"prevented_grading_ungradeable_submission":disabled,"prevented_changing_read_only_column":readonly},"custom_columns":custom_columns});
    if allow_override_scores {
        let mut includes_course_scores = false;
        let mut score_gp_ids: HashSet<i64> = HashSet::new();
        for list in override_scores_by_student.values() {
            for c in list {
                match c.grading_period_id {
                    None => includes_course_scores = true,
                    Some(id) => {
                        score_gp_ids.insert(id);
                    }
                }
            }
        }
        let mut includes_course_score_status = false;
        let mut status_gp_ids: HashSet<i64> = HashSet::new();
        if allow_override_statuses {
            for list in override_statuses_by_student.values() {
                for c in list {
                    match c.grading_period_id {
                        None => includes_course_score_status = true,
                        Some(id) => {
                            status_gp_ids.insert(id);
                        }
                    }
                }
            }
        }
        let need_gp_json = !score_gp_ids.is_empty() || !status_gp_ids.is_empty();
        let gp_perms = if need_gp_json {
            grading_period_permissions(
                pool,
                &fenv,
                gp_group.as_ref(),
                scope.course.root_account_id,
                site_admin,
                *user,
                env.now(),
            )
            .await?
        } else {
            (false, false, false)
        };
        let last_gp_id = gp_rows.iter().max_by_key(|p| p.end_date).map(|p| p.id);
        let score_gps = grading_periods_as_json(&gp_rows, &score_gp_ids, last_gp_id, gp_perms, env.now());
        result["override_scores"] = json!({
            "grading_periods": score_gps,
            "includes_course_scores": includes_course_scores,
        });
        if allow_override_statuses {
            let status_gps =
                grading_periods_as_json(&gp_rows, &status_gp_ids, last_gp_id, gp_perms, env.now());
            result["override_statuses"] = json!({
                "grading_periods": status_gps,
                "includes_course_score_status": includes_course_score_status,
            });
        }
    }
    sqlx::query("UPDATE gradebook_uploads SET gradebook=$2,updated_at=$3 WHERE id=$1")
        .bind(upload)
        .bind(result.to_string())
        .bind(env.now())
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gp(id: i64, title: &str) -> gradebook_rows::GradingPeriodRow {
        let now = chrono::DateTime::from_timestamp(0, 0).unwrap().naive_utc();
        gradebook_rows::GradingPeriodRow {
            id,
            title: Some(title.to_owned()),
            start_date: now,
            end_date: now,
            close_date: Some(now),
            weight: None,
            grading_period_group_id: 1,
            workflow_state: "active".to_owned(),
        }
    }

    #[test]
    fn override_column_parsing() {
        let gps = vec![gp(11, "First GP"), gp(22, "Second GP")];
        assert_eq!(parse_override_column("Override Score", "Override Score", &gps), Some(None));
        assert_eq!(parse_override_column("Override Score", "Override Score ()", &gps), Some(None));
        assert_eq!(
            parse_override_column("Override Score", "Override Score (First GP)", &gps),
            Some(Some(11))
        );
        assert_eq!(
            parse_override_column("Override Score", "Override Score(Second GP)", &gps),
            Some(Some(22))
        );
        assert_eq!(parse_override_column("Override Score", "Override Score (Unknown GP)", &gps), None);
        assert_eq!(parse_override_column("Override Score", "Override Score (zzzzzz", &gps), None);
        assert_eq!(parse_override_column("Override Score", "Override Grade", &gps), None);
        assert_eq!(
            parse_override_column("Override Status", "Override Status (First GP)", &gps),
            Some(Some(11))
        );
    }

    #[test]
    fn override_score_normalization_and_comparison() {
        assert_eq!(decimal_comma_to_period("89,1"), "89.1");
        assert_eq!(decimal_comma_to_period("1,234.56"), "1234.56");
        assert_eq!(decimal_comma_to_period("90 %"), "90%");
        assert_eq!(decimal_comma_to_period("POTATO"), "POTATO");
        assert!(same_override_score(None, None));
        assert!(same_override_score(Some(""), None));
        assert!(same_override_score(Some("-"), None));
        assert!(same_override_score(Some("50.54"), Some("50.541")));
        assert!(!same_override_score(Some("100"), Some("89.1")));
        assert!(!same_override_score(None, Some("50.54")));
        assert!(!same_override_score(Some("70"), None));
    }
}
