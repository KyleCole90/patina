//! Shared batch planning, grade calculation and file assembly for both execution modes.
//! The multiple-period report stores one CSV per term in a ZIP file.
use super::{Result, row};
use canvas_db::{self as db, submissions_grading::GradingStandardData};
use canvas_flags::{Env, Target};
use sqlx::{PgPool, Row};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

pub(super) struct Export {
    pub bytes: Vec<u8>,
    pub batches: Vec<Vec<String>>,
    pub total: i64,
    pub current: i64,
}

const STUDENTS:&str="SELECT e.id,c.id course,c.grading_standard_id,
        ARRAY[u.name,u.id::text,p.sis_user_id,p.integration_id,c.name,c.id::text,c.sis_source_id,
          s.name,s.id::text,s.sis_source_id,t.name,t.id::text,t.sis_source_id] fields,
        ARRAY[sc.current_score,sc.final_score,sc.unposted_current_score,sc.unposted_final_score,sc.override_score]::float8[] scores,
        CASE WHEN es.state='completed' OR e.workflow_state='completed' THEN 'concluded' ELSE e.workflow_state END state
    FROM enrollments e JOIN enrollment_states es ON es.enrollment_id=e.id
    JOIN users u ON u.id=e.user_id JOIN courses c ON c.id=e.course_id
    JOIN enrollment_terms t ON t.id=c.enrollment_term_id JOIN course_sections s ON s.id=e.course_section_id
    JOIN LATERAL (SELECT sis_user_id,integration_id FROM pseudonyms WHERE account_id=$1 AND user_id=e.user_id
        AND ($3 OR workflow_state<>'deleted') ORDER BY id=e.sis_pseudonym_id DESC,sis_user_id IS NULL,unique_id,position LIMIT 1) p ON true
    LEFT JOIN scores sc ON sc.enrollment_id=e.id AND sc.course_score
    WHERE e.root_account_id=$1 AND c.id=ANY($2) AND e.type='StudentEnrollment'
      AND CASE WHEN $3::boolean THEN e.workflow_state IN ('active','completed','inactive','deleted')
       AND ($4::timestamp IS NULL OR e.workflow_state='active' OR c.conclude_at>=$4 OR (e.workflow_state IN ('inactive','deleted') AND e.updated_at>=$4))
       ELSE c.workflow_state='available' AND e.workflow_state IN ('active','completed') AND sc.workflow_state IS DISTINCT FROM 'deleted' END ORDER BY e.id";

fn score_fields(
    fields: &mut Vec<String>,
    scores: &[Option<f64>],
    scheme: Option<&GradingStandardData>,
    state: Option<&str>,
    overrides: bool,
) {
    let values = &scores[..if overrides { 5 } else { 4 }];
    for (i, score) in values.iter().enumerate() {
        if i == 2
            && let Some(state) = state
        {
            fields.push(state.to_owned());
        }
        fields.push(
            score
                .map(|v| {
                    if v.fract() == 0.0 && v.is_finite() {
                        format!("{v:.1}")
                    } else {
                        v.to_string()
                    }
                })
                .unwrap_or_default(),
        );
    }
    for score in values {
        fields.push(score.zip(scheme).map(|(s, g)| g.score_to_grade(s)).unwrap_or_default());
    }
}

fn score_headers(fields: &mut Vec<String>, period: Option<&str>, overrides: bool) {
    let prefix = period.map(|s| format!("{s} ")).unwrap_or_default();
    if period.is_some() {
        fields.push(format!("{prefix}grading period id"))
    }
    for kind in ["score", "grade"] {
        for label in ["current", "final", "unposted current", "unposted final", "override"] {
            if label == "override" && !overrides {
                continue;
            }
            if period.is_none() && label == "unposted current" && kind == "score" {
                fields.push("enrollment state".into())
            }
            fields.push(format!("{prefix}{label} {kind}"));
        }
    }
}

