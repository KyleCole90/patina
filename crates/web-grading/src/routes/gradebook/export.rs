//! Course#generate_csv. Keep the course's gradebook visibility and score
//! snapshots throughout the export, even when exporting a filtered view.
use super::{Perms, PrefSubKey, course_is_completed, get_gradebook_settings_map, global_id};
use crate::{AppState, file_store};
use canvas_core::yaml;
use canvas_db::{PgPool, gradebook_rows as db, submissions_grading as grades};
use canvas_jobs::{
    ruby::RubyValue as R,
    worker::{Env, JobError},
};
use std::collections::{HashMap, HashSet};

fn option<'a>(options: &'a R, key: &str) -> Option<&'a R> {
    match options {
        R::Hash(items) | R::HashWithIndifferentAccess(items) => items
            .iter()
            .find_map(|(k, v)| matches!(k,R::Symbol(s)|R::Str(s) if s==key).then_some(v)),
        _ => None,
    }
}

fn integer(v: &R) -> Option<i64> {
    match v {
        R::Int(i) => Some(*i),
        R::Str(s) => s.parse().ok(),
        _ => None,
    }
}

fn order(options: &R, key: &str) -> HashMap<i64, usize> {
    let Some(R::Array(ids)) = option(options, key) else {
        return HashMap::new();
    };
    ids.iter()
        .enumerate()
        .filter_map(|(i, v)| integer(v).map(|id| (id, i)))
        .collect()
}

fn setting(raw: Option<&str>, key: &str) -> bool {
    raw.and_then(|s| yaml::decode(s).ok())
        .is_some_and(|v| matches!(v.get(key), Some(yaml::Value::Bool(true))))
}

struct Csv {
    bytes: String,
    sep: char,
    decimal: char,
}

impl Csv {
    fn row(&mut self, values: Vec<Option<String>>) {
        for (i, cell) in values.into_iter().enumerate() {
            if i > 0 {
                self.bytes.push(self.sep);
            }
            let Some(text) = cell else { continue };
            if text.is_empty() || text.contains([self.sep, '"', '\r', '\n']) {
                self.bytes.push('"');
                self.bytes.push_str(&text.replace('"', "\"\""));
                self.bytes.push('"');
            } else {
                self.bytes.push_str(&text);
            }
        }
        self.bytes.push('\n');
    }
    fn number(&self, n: Option<f64>) -> Option<String> {
        n.map(|v| format!("{v:.2}").replace('.', &self.decimal.to_string()))
    }
}

fn student_name(name: String) -> Option<String> {
    Some(if name.trim_start().starts_with('=') {
        format!("=\"{name}\"")
    } else {
        name
    })
}

