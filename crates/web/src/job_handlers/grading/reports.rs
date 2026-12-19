//! Quizzes::QuizStatistics#__process_csv_job.
use super::{Call, Env, JobError, R};
use canvas_db::{files_store as files, quizzes_store as quizzes};
use canvas_web_core::file_store;
use canvas_web_quizzes::routes::quizzes::{CsvStudent, statistics_csv};
use std::collections::HashMap;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, class } = &call.receiver else {
        return Err(JobError::new("Expected quiz statistics"));
    };
    let pool = env.pool;
    let Some((qid,root))=sqlx::query_as::<_,(i64,i64)>("SELECT q.id,c.root_account_id FROM quiz_statistics s JOIN quizzes q ON s.quiz_id=q.id JOIN courses c ON q.context_type='Course' AND q.context_id=c.id WHERE s.id=$1").bind(id).fetch_optional(pool).await? else{return Err(JobError::not_found(class))};
    if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM attachments WHERE context_type=$1 AND context_id=$2 AND file_state<>'deleted')").bind(class).bind(id).fetch_one(pool).await?{return Ok(())}
    let quiz = quizzes::find_quiz_by_id(pool, qid)
        .await?
        .ok_or_else(|| JobError::not_found("Quiz"))?;
    let stats = quizzes::find_quiz_statistics_by_id(pool, qid, *id)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    let mut roster = HashMap::new();
    let kind = stats.report_type.as_deref().unwrap_or_default();
    let title = match kind {
        "item_analysis" => "Item Analysis",
        "student_analysis" => {
            let users:Vec<(i64,Option<String>,Option<String>)>=sqlx::query_as("SELECT u.id,u.name,(SELECT p.sis_user_id FROM pseudonyms p WHERE p.user_id=u.id AND p.account_id=$2 AND p.workflow_state='active' AND p.sis_user_id IS NOT NULL ORDER BY p.id LIMIT 1) FROM users u WHERE u.id IN (SELECT user_id FROM quiz_submissions WHERE quiz_id=$1)").bind(qid).bind(root).fetch_all(pool).await?;
            for (uid, name, sis) in users {
                roster.insert(
                    uid,
                    CsvStudent {
                        name,
                        sis,
                        sections: Vec::new(),
                    },
                );
            }
            let sections:Vec<(i64,i64,String,Option<String>)>=sqlx::query_as("SELECT e.user_id,s.id,s.name,s.sis_source_id FROM enrollments e JOIN course_sections s ON s.id=e.course_section_id WHERE e.course_id=$1 AND e.workflow_state='active' AND e.type='StudentEnrollment' ORDER BY e.id").bind(quiz.context_id).fetch_all(pool).await?;
            for (uid, id, name, sis) in sections {
                if let Some(u) = roster.get_mut(&uid) {
                    u.sections.push((id, name, sis))
                }
            }
            "Student Analysis"
        }
        _ => return Err(JobError::new("Invalid quiz report type")),
    };
    let csv = statistics_csv(pool, &quiz, &stats, &roster)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let format = if matches!(quiz.quiz_type.as_deref(), Some("survey" | "graded_survey")) {
        "Survey"
    } else {
        "Quiz"
    };
    let name = format!("quiz_{kind}_report.csv");
    let display = format!(
        "{} {format} {title} Report.csv",
        quiz.title.as_deref().unwrap_or_default()
    );
    let store = file_store::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    let now = env.now();
    let att_root = crate::job_handlers::attachment_root(pool, root).await?;
    let att = files::insert_attachment_at_position(
        pool,
        &files::NewAttachment {
            context_type: class,
            context_id: *id,
            root_account_id: att_root,
            folder_id: None,
            user_id: None,
            filename: &name,
            display_name: &display,
            content_type: "text/csv",
            uuid: &file_store::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(csv.len() as i64),
            md5: Some(&file_store::md5_hex(csv.as_bytes())),
            now,
        },
        None,
    )
    .await?;
    if let Err(error) = store.write(att.id, &name, csv.as_bytes()) {
        sqlx::query("DELETE FROM attachments WHERE id=$1")
            .bind(att.id)
            .execute(pool)
            .await?;
        return Err(JobError::new(error.to_string()));
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE quiz_statistics SET updated_at=$2 WHERE id=$1")
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    file_store::enqueue_infer_encoding(&mut tx, att.id, shard, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    tx.commit().await?;
    Ok(())
}
