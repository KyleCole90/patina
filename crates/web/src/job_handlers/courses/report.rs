//! CourseReport#run_report and CoursePaceDocxGenerator.
use super::{Call, Env, JobError, R};
use canvas_db::{civil_date::CivilDate, files_store as files};
use canvas_jobs::progress::{self, Event};
use canvas_web_core::{
    ctx::{Clock, Ctx, random_alnum},
    file_store as fs,
    routes::migrations::{hash_get, yaml_hash_entries},
};
use canvas_web_modules::routes::pacing::report::{Report, load};
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) const TAG: &str = "CourseReport#run_report";

fn io_error(e: impl std::fmt::Display) -> JobError {
    JobError::new(e.to_string())
}

fn date(d: CivilDate) -> String {
    format!("{:02}/{:02}/{:04}", d.month(), d.day(), d.year())
}

fn text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn document(xml: &str, data: &Report) -> Option<String> {
    // The bundled templates have one sample module and a two-row calendar.
    // Keep the Word layout and repeat the template rows for the actual data.
    let (header, tail) = xml.split_once("<w:tbl>")?;
    let (module, tail) = tail.split_once("</w:tbl>")?;
    let (spacing, tail) = tail.split_once("<w:tbl>")?;
    let (calendar, footer) = tail.split_once("</w:tbl>")?;
    let (module_head, row) = module.rsplit_once("<w:tr>")?;
    let (row, _) = row.split_once("</w:tr>")?;
    let (_, last) = row.rsplit_once("<w:p ")?;
    let (last, _) = last.split_once("</w:p>")?;
    let blank = last.replace(
        "<w:t xml:space=\"preserve\">[published/ unpublished]</w:t>",
        "<w:t xml:space=\"preserve\"/>",
    );
    let duration = data.end.julian_day() - data.start.julian_day();
    let count: usize = data.modules.iter().map(|(_, items)| items.len()).sum();
    let mut out = header
        .replace(
            "[MM/DD/YYYY] Start Date",
            &format!("{} Start Date", date(data.start)),
        )
        .replace(
            "[MM/DD/YYYY] End Date",
            &format!("{} End Date", date(data.end)),
        )
        .replace("[x] Assignments", &format!("{count} Assignments"))
        .replace(
            "[x] weeks, [x] days",
            &format!(
                "{} weeks, {} days",
                duration.div_euclid(7),
                duration.rem_euclid(7)
            ),
        )
        .replace("[x] students in this section", &data.status)
        .replace("[On Pace/ Off Pace]", &data.status)
        .replace("[Section Name]", &text(&data.name))
        .replace("[Student Name]", &text(&data.name))
        .replace("[Course Name]", &text(&data.course));
    out.push_str(spacing);
    for (name, items) in &data.modules {
        out.push_str("<w:tbl>");
        out.push_str(&module_head.replace("[Module Name]", &text(name)));
        for item in items {
            out.push_str("<w:tr>");
            out.push_str(
                &row.replace("[X]", &item.duration.to_string())
                    .replace("MM/DD/YYYY", &date(item.due))
                    .replace(
                        "[published/ unpublished]",
                        if item.published {
                            "Published"
                        } else {
                            "Unpublished"
                        },
                    )
                    .replace("[x] Points", &item.points)
                    .replace("[Assignment Name]", &format!("{} ", text(&item.title))),
            );
            out.push_str("</w:tr>");
        }
        out.push_str(&format!("</w:tbl><w:p {blank}</w:p>"));
    }
    let (head, calendar) = calendar.split_once("<w:tr>")?;
    let (row, _) = calendar.split_once("</w:tr>")?;
    out.push_str("<w:tbl>");
    out.push_str(head);
    for (title, start, end) in &data.blackouts {
        out.push_str("<w:tr>");
        out.push_str(
            &row.replace("MM/DD/YYYY", &format!("{}-{}", date(*start), date(*end)))
                .replace(
                    "Black Out Dates",
                    &format!("Black Out Dates: {}", text(title)),
                ),
        );
        out.push_str("</w:tr>");
    }
    out.push_str("<w:tr>");
    out.push_str(
        &row.replace("Black Out Dates", "Skipped Dates")
            .replace("MM/DD/YYYY", &text(&data.skipped)),
    );
    out.push_str("</w:tr></w:tbl>");
    out.push_str(footer);
    out.push('\n');
    Some(out)
}

fn pack(parts: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, JobError> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        zip.start_file(name, SimpleFileOptions::default())
            .map_err(io_error)?;
        zip.write_all(&bytes).map_err(io_error)?;
    }
    Ok(zip.finish().map_err(io_error)?.into_inner())
}

fn docx(data: &Report, student: bool) -> Result<Vec<u8>, JobError> {
    let template = if student {
        "IndividualCoursePace.docx"
    } else {
        "SectionCoursePace.docx"
    };
    let base = std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into());
    let path = std::path::PathBuf::from(base)
        .join("app/presenters/course_pacing/templates")
        .join(template);
    let mut zip =
        ZipArchive::new(std::fs::File::open(path).map_err(io_error)?).map_err(io_error)?;
    let mut parts = vec![];
    for i in 0..zip.len() {
        let mut part = zip.by_index(i).map_err(io_error)?;
        let mut bytes = vec![];
        part.read_to_end(&mut bytes).map_err(io_error)?;
        let name = part.name().map_err(io_error)?.into_owned();
        if matches!(name.as_str(), "word/document.xml" | "word/styles.xml") {
            let xml = String::from_utf8(bytes)
                .map_err(io_error)?
                .replace('\r', "\n");
            bytes = if name == "word/document.xml" {
                document(&xml, data).ok_or_else(|| JobError::new("Missing course pace tables"))?
            } else {
                format!("{xml}\n")
            }
            .into_bytes();
        }
        parts.push((name, bytes));
    }
    pack(parts)
}

