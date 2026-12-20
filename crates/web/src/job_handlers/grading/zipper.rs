//! ContentZipper assembles submission downloads and static portfolios.
use super::{Call, Env, JobError, R, capture, portfolio, ruby_zip::Archive};
use canvas_core::yaml;
use canvas_db::{files_store as files, submissions_grading as grades};
use canvas_web_core::{file_store, redirect::html_escape};
use canvas_web_grading::routes::gradebook::grading_scope;
use chrono::NaiveDateTime;
use std::path::Path;

pub(super) struct Export {
    pub store: file_store::LocalStore,
    pub archive: Archive,
    pub now: NaiveDateTime,
    names: Vec<String>,
    id: i64,
    complete: bool,
}

impl Export {
    pub async fn include(
        &mut self,
        env: &Env<'_>,
        att: &files::AttachmentRow,
        name: &str,
    ) -> Result<(), JobError> {
        let name =
            files::make_unique_filename(&file_store::truncate_filename(name, 180), &self.names, 1);
        self.names.push(name.clone());
        let Some((id, file)) = file_store::resolve_storage_location(env.pool, att).await? else {
            return Ok(());
        };
        if Path::new(&file).file_name().and_then(|n| n.to_str()) != Some(&file) {
            return Err(JobError::new("Invalid content filename"));
        }
        if let Ok(bytes) = self.store.read(id, &file) {
            self.archive.add(&name, &bytes, self.now, true)?;
            self.complete = true;
        }
        Ok(())
    }

    async fn progress(&self, env: &Env<'_>, index: usize, count: usize) -> Result<(), JobError> {
        if count != 0 {
            sqlx::query("UPDATE attachments SET file_state=$2,updated_at=$3 WHERE id=$1 AND file_state IS DISTINCT FROM $2")
                .bind(self.id).bind(((index+1)*100/count).to_string()).bind(self.now).execute(env.pool).await?;
        }
        Ok(())
    }