#[derive(sqlx::FromRow)]
struct Student {
    id: i64,
    enrollment: i64,
    name: String,
    section: String,
    test: bool,
    sis: Option<String>,
    login: Option<String>,
    integration: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Score {
    enrollment_id: i64,
    assignment_group_id: Option<i64>,
    current_points: Option<f64>,
    final_points: Option<f64>,
    current_score: Option<f64>,
    unposted_current_score: Option<f64>,
    final_score: Option<f64>,
    unposted_final_score: Option<f64>,
    override_score: Option<f64>,
    status: Option<String>,
}

async fn advance(
    pool: &PgPool,
    progress: i64,
    percent: f64,
    now: chrono::NaiveDateTime,
) -> Result<bool, JobError> {
    Ok(sqlx::query("UPDATE public.progresses SET completion = $2, updated_at = $3 WHERE id = $1 AND workflow_state <> 'failed'")
        .bind(progress).bind(percent).bind(now).execute(pool).await?.rows_affected()>0)
}

pub async fn generate_csv(
    app: &AppState,
    env: &Env<'_>,
    course_id: i64,
    progress: i64,
    user: i64,
    options: &R,
    attachment: i64,
) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();
    let course = db::find_course_by_id(pool, course_id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let mut perms = Perms::for_user(app, &course, Some(user), course.root_account_id, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let visibility = perms
        .visibility_filter(pool, course_id, user)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let settings =
        get_gradebook_settings_map(pool, user, &PrefSubKey::Int(global_id(shard, course_id)))
            .await
            .map_err(|e| JobError::new(e.0))?;
    let enabled = |key| matches!(option(options, key), Some(R::Bool(true)));
    let current = enabled("current_view");
    let student_order = order(options, "student_order");
    let assignment_order = order(options, "assignment_order");
    let inactive = settings
        .get("show_inactive_enrollments")
        .and_then(|v| v.as_str())
        == Some("true");
    let completed = course_is_completed(&course, now)
        || settings
            .get("show_concluded_enrollments")
            .and_then(|v| v.as_str())
            == Some("true");
    let mut users =
        db::visible_student_user_ids(pool, course_id, inactive, completed, &visibility).await?;
    if current {
        users.retain(|uid| student_order.contains_key(uid));
    }
    let mut students:Vec<Student>=sqlx::query_as(
        "SELECT u.id,e.id AS enrollment,coalesce(u.sortable_name,u.name,'') AS name,coalesce(cs.name,'') AS section,
                e.type='StudentViewEnrollment' AS test, p.sis_user_id AS sis,p.unique_id AS login,p.integration_id AS integration
         FROM public.enrollments e JOIN public.users u ON u.id=e.user_id JOIN public.course_sections cs ON cs.id=e.course_section_id
         LEFT JOIN LATERAL (SELECT * FROM public.pseudonyms WHERE user_id=e.user_id AND account_id=$3 AND workflow_state='active'
           ORDER BY sis_user_id IS NULL, position, id LIMIT 1) p ON TRUE
         WHERE e.course_id=$1 AND e.user_id=ANY($2) AND e.type IN ('StudentEnrollment','StudentViewEnrollment')
           AND (e.workflow_state='active' OR ($4 AND e.workflow_state='inactive') OR ($5 AND e.workflow_state='completed'))
           AND ($6::bigint[] IS NULL OR e.course_section_id=ANY($6)) ORDER BY e.id")
        .bind(course_id).bind(&users).bind(course.root_account_id).bind(inactive).bind(completed).bind(visibility.section_ids)
        .fetch_all(pool).await?;
    let mut sections = HashMap::<i64, Vec<String>>::new();
    for s in &students {
        sections.entry(s.id).or_default().push(s.section.clone());
    }
    let rank = |map: &HashMap<i64, usize>, id| map.get(&id).copied().unwrap_or(usize::MAX);
    students.sort_by_key(|s| {
        (
            s.test,
            rank(&student_order, s.id),
            if student_order.is_empty() {
                s.name.to_lowercase()
            } else {
                String::new()
            },
            s.id,
        )
    });
    let mut seen = HashSet::new();
    students.retain(|s| seen.insert(s.id));
    if !advance(pool, progress, 10., now).await? {
        return Ok(());
    }

    let groups = db::grade_summary_assignment_groups(pool, course_id).await?;
    let mut assignments = db::grade_summary_assignments(pool, course_id, true).await?;
    assignments.retain(|a| {
        (!current || assignment_order.contains_key(&a.id))
            && a.grading_type.as_deref() != Some("not_graded")
    });
    if assignment_order.is_empty() {
        assignments.sort_by_key(|a| {
            (
                groups
                    .iter()
                    .position(|g| Some(g.id) == a.assignment_group_id),
                a.position.unwrap_or(0),
                a.due_at.is_none(),
                a.due_at,
                a.title.clone(),
            )
        });
    } else {
        assignments.sort_by_key(|a| (rank(&assignment_order, a.id), a.id));
    }
    let (period_group, periods) =
        db::course_grading_periods(pool, course_id, course.enrollment_term_id).await?;
    let period_id = option(options, "grading_period_id")
        .and_then(integer)
        .filter(|p| *p != 0 && current);
    let period = periods.iter().find(|p| Some(p.id) == period_id);
    let totals = periods.is_empty()
        || period_id.is_some()
        || period_group.is_some_and(|g| g.display_totals_for_all_grading_periods);
    let points = course.group_weighting_scheme.as_deref() != Some("percent");
    let standard = course.grading_standard_id.is_some();
    let overrides = setting(course.settings.as_deref(), "allow_final_grade_override");
    let statuses = overrides
        && perms
            .course_flag(course_id, "custom_grade_statuses")
            .await
            .map_err(|e| JobError::new(e.0))?;
    let mut hidden = HashSet::new();
    let mut gpa = HashMap::new();
    let course_data = grades::load_grading_course(pool, course_id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let scheme = grades::resolve_grading_standard_id_or_default(
        pool,
        course.grading_standard_id,
        &course_data,
        now,
    )
    .await?;
    for a in &assignments {
        if a.anonymous_grading==Some(true)&&sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM public.submissions WHERE assignment_id=$1 AND workflow_state='graded' AND posted_at IS NULL)").bind(a.id).fetch_one(pool).await?{hidden.insert(a.id);}
        if a.grading_type.as_deref() == Some("gpa_scale") {
            gpa.insert(
                a.id,
                grades::resolve_grading_standard_id_or_default(
                    pool,
                    a.grading_standard_id,
                    &course_data,
                    now,
                )
                .await?,
            );
        }
    }
    if !advance(pool, progress, 20., now).await? {
        return Ok(());
    }
    let columns = db::list_custom_columns(pool, course_id, false).await?;
    let split = enabled("show_student_first_last_name");
    let sis = enabled("include_sis_id");
    let integration = sis
        && setting(
            course.root_account_settings.as_deref(),
            "include_integration_ids_in_gradebook_exports",
        );
    let target = canvas_flags::Target::existing(
        &perms.fenv,
        canvas_db::feature_flags::ContextRef::User(user),
    )
    .await?;
    let bom = perms
        .fenv
        .feature_enabled(&target, "include_byte_order_mark_in_gradebook_exports")
        .await?;
    let semicolon = perms
        .fenv
        .feature_enabled(
            &target,
            "use_semi_colon_field_separators_in_gradebook_exports",
        )
        .await?;
    let mut csv = Csv {
        bytes: if bom {
            "\u{feff}".into()
        } else {
            String::new()
        },
        sep: if semicolon { ';' } else { ',' },
        decimal: '.',
    };
    let mut header = if split {
        vec!["LastName", "FirstName"]
    } else {
        vec!["Student"]
    };
    header.push("ID");
    if sis {
        header.push("SIS User ID");
    }
    header.push("SIS Login ID");
    if integration {
        header.push("Integration ID");
    }
    header.push("Section");
    let mut header: Vec<_> = header.into_iter().map(|s| Some(s.to_owned())).collect();
    let mut possible = vec![None; header.len()];
    possible[0] = Some("    Points Possible".into());
    let readonly = Some("(read only)".to_owned());
    for col in &columns {
        header.push(Some(col.title.clone()));
        possible.push(if col.read_only {
            readonly.clone()
        } else {
            None
        });
    }
    let mut manual = vec![None; header.len()];
    for a in &assignments {
        header.push(Some(format!(
            "{} ({})",
            a.title.as_deref().unwrap_or(""),
            a.id
        )));
        possible.push(csv.number(a.points_possible));
        manual.push((a.post_manually == Some(true)).then(|| {
            if hidden.contains(&a.id) {
                "Manual Posting (scores hidden from instructors)".into()
            } else {
                "Manual Posting".into()
            }
        }));
    }
    let scopes: Vec<_> = groups
        .iter()
        .map(|g| (Some(g.id), g.name.as_deref()))
        .chain(std::iter::once((None, None)))
        .collect();
    if totals {
        let suffix = period
            .and_then(|p| p.title.as_ref())
            .map(|t| format!(" ({t})"))
            .unwrap_or_default();
        for (id, name) in &scopes {
            let prefix = name.map(|s| format!("{s} ")).unwrap_or_default();
            let mut add = |s: &str, read_only: bool| {
                header.push(Some(format!("{prefix}{s}{suffix}")));
                possible.push(if read_only { readonly.clone() } else { None });
            };
            if points {
                add("Current Points", true);
                add("Final Points", true);
            }
            for label in [
                "Current Score",
                "Unposted Current Score",
                "Final Score",
                "Unposted Final Score",
            ] {
                add(label, true);
            }
            if id.is_none() {
                if standard {
                    for label in [
                        "Current Grade",
                        "Unposted Current Grade",
                        "Final Grade",
                        "Unposted Final Grade",
                    ] {
                        add(label, true);
                    }
                }
                if overrides {
                    add("Override Score", false);
                    if standard {
                        add("Override Grade", true);
                    }
                    if statuses {
                        add("Override Status", false);
                    }
                }
            }
        }
    }
    if !advance(pool, progress, 30., now).await? {
        return Ok(());
    }
    manual.resize(header.len(), None);
    csv.row(header);
    if manual.iter().any(Option::is_some) {
        csv.row(manual);
    }
    csv.row(possible);
    if !advance(pool, progress, 50., now).await? {
        return Ok(());
    }
    let assignment_ids: Vec<i64> = assignments.iter().map(|a| a.id).collect();
    let column_ids: Vec<i64> = columns.iter().map(|a| a.id).collect();
    for (index, batch) in students.chunks(100).enumerate() {
        let users: Vec<i64> = batch.iter().map(|s| s.id).collect();
        let enrollments: Vec<i64> = batch.iter().map(|s| s.enrollment).collect();
        let subs:Vec<(i64,i64,bool,Option<f64>,Option<i64>)>=sqlx::query_as(
            "SELECT user_id,assignment_id,coalesce(excused,false),score::float8,grading_period_id
             FROM public.submissions WHERE assignment_id=ANY($1) AND user_id=ANY($2) AND workflow_state <> 'deleted'")
             .bind(&assignment_ids).bind(&users).fetch_all(pool).await?;
        let subs: HashMap<_, _> = subs
            .into_iter()
            .map(|(u, a, e, s, p)| ((u, a), (e, s, p)))
            .collect();
        let cells:Vec<(i64,i64,Option<String>)>=sqlx::query_as(
            "SELECT user_id,custom_gradebook_column_id,content FROM public.custom_gradebook_column_data
             WHERE custom_gradebook_column_id=ANY($1) AND user_id=ANY($2)")
             .bind(&column_ids).bind(&users).fetch_all(pool).await?;
        let cells: HashMap<_, _> = cells.into_iter().map(|(u, c, s)| ((u, c), s)).collect();
        let scores:Vec<Score>=sqlx::query_as(
            "SELECT enrollment_id,assignment_group_id,current_points::float8,final_points::float8,
                    current_score::float8,unposted_current_score::float8,final_score::float8,unposted_final_score::float8,
                    override_score::float8,cs.name AS status
             FROM public.scores s LEFT JOIN public.custom_grade_statuses cs ON cs.id=s.custom_grade_status_id
             WHERE s.enrollment_id=ANY($1) AND s.workflow_state='active'
             AND ((assignment_group_id IS NOT NULL AND grading_period_id IS NULL)
                 OR (assignment_group_id IS NULL AND grading_period_id IS NOT DISTINCT FROM $2))")
            .bind(enrollments).bind(period.map(|p|p.id)).fetch_all(pool).await?;
        let scores: HashMap<_, _> = scores
            .into_iter()
            .map(|s| ((s.enrollment_id, s.assignment_group_id), s))
            .collect();
        for student in batch {
            let mut row = if split {
                let (first, last, _) =
                    canvas_serializers::user::name_parts(Some(&student.name), true);
                vec![
                    student_name(last.unwrap_or_default()),
                    student_name(first.unwrap_or_default()),
                ]
            } else {
                vec![student_name(student.name.clone())]
            };
            row.push(Some(student.id.to_string()));
            if sis {
                row.push(student.sis.clone());
            }
            row.push(student.login.clone());
            if integration {
                row.push(student.integration.clone());
            }
            let names = sections.entry(student.id).or_default();
            names.sort();
            row.push(Some(crate::notifications::to_sentence(names)));
            for col in &columns {
                row.push(cells.get(&(student.id, col.id)).cloned().flatten());
            }
            for a in &assignments {
                let cell = match subs.get(&(student.id, a.id)) {
                    None => Some("N/A".into()),
                    Some(_) if hidden.contains(&a.id) => Some("N/A".into()),
                    Some((_, _, p)) if period.is_some_and(|period| Some(period.id) != *p) => None,
                    Some((true, _, _)) => Some("EX".into()),
                    Some((_, Some(score), _)) if gpa.contains_key(&a.id) => {
                        Some(grades::score_to_grade(
                            *score,
                            None,
                            a.points_possible,
                            "gpa_scale",
                            &gpa[&a.id],
                        ))
                    }
                    Some((_, score, _)) => csv.number(*score),
                };
                row.push(cell);
            }
            if totals {
                for (group, _) in &scopes {
                    let score = scores.get(&(student.enrollment, *group));
                    if points {
                        row.push(csv.number(score.and_then(|s| s.current_points)));
                        row.push(csv.number(score.and_then(|s| s.final_points)));
                    }
                    let values = [
                        score.and_then(|s| s.current_score),
                        score.and_then(|s| s.unposted_current_score),
                        score.and_then(|s| s.final_score),
                        score.and_then(|s| s.unposted_final_score),
                    ];
                    row.extend(values.map(|v| csv.number(v)));
                    if group.is_none() {
                        if standard {
                            row.extend(values.map(|v| v.map(|x| scheme.score_to_grade(x))));
                        }
                        if overrides {
                            let value = score.and_then(|s| s.override_score);
                            row.push(value.map(|v| format!("{v:?}")));
                            if standard {
                                row.push(value.map(|v| scheme.score_to_grade(v)));
                            }
                            if statuses {
                                row.push(score.and_then(|s| s.status.clone()));
                            }
                        }
                    }
                }
            }
            csv.row(row);
        }
        if !advance(
            pool,
            progress,
            50. + 40. * (index + 1) as f64 / students.len().div_ceil(100) as f64,
            now,
        )
        .await?
        {
            return Ok(());
        }
    }
    save_csv(env, attachment, user, shard, csv.bytes.into_bytes()).await
}

async fn save_csv(
    env: &Env<'_>,
    id: i64,
    user: i64,
    shard: i64,
    bytes: Vec<u8>,
) -> Result<(), JobError> {
    let att = canvas_db::files_store::attachment_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    if att.context_type.as_deref() != Some("User") || att.context_id != Some(user) {
        return Err(JobError::new("Unexpected gradebook attachment owner"));
    }
    let old = att
        .filename
        .as_deref()
        .ok_or_else(|| JobError::new("Missing filename"))?;
    if old.contains(['/', '\\']) {
        return Err(JobError::new("Invalid filename"));
    }
    let now = env.now();
    let name = file_store::replacement_filename(old, now);
    let store = file_store::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let stored = store
        .write(id, &name, &bytes)
        .map_err(|e| JobError::new(e.to_string()))?;
    let mut tx = env.pool.begin().await?;
    sqlx::query("UPDATE public.attachments SET workflow_state='processed',content_type='text/csv',filename=$2,
        size=$3,md5=$4,updated_at=$5 WHERE id=$1").bind(id).bind(name).bind(stored.size).bind(stored.md5).bind(now).execute(&mut *tx).await?;
    file_store::enqueue_infer_encoding(&mut tx, id, shard, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    sqlx::query("UPDATE public.users SET updated_at=$2 WHERE id=$1")
        .bind(user)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn csv_preserves_empty_fields_and_escapes_student_names() {
        let mut csv = Csv {
            bytes: String::new(),
            sep: ',',
            decimal: '.',
        };
        csv.row(vec![
            student_name("=Example, Student".into()),
            None,
            Some(String::new()),
            csv.number(Some(5.0)),
        ]);
        assert_eq!(csv.bytes, "\"=\"\"=Example, Student\"\"\",,\"\",5.00\n");
    }
}