pub(super) struct Plan {
    pub batches: Vec<Vec<String>>,
    pub headers: Vec<(String, Vec<String>)>,
    pub integration: bool,
    pub rows: Vec<(String, Vec<String>)>,
}

pub(super) enum Mode<'a> {
    Inline,
    Schedule,
    Batch(&'a [i64]),
}

pub(super) async fn plan(
    pool: &PgPool,
    account: i64,
    root: i64,
    multi: bool,
    registry: &canvas_flags::Registry,
    mode: Mode<'_>,
    params: &super::parameters::Parameters,
) -> Result<Plan> {
    let term = params.term;
    let include_deleted = params.enabled("include_deleted");
    let cutoff = params
        .days()
        .and_then(chrono::Duration::try_days)
        .and_then(|delta| chrono::Utc::now().naive_utc().checked_sub_signed(delta));
    let env = Env {
        pool,
        registry,
        domain_root_account_id: Some(root),
        site_admin_id: db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
        local: matches!(std::env::var("RAILS_ENV").as_deref(), Ok("test" | "development")),
    };
    let target = Target::load(&env, db::feature_flags::ContextRef::Account(account))
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?
        .ok_or("missing account")?;
    let overrides = env
        .feature_allowed(&target, "final_grades_override")
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?;
    let settings = db::accounts_rows::find_account(pool, root)
        .await?
        .ok_or("missing root")?
        .settings;
    let integration = match settings {
        None => false,
        Some(raw) => {
            canvas_core::yaml::decode(&raw)
                .and_then(|v| v.as_json())
                .map_err(|e| format!("account settings: {e:?}"))?["include_integration_ids_in_gradebook_exports"]
                == true
        }
    };
    let courses: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT c.id,c.enrollment_term_id FROM courses c
        WHERE c.root_account_id=$1 AND ($3::bigint IS NULL OR c.enrollment_term_id=$3) AND ($4 OR c.workflow_state<>'deleted') AND ($1=$2 OR EXISTS(
        SELECT FROM course_account_associations ca WHERE ca.course_id=c.id AND ca.account_id=$2
        AND ca.course_section_id IS NULL)) ORDER BY c.id",
    )
    .bind(root)
    .bind(account)
    .bind(term)
    .bind(include_deleted)
    .fetch_all(pool)
    .await?;
    let terms: Vec<(i64, String, Option<i64>, Option<String>)> = if multi {
        sqlx::query_as(
            "SELECT t.id,t.name,g.id,g.title FROM enrollment_terms t LEFT JOIN grading_period_groups g
          ON g.id=t.grading_period_group_id WHERE t.root_account_id=$1 AND t.workflow_state='active' AND ($2::bigint IS NULL OR t.id=$2) ORDER BY t.id",
        )
        .bind(root)
        .bind(term)
        .fetch_all(pool)
        .await?
    } else {
        vec![(0, String::new(), None, None)]
    };
    let mut plan = Plan {
        batches: vec![],
        headers: vec![],
        integration,
        rows: vec![],
    };
    let batch_size = ((courses.len() as f64 / 99.).round() as usize).clamp(25, 1000);
    for (term, title, group, group_title) in terms {
        if multi && group.is_none() {
            if !plan.batches.iter().any(Vec::is_empty) {
                plan.batches.push(vec![]);
            }
            plan.headers
                .push((title, vec!["no grading periods configured for this term".into()]));
            continue;
        }
        let periods: Vec<(i64, String)> = if let Some(id) = group {
            sqlx::query_as("SELECT id,title FROM grading_periods WHERE grading_period_group_id=$1 AND workflow_state='active' ORDER BY start_date")
            .bind(id).fetch_all(pool).await?
        } else {
            vec![]
        };
        let mut headers:Vec<String>="student name,student id,student sis,course,course id,course sis,section,section id,section sis,term,term id,term sis".split(',').map(str::to_owned).collect();
        if integration {
            headers.insert(3, "student integration id".into())
        }
        if multi {
            headers.extend(["grading period set".into(), "grading period set id".into()]);
        }
        for (_, period) in &periods {
            score_headers(&mut headers, Some(period), overrides)
        }
        score_headers(&mut headers, None, overrides);
        plan.headers.push((title.clone(), headers));
        let ids: Vec<i64> = courses
            .iter()
            .filter_map(|&(id, t)| (!multi || term == t).then_some(id))
            .filter(|id| !matches!(mode, Mode::Batch(ids) if !ids.contains(id)))
            .collect();

        for batch in ids.chunks(batch_size) {
            plan.batches.push(batch.iter().map(i64::to_string).collect());
            if matches!(mode, Mode::Schedule) {
                continue;
            }
            let students = sqlx::query(STUDENTS)
                .bind(root)
                .bind(batch)
                .bind(include_deleted)
                .bind(cutoff)
                .fetch_all(pool)
                .await?;
            for s in students {
                let mut fields: Vec<String> = s
                    .try_get::<Vec<Option<String>>, _>("fields")?
                    .into_iter()
                    .map(Option::unwrap_or_default)
                    .collect();
                if !integration {
                    fields.remove(3);
                }
                let scheme = if let Some(id) = s.try_get::<Option<i64>, _>("grading_standard_id")? {
                    let standard = db::grading_config_rows::standard(pool, id).await?;
                    Some(
                        standard
                            .and_then(|g| {
                                GradingStandardData::from_yaml(
                                    g.data.as_deref(),
                                    g.version,
                                    g.points_based,
                                    g.scaling_factor,
                                )
                            })
                            .unwrap_or_else(GradingStandardData::default_scheme),
                    )
                } else {
                    None
                };
                if let Some(group) = group {
                    fields.extend([group_title.clone().unwrap_or_default(), group.to_string()]);
                    for (id, _) in &periods {
                        fields.push(id.to_string());
                        let scores:Option<Vec<Option<f64>>>=sqlx::query_scalar("SELECT ARRAY[current_score,final_score,unposted_current_score,unposted_final_score,override_score]::float8[]
                            FROM scores WHERE enrollment_id=$1 AND grading_period_id=$2 AND workflow_state<>'deleted' LIMIT 1")
                            .bind(s.try_get::<i64,_>("id")?).bind(id).fetch_optional(pool).await?;
                        score_fields(
                            &mut fields,
                            &scores.unwrap_or_else(|| vec![None; 5]),
                            scheme.as_ref(),
                            None,
                            overrides,
                        );
                    }
                }
                score_fields(
                    &mut fields,
                    &s.try_get::<Vec<Option<f64>>, _>("scores")?,
                    scheme.as_ref(),
                    Some(s.try_get("state")?),
                    overrides,
                );
                plan.rows.push((title.clone(), fields));
            }
        }
    }
    Ok(plan)
}

pub(super) fn compile(plan: Plan, multi: bool) -> Result<Export> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let mut export = Export {
        bytes: vec![],
        batches: plan.batches,
        total: plan.rows.len() as i64 + 1,
        current: 1,
    };
    for (title, headers) in plan.headers {
        let mut csv = String::new();
        row(&mut csv, &headers.iter().map(String::as_str).collect::<Vec<_>>());
        export.current = 1;
        for (_, fields) in plan.rows.iter().filter(|(file, _)| file == &title) {
            row(&mut csv, &fields.iter().map(String::as_str).collect::<Vec<_>>());
            export.current += 1;
        }
        if multi {
            let file = title.replace(['/', '\\', '\0'], "_");
            archive.start_file(
                format!("{file}.csv"),
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )?;
            archive.write_all(csv.as_bytes())?;
        } else {
            export.bytes = csv.into_bytes();
        }
    }
    if multi {
        export.bytes = archive.finish()?.into_inner();
    }
    Ok(export)
}