    async fn assignment(
        &mut self,
        env: &Env<'_>,
        aid: i64,
        teacher: i64,
    ) -> Result<String, JobError> {
        let pool = env.pool;
        let a = grades::load_grading_assignment(pool, aid)
            .await?
            .ok_or_else(|| JobError::not_found("Assignment"))?;
        let (title,code,completed):(String,String,bool)=sqlx::query_as(
            "SELECT a.title,c.course_code,c.workflow_state='completed' FROM assignments a JOIN courses c ON c.id=a.context_id WHERE a.id=$1"
        ).bind(aid).fetch_one(pool).await?;
        let visible = if completed {
            None
        } else {
            Some(
                grading_scope(super::super::app(), env, a.context_id, teacher, true)
                    .await?
                    .visible,
            )
        };
        let anonymous = a.anonymous_grading
            && if a.moderated_grading {
                a.grades_published_at.is_none()
            } else {
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM submissions s JOIN enrollments e ON e.user_id=s.user_id AND e.course_id=s.course_id
                WHERE s.assignment_id=$1 AND s.workflow_state<>'deleted' AND s.posted_at IS NULL AND e.workflow_state='active' AND e.type='StudentEnrollment')")
            .bind(aid).fetch_one(pool).await?
            };
        let groups =
            !completed && a.group_category_id.is_some() && !a.grade_group_students_individually;
        let students:Vec<(i64,String,String)>=sqlx::query_as(
            "SELECT id,student,sortable FROM (
              SELECT s.id,u.name student,COALESCE(g.name,u.sortable_name,u.name) sortable,
              row_number() OVER(PARTITION BY g.id,CASE WHEN g.id IS NULL THEN s.user_id END ORDER BY s.id) n
              FROM submissions s JOIN users u ON s.user_id=u.id LEFT JOIN groups g ON $3 AND g.id=s.group_id
              WHERE s.assignment_id=$1 AND s.submission_type IN ('online_upload','online_url','online_text_entry')
              AND ($2::bigint[] IS NULL OR s.user_id=ANY($2))) submissions WHERE n=1 ORDER BY id"
        ).bind(aid).bind(visible).bind(groups).fetch_all(pool).await?;
        self.complete = students.is_empty();
        for (index, (id, student, sortable)) in students.iter().enumerate() {
            let sub = grades::load_submission_by_id(pool, *id)
                .await?
                .ok_or_else(|| JobError::not_found("Submission"))?;
            let late = if sub.late(self.now, None) {
                "LATE_"
            } else {
                ""
            };
            let base = if anonymous {
                format!(
                    "{late}anon_{}",
                    sub.anonymous_id.as_deref().unwrap_or_default()
                )
            } else {
                format!("{}_{late}{}", student_slug(sortable), sub.user_id)
            };
            match sub.submission_type.as_deref() {
                Some("online_upload") => {
                    for id in sub
                        .attachment_ids
                        .as_deref()
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|s| s.parse().ok())
                    {
                        let Some(att) = files::attachment_by_id(pool, id).await? else {
                            continue;
                        };
                        if att.file_state.as_deref() == Some("deleted") {
                            self.complete = true;
                            continue;
                        }
                        let display = att.display_name.as_deref().unwrap_or_default();
                        let name = format!("{base}_{id}_{}", attachment_slug(display));
                        self.include(env, &att, &name).await?;
                    }
                }
                Some(kind) => {
                    let link = kind == "online_url";
                    let name = if anonymous && !link {
                        "Anonymous User"
                    } else {
                        student.as_str()
                    };
                    let content = if link {
                        sub.url.as_deref()
                    } else {
                        sub.body.as_deref()
                    }
                    .unwrap_or_default();
                    let html = page(&title, name, link, content);
                    let suffix = if link { "link" } else { "text" };
                    self.archive.add(
                        &format!("{base}_{suffix}.html"),
                        html.as_bytes(),
                        self.now,
                        true,
                    )?;
                    self.complete = true;
                }
                None => {}
            }
            self.progress(env, index, students.len()).await?;
        }
        sqlx::query("UPDATE assignments SET submissions_downloads=COALESCE(submissions_downloads,0)+1,updated_at=$2 WHERE id=$1").bind(aid).bind(self.now).execute(pool).await?;
        Ok(format!("{}-{} submissions", short(&code), short(&title)))
    }

    async fn quiz(&mut self, env: &Env<'_>, quiz: i64, teacher: i64) -> Result<String, JobError> {
        let pool = env.pool;
        let (course,code,title):(i64,String,String)=sqlx::query_as("SELECT c.id,c.course_code,q.title FROM quizzes q JOIN courses c ON c.id=q.context_id WHERE q.id=$1").bind(quiz).fetch_one(pool).await?;
        let visible = grading_scope(super::super::app(), env, course, teacher, true)
            .await?
            .visible;
        let rows:Vec<(i64,String,String)>=sqlx::query_as(
            "SELECT u.id,COALESCE(u.sortable_name,u.name),qs.submission_data FROM quiz_submissions qs JOIN users u ON u.id=qs.user_id
             WHERE qs.quiz_id=$1 AND qs.user_id=ANY($2) AND qs.workflow_state IN ('complete','pending_review')
               AND NOT COALESCE(qs.was_preview,false) AND qs.submission_data IS NOT NULL ORDER BY qs.id"
        ).bind(quiz).bind(visible).fetch_all(pool).await?;
        let mut items = Vec::new();
        for (uid, name, raw) in rows {
            let student = name
                .replace(' ', "_")
                .to_lowercase()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .collect::<String>();
            let values = yaml::decode(&raw).map_err(|e| JobError::new(e.ruby_message()))?;
            for q in values.as_array().unwrap_or_default() {
                let qid = q
                    .get("question_id")
                    .and_then(|v| v.as_i64())
                    .unwrap_or_default();
                for id in q
                    .get("attachment_ids")
                    .and_then(|v| v.as_array())
                    .unwrap_or_default()
                {
                    if let Some(id) = id.as_i64().or_else(|| id.as_str()?.parse().ok()) {
                        items.push((id, format!("{student}{uid}_question_{qid}_{id}_")))
                    }
                }
            }
        }
        for (i, (id, prefix)) in items.iter().enumerate() {
            if let Some(att) = files::attachment_by_id(pool, *id).await? {
                self.include(
                    env,
                    &att,
                    &format!(
                        "{prefix}{}",
                        attachment_slug(att.display_name.as_deref().unwrap_or_default())
                    ),
                )
                .await?;
            }
            self.progress(env, i, items.len()).await?;
        }
        Ok(format!("{}-{title} submissions", short(&code)))
    }
}

