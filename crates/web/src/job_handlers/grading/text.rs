//! Index the current attempt's editor body or uploaded documents.
use super::{Call, Env, JobError, R};
use canvas_web_core::{file_store, routes::modules::mastery_paths::cgi_unescape_html};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::LazyLock,
};

fn has_file(body: &str) -> bool {
    static FILE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"<(img|a)[^>]+(data-api-returntype="File"|class="instructure_file_link")[^>]*>"#,
        )
        .unwrap()
    });
    FILE.is_match(&cgi_unescape_html(&body.replace("\\\"", "\"")))
}

struct Limits {
    memory: u64,
    seconds: f64,
}
impl Limits {
    // Both parsers operate on untrusted uploads. Bound process memory, elapsed
    // time and captured output, and never expand an archive into a directory.
    fn read(&self, program: &str, args: &[&str]) -> Option<String> {
        let mut child = Command::new("timeout")
            .arg("--kill-after=1")
            .arg(self.seconds.to_string())
            .arg("prlimit")
            .arg(format!("--as={}", self.memory))
            .arg("--")
            .arg(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut bytes = Vec::new();
        let cap = self.memory.min(64 * 1024 * 1024);
        let read = child.stdout.take()?.take(cap + 1).read_to_end(&mut bytes);
        if read.is_err() || bytes.len() as u64 > cap {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        if !child.wait().ok()?.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&bytes).replace('\u{fffd}', ""))
    }
    fn extract(&self, path: &Path, mime: &str) -> Option<(String, bool)> {
        let path = path.canonicalize().ok()?;
        let name = path.to_str()?;
        let (mut text, images) = match mime {
            "application/pdf" => {
                let text = self.read("pdftotext", &["-layout", name, "-"])?;
                let images = self
                    .read("pdfimages", &["-list", name])?
                    .lines()
                    .skip(2)
                    .any(|s| !s.is_empty());
                (
                    text.trim_end_matches('\x0c')
                        .split('\x0c')
                        .map(str::trim_end)
                        .collect::<Vec<_>>()
                        .join("\n"),
                    images,
                )
            }
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            | "application/x-docx" => {
                let xml = self.read("unzip", &["-p", name, "word/document.xml"])?;
                let doc = roxmltree::Document::parse(&xml).ok()?;
                let text = doc
                    .descendants()
                    .filter(|x| x.has_tag_name("p"))
                    .map(|p| {
                        p.descendants()
                            .filter(|x| x.has_tag_name("t"))
                            .filter_map(|t| t.text())
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let images = self
                    .read("unzip", &["-Z1", name])?
                    .lines()
                    .any(|s| s.starts_with("word/media/"));
                (text, images)
            }
            _ => return None,
        };
        text.retain(|c| !matches!(c,'\x00'..='\x08'|'\x0b'|'\x0c'|'\x0e'..='\x1f'|'\x7f'));
        (!text.trim().is_empty()).then_some((text, images))
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, class } = &call.receiver else {
        return Err(JobError::new("Invalid submission"));
    };
    let pool = env.pool;
    let sub = canvas_db::submissions_grading::load_submission_by_id(pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    let Some(attempt) = sub.attempt else {
        return Ok(());
    };
    let mut docs = Vec::new();
    let mut attachments = Vec::new();
    if sub.submission_type.as_deref() == Some("online_upload")
        && let Some(site) = canvas_db::accounts::special(pool, "site_admin").await?
    {
        let flags = canvas_flags::Env {
            pool,
            registry: env.flags,
            local: env.local,
            site_admin_id: Some(site.id),
            domain_root_account_id: sub.root_account_id,
        };
        let target = canvas_flags::Target::existing(
            &flags,
            canvas_db::feature_flags::ContextRef::Account(site.id),
        )
        .await?;
        if flags
            .feature_enabled(&target, "grading_assistance_file_uploads")
            .await?
        {
            let mut ids = sub
                .attachment_ids
                .as_deref()
                .unwrap_or_default()
                .split(',')
                .filter_map(|s| s.trim().parse::<i64>().ok())
                .collect::<Vec<_>>();
            ids.extend(sub.attachment_id);
            attachments = canvas_db::files_store::attachments_by_ids(pool, &ids).await?;
        }
    }
    if attachments.is_empty() {
        if let Some(body) = sub.body.filter(|s| !s.trim().is_empty()) {
            docs.push((None, has_file(&body), body))
        }
    } else {
        let store = file_store::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
        let memory = canvas_db::settings::get(pool, "attachment_calculate_words_memory_limit")
            .await?
            .and_then(|v| v.parse().ok())
            .unwrap_or(4u64 << 30);
        let seconds = canvas_db::settings::get(pool, "attachment_calculate_words_time_limit")
            .await?
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n > 0.0)
            .unwrap_or(180.0);
        for file in attachments {
            let Some((path_id, name)) = file_store::resolve_storage_location(pool, &file).await?
            else {
                continue;
            };
            if Path::new(&name).file_name().and_then(|s| s.to_str()) != Some(name.as_str()) {
                continue;
            }
            let path = store.full_filename(path_id, &name);
            let mime = file.content_type.unwrap_or_default();
            if let Ok(Some((text, images))) = tokio::task::spawn_blocking(move || {
                Limits { memory, seconds }.extract(&path, &mime)
            })
            .await
            {
                docs.push((Some(file.id), images, text));
            }
        }
    }
    if docs.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for (file, images, text) in docs {
        let index = if file.is_some() {
            "(submission_id,attachment_id,attempt) WHERE attachment_id IS NOT NULL"
        } else {
            "(submission_id,attempt) WHERE attachment_id IS NULL"
        };
        let sql=format!("INSERT INTO public.submission_texts (submission_id,attachment_id,root_account_id,text,contains_images,attempt,updated_at,created_at,submission_type)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$7,$8) ON CONFLICT {index}
            DO UPDATE SET text=excluded.text,contains_images=excluded.contains_images,updated_at=excluded.updated_at,
                created_at=excluded.created_at,submission_type=excluded.submission_type,root_account_id=excluded.root_account_id");
        if let Err(error) = sqlx::query(&sql)
            .bind(id)
            .bind(file)
            .bind(sub.root_account_id)
            .bind(text)
            .bind(images)
            .bind(attempt)
            .bind(env.now())
            .bind(&sub.submission_type)
            .execute(&mut *tx)
            .await
        {
            tracing::error!(submission_id=id, %error, "Failed to upsert SubmissionText records");
            tx.rollback().await?;
            return Ok(());
        }
    }
    tx.commit().await?;
    Ok(())
}
