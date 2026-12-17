//! GradebookImporter prepares the reconciliation preview. It never posts grades.
use super::{
    Call, Env, JobError, R,
    csv::{self, Row},
};
use canvas_db::{modules_rows, quizzes_store as quizzes};
use canvas_jobs::progress;
use canvas_web_core::routes::quizzes::common::date_in_closed_grading_period;
use canvas_web_grading::routes::gradebook::grading_scope;
use chrono::NaiveDateTime;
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
    let input = csv::gradebook(env, *file).await?;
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
    let scope = grading_scope(super::super::app(), env, course, *user, true).await?;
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
    if !missing_user && listed.is_empty() && custom_columns.is_empty() {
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
        .map(|u| student(u.0, &u.1, &u.2, false))
        .collect();
    let students: Vec<_> = students.into_iter().filter(|s| s.3).map(|s| s.1).collect();
    let result = json!({"students":students,"assignments":listed,"missing_objects":{"assignments":missing_assignments,"students":missing_students},"original_submissions":original,"unchanged_assignments":(!missing_user).then_some(skipped),"warning_messages":{"prevented_new_assignment_creation_in_closed_period":prevented,"prevented_grading_ungradeable_submission":disabled,"prevented_changing_read_only_column":readonly},"custom_columns":custom_columns});
    sqlx::query("UPDATE gradebook_uploads SET gradebook=$2,updated_at=$3 WHERE id=$1")
        .bind(upload)
        .bind(result.to_string())
        .bind(env.now())
        .execute(pool)
        .await?;
    Ok(())
}