async fn generate(env: &Env<'_>, report: i64, pid: i64) -> Result<i64, JobError> {
    let (course,user,root,params):(i64,i64,i64,Option<String>)=sqlx::query_as("SELECT course_id,user_id,root_account_id,parameters FROM course_reports WHERE id=$1")
        .bind(report).fetch_one(env.pool).await?;
    let account = canvas_db::accounts::find(env.pool, root)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let ctx = Ctx::for_service(
        super::super::app(),
        Clock::Frozen(env.now().and_utc()),
        account,
    );
    let call = canvas_web_core::api::Call {
        ctx,
        params: Default::default(),
        enc: Default::default(),
        origin: String::new(),
    };
    let params = yaml_hash_entries(params.as_deref());
    let mut documents: Vec<(String, Vec<u8>)> = vec![];
    for (key, student) in [("section_ids", false), ("enrollment_ids", true)] {
        let Some(R::Array(ids)) = hash_get(&params, key) else {
            continue;
        };
        let mut keys: Vec<i64> = ids
            .iter()
            .filter_map(|v| match v {
                R::Int(id) => Some(*id),
                R::Str(s) => s.parse().ok(),
                _ => None,
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();
        for (idx, id) in keys.iter().enumerate() {
            let Some(data) = load(&call, course, *id, student)
                .await
                .map_err(|e| JobError::new(e.0))?
            else {
                continue;
            };
            super::db::set_progress_completion(
                &mut *env.pool.acquire().await?,
                pid,
                100. * idx as f64 / (keys.len() + 1) as f64,
            )
            .await?;
            let name = if student {
                format!("{}'s_Pace.docx", data.name)
            } else {
                format!("{}_Section_Pace.docx", data.name)
            };
            let bytes = docx(&data, student)?;
            if let Some(existing) = documents.iter_mut().find(|(n, _)| n == &name) {
                existing.1 = bytes;
            } else {
                documents.push((name, bytes));
            }
        }
    }
    let (name, bytes) = match documents.len() {
        0 => return Err(JobError::new("No course paces selected")),
        1 => documents.pop().unwrap(),
        _ => {
            for (name, _) in &mut documents {
                *name = name.replace(['/', '\\'], "_");
            }
            ("course_pace.zip".into(), pack(documents)?)
        }
    };
    let (prefix, ext) = if name == "course_pace.zip" {
        ("course_paces".into(), "zip")
    } else {
        (
            name.trim_end_matches(".docx")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                .collect::<String>(),
            "docx",
        )
    };
    let filename = fs::sanitize_filename(&format!(
        "{prefix}{}-{}-{}.{ext}",
        env.now().format("%Y%m%d"),
        std::process::id(),
        random_alnum(6).to_lowercase()
    ));
    let store = fs::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    // CoursePaceDocxGenerator passes the display filename as the second
    // UploadedFile argument, which Canvas stores as the content type.
    let att_root = crate::job_handlers::attachment_root(env.pool, root).await?;
    let row = files::insert_attachment_at_position(
        env.pool,
        &files::NewAttachment {
            context_type: "CourseReport",
            context_id: report,
            root_account_id: att_root,
            folder_id: None,
            user_id: Some(user),
            filename: &filename,
            display_name: &name,
            content_type: &name,
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(bytes.len() as i64),
            md5: Some(&fs::md5_hex(&bytes)),
            now: env.now(),
        },
        None,
    )
    .await?;
    if let Err(error) = store.store_attachment(env.pool, &row, &bytes, env.now()).await {
        sqlx::query("DELETE FROM attachments WHERE id=$1")
            .bind(row.id)
            .execute(env.pool)
            .await?;
        return Err(io_error(error));
    }
    Ok(row.id)
}

pub(super) async fn perform(env: &Env<'_>, job: &Call) -> Result<(), JobError> {
    let (R::ActiveRecord { class, id }, [R::ActiveRecord { class: p, id: pid }]) =
        (&job.receiver, job.args.as_slice())
    else {
        return Err(JobError::new("Expected CourseReport and Progress"));
    };
    if class != "CourseReport" || p != "Progress" {
        return Err(JobError::new("Invalid course report job"));
    }
    let kind:String=sqlx::query_scalar("UPDATE course_reports SET workflow_state='running',start_at=$2,updated_at=$2,
        job_ids=CASE WHEN $3=ANY(job_ids) THEN job_ids ELSE array_append(job_ids,$3) END WHERE id=$1 RETURNING report_type")
        .bind(id).bind(env.now()).bind(job.job_id).fetch_optional(env.pool).await?.ok_or_else(||JobError::not_found("CourseReport"))?;
    let outcome = if kind == "course_pace_docx" {
        generate(env, *id, *pid).await.map(Some)
    } else {
        Ok(None)
    };
    let mut tx = env.pool.begin().await?;
    match outcome {
        Ok(attachment) => {
            sqlx::query("UPDATE course_reports SET workflow_state='complete',attachment_id=COALESCE($2,attachment_id),updated_at=$3,end_at=$3 WHERE id=$1")
                .bind(id).bind(attachment).bind(env.now()).execute(&mut *tx).await?;
            super::db::set_progress_completion(&mut tx, *pid, 100.).await?;
        }
        Err(error) => {
            let message = format!("Generating the report, {kind}, failed\n{}", error.message);
            sqlx::query("UPDATE course_reports SET workflow_state='error',message=$2,updated_at=$3,end_at=$3 WHERE id=$1")
                .bind(id).bind(message).bind(env.now()).execute(&mut *tx).await?;
            progress::fire(&mut tx, *pid, Event::Fail, env.now()).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
