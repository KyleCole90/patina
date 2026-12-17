//! Index the current attempt's editor body or uploaded documents.
use crate::{file_store, routes::modules::mastery_paths::cgi_unescape_html};
use canvas_jobs::worker::{Env, JobError};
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

pub async fn extract(env: &Env<'_>, id: i64, class: &str) -> Result<(), JobError> {
    let pool = env.pool;
    let sub = canvas_db::submissions_grading::load_submission_by_id(pool, id)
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
            let linked =
                canvas_db::speedgrader_rows::submission_attachment_associations(pool, &[id], &ids)
                    .await?;
            ids.retain(|file| linked.contains(&(id, *file)));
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
    if let Err(error) = canvas_db::submission_callbacks::save_extracted_text(
        pool,
        id,
        sub.root_account_id,
        sub.submission_type.as_deref(),
        attempt,
        docs,
        env.now(),
    )
    .await
    {
        tracing::error!(submission_id=id, %error, "Failed to upsert SubmissionText records");
    }
    Ok(())
}

pub async fn read_or_extract(env: &Env<'_>, id: i64, attempt: i32) -> Result<String, JobError> {
    use canvas_db::submission_callbacks::extracted_text;
    let (text, images) = extracted_text(env.pool, id, attempt).await?;
    if !text.trim().is_empty() || images {
        return Ok(text);
    }
    extract(env, id, "Submission").await?;
    Ok(extracted_text(env.pool, id, attempt).await?.0)
}