fn short(s: &str) -> String {
    s.chars().take(30).collect()
}
fn student_slug(s: &str) -> String {
    let s = regex::Regex::new(r"_(\d+)_").unwrap().replace_all(s, "$1");
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .collect()
}
fn attachment_slug(s: &str) -> String {
    regex::Regex::new(r#"[\x00/\\:*?"<>|]+"#)
        .unwrap()
        .replace_all(s, "_")
        .into_owned()
}
fn page(title: &str, user: &str, link: bool, value: &str) -> String {
    let heading = format!("{title}: {user}");
    let refresh = if link {
        format!("  <meta http-equiv=\"Refresh\" content=\"0; url={value}\">\n")
    } else {
        String::new()
    };
    let content = if link {
        format!(
            "This submission was a url, we&#39;re taking you to the url link now.<br/>\n<a href=\"{}\">Click Here to go to the submission</a>",
            html_escape(value)
        )
    } else {
        format!(
            "<div style=\"width: 600px; margin: 20px auto; border: 1px solid #888; padding: 20px;\">\n  {value}\n</div>"
        )
    };
    let start = if link { "\n\n" } else { "\n\n\n" };
    format!(
        r#"{start}<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN"
        "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
  <meta http-equiv="Content-Type" content="text/html;charset=utf-8" />
{refresh}  <title>{heading}</title>
</head>
<body>
<h1>{heading}</h1>
{content}
</body>
</html>
"#
    )
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [R::ActiveRecord { class, id }, ..] = call.args.as_slice() else {
        return Err(JobError::new(
            "No attachment provided to ContentZipper.process_attachment",
        ));
    };
    if class != "Attachment" {
        return Err(JobError::not_found("Attachment"));
    }
    let pool = env.pool;
    let now = env.now();
    let att = files::attachment_by_id(pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    // The initial update_attribute skips validation. Assignment and quiz
    // exports then call mark_attachment_as_zipping! (save!).
    let root = if att.root_account_id.is_none()
        && matches!(att.context_type.as_deref(), Some("Assignment" | "Quizzes::Quiz"))
    {
        canvas_jobs::worker::job_root_account(env.pool).await?
    } else {
        None
    };
    sqlx::query("UPDATE attachments SET workflow_state='zipping',updated_at=$2,root_account_id=COALESCE(root_account_id,$3) WHERE id=$1")
        .bind(id)
        .bind(now)
        .bind(root)
        .execute(pool)
        .await?;
    let result=async{
        let mut out=Export{store:file_store::LocalStore::from_env(env.local).map_err(|e|JobError::new(e.0))?,archive:Archive::default(),now,names:Vec::new(),id:*id,complete:false};
        let Some(context)=att.context_id else{return Ok(())};
        let user=att.user_id.unwrap_or_default();
        let title=match att.context_type.as_deref(){
            Some("Assignment")=>out.assignment(env,context,user).await?,
            Some("Quizzes::Quiz")=>out.quiz(env,context,user).await?,
            Some("Eportfolio")=>{let title=portfolio::export(env,&mut out,context,user).await?;out.complete=true;title}
            _=>return Ok(())
        };
        if !out.complete{
            sqlx::query("UPDATE attachments SET workflow_state='errored' WHERE id=$1").bind(id).execute(pool).await?;
            return Ok(())
        }
        let base=title.replace(' ',"_").chars().filter(|c|c.is_ascii_alphanumeric()||matches!(c,'_'|'-')).collect::<String>();
        let name=stored_name(&format!("{base}.zip"),now)?;
        let data=out.archive.finish()?;
        out.store.write(*id,&name,&data).map_err(|e|JobError::new(e.to_string()))?;
        sqlx::query("UPDATE attachments SET filename=$2,content_type='application/zip',size=$3,md5=$4,workflow_state='zipped',file_state='available',updated_at=$5 WHERE id=$1")
            .bind(id).bind(name).bind(data.len() as i64).bind(file_store::md5_hex(&data)).bind(now).execute(pool).await?;
        match att.context_type.as_deref(){
            Some("Quizzes::Quiz")=>{
                sqlx::query("UPDATE quizzes SET updated_at=$2 WHERE id=$1").bind(context).bind(now).execute(pool).await?;
            }
            Some("Eportfolio")=>{
                let root=canvas_db::accounts::special(pool,"default").await?.ok_or_else(||JobError::not_found("Account"))?;
                sqlx::query("UPDATE attachments SET root_account_id=COALESCE(root_account_id,$2) WHERE id=$1").bind(id).bind(root.id).execute(pool).await?;
                sqlx::query("UPDATE eportfolios SET updated_at=$2 WHERE id=$1").bind(context).bind(now).execute(pool).await?;
            }
            _=>{}
        }
        Ok::<(),JobError>(())
    }.await;
    if let Err(error) = result {
        capture::capture(
            env,
            "RuntimeError",
            &error.message,
            vec![(
                yaml::Value::Str("message".into()),
                yaml::Value::Str("Content zipping failed".into()),
            )],
        )
        .await?;
        sqlx::query(
            "UPDATE attachments SET workflow_state='to_be_zipped',updated_at=$2 WHERE id=$1",
        )
        .bind(id)
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// AttachmentFu prefixes replacement data on a persisted attachment.
pub(super) fn stored_name(name: &str, now: NaiveDateTime) -> Result<String, JobError> {
    let mut nonce = [0; 4];
    getrandom::fill(&mut nonce).map_err(|e| JobError::new(e.to_string()))?;
    Ok(file_store::sanitize_filename(&format!(
        "{}_{}__{name}",
        now.and_utc().timestamp(),
        u32::from_le_bytes(nonce) % 1000
    )))
}
