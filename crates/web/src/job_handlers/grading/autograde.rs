//! AutoGradeOrchestrationService. The OSS CedarClient has no grade_essay
//! transport. Completed attempts still return their cached grades verbatim.
use super::{Call, Env, JobError, R};
use canvas_core::yaml;
use canvas_jobs::progress;
use canvas_web_core::{
    routes::{modules::mastery_paths::cgi_unescape_html, speedgrader::common::json_to_ruby_yaml},
    stringex::strip_html_tags,
};
use serde_json::Value;

fn normalized(text: &str) -> String {
    text.replace(['‘', '’'], "'")
        .replace(['“', '”'], "\"")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn grading_error(essay: &str, missing: &[&str]) -> &'static str {
    let plain = strip_html_tags(&cgi_unescape_html(&strip_html_tags(essay)));
    if plain.trim().is_empty() {
        return "No essay submission found after removing text between <>";
    }
    if plain
        .lines()
        .filter(|l| !l.trim_start().starts_with("####"))
        .flat_map(str::split_whitespace)
        .take(5)
        .count()
        < 5
    {
        return "Submission must be at least 5 words long";
    }
    if [
        ["Exit Ticket Prompt", "Preparation", "Time", "Participation"].as_slice(),
        &["Peer Review"],
        &["Description of criterion"],
    ]
    .iter()
    .any(|template| missing.iter().all(|desc| template.contains(desc)))
    {
        return "Rubric criteria not descriptive enough";
    }
    "uninitialized constant GradeService::InstructureMiscPlugin"
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [
        R::ActiveRecord {
            class: p,
            id: progress,
        },
        R::ActiveRecord {
            class: s,
            id: submission,
        },
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Missing progress or submission"));
    };
    if p != "Progress" || s != "Submission" {
        return Err(JobError::new("Invalid grading records"));
    }
    let pool = env.pool;
    let (rubric,body,result_id,data): (Option<String>,Option<String>,Option<i64>,Option<String>)=sqlx::query_as("SELECT r.data,
      CASE WHEN s.submission_type='online_upload' THEN
      (SELECT string_agg(st.text,E'\\n\\n' ORDER BY st.id) FROM submission_texts st WHERE st.submission_id=s.id AND st.attempt=s.attempt)
      ELSE s.body END,g.id,g.grade_data::text
      FROM submissions s LEFT JOIN rubric_associations a ON a.association_id=s.assignment_id
        AND a.association_type='Assignment' AND a.purpose='grading'
      LEFT JOIN rubrics r ON r.id=a.rubric_id LEFT JOIN auto_grade_results g ON g.submission_id=s.id AND g.attempt=s.attempt
      WHERE s.id=$1 ORDER BY a.created_at LIMIT 1").bind(submission).fetch_optional(pool).await?.ok_or_else(||JobError::not_found("Submission"))?;
    let mut conn = pool.acquire().await?;
    let now = env.now();
    if let Some(raw) = rubric {
        let criteria = yaml::decode(&raw).map_err(|e| JobError::new(format!("{e:?}")))?;
        let data: Value = serde_json::from_str(data.as_deref().unwrap_or("[]"))
            .map_err(|e| JobError::new(format!("{e:?}")))?;
        let graded: Vec<_> = data
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| normalized(row["description"].as_str().unwrap_or_default()))
            .collect();
        let missing: Vec<_> = criteria
            .as_array()
            .unwrap_or_default()
            .iter()
            .filter_map(|row| row.get("description")?.as_str())
            .filter(|desc| !graded.contains(&normalized(desc)))
            .collect();
        if missing.is_empty() {
            if result_id.is_some() {
                let results = yaml::encode_ruby(&json_to_ruby_yaml(&data));
                sqlx::query(
                    "UPDATE progresses SET results=$2,message=NULL,updated_at=$3 WHERE id=$1",
                )
                .bind(progress)
                .bind(results)
                .bind(now)
                .execute(&mut *conn)
                .await?;
            }
            return Ok(());
        }
        if let Some(id) = result_id {
            let error = grading_error(body.as_deref().unwrap_or_default(), &missing);
            sqlx::query("UPDATE auto_grade_results SET grading_attempts=grading_attempts+1,error_message=$2,updated_at=$3 WHERE id=$1").bind(id).bind(format!("Grading failed: {error}")).bind(now).execute(&mut *conn).await?;
        }
    }
    progress::set_results(&mut conn, *progress, "--- []\n", now).await?;
    progress::set_message(
        &mut conn,
        *progress,
        "An error occurred while grading. Please try again later.",
        now,
    )
    .await?;
    progress::fire(&mut conn, *progress, progress::Event::Fail, now).await?;
    Ok(())
}
