//! SIS archives are read in memory. No archive path is used for a disk write.
use super::super::restore::put;
use super::*;
use canvas_db::files_store::{NewAttachment, insert_attachment};
use std::io::{Cursor, Read, Write};

fn err(e: impl std::fmt::Display) -> JobError {
    JobError::new(e.to_string())
}

type Input = (i64, String, File);

fn csv(headers: &[String], rows: &[Vec<String>]) -> Result<Vec<u8>, JobError> {
    let mut writer = csv::WriterBuilder::new().flexible(true).from_writer(Vec::new());
    writer.write_record(headers).map_err(err)?;
    for row in rows {
        writer.write_record(row).map_err(err)?;
    }
    writer.into_inner().map_err(err)
}

pub(super) fn entries(name: &str, bytes: Vec<u8>) -> Result<Vec<(String, Vec<u8>)>, JobError> {
    if !name.to_lowercase().ends_with(".zip") {
        return Ok(vec![(name.to_owned(), bytes)]);
    }
    // CanvasUnzip.default_limits counts the whole archive, including files
    // that will be skipped by SIS header detection.
    let mut remaining = (bytes.len() as u64).saturating_mul(100).min(50 << 30);
    let mut files = 0usize;
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(err)?;
    let mut output = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(err)?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        files += 1;
        if files > 100_000 {
            return Err(JobError::new("CanvasUnzip::FileLimitExceeded"));
        }
        if entry.size() > remaining {
            return Err(JobError::new("CanvasUnzip::SizeLimitExceeded"));
        }
        let Some(path) = entry.enclosed_name() else { continue };
        let name = path.to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        if lower.starts_with('.')
            || lower.contains("__macosx")
            || lower.contains("desktop db")
            || lower.contains("desktop df")
        {
            continue;
        }
        let mut contents = Vec::new();
        entry
            .by_ref()
            .take(remaining + 1)
            .read_to_end(&mut contents)
            .map_err(err)?;
        remaining = remaining
            .checked_sub(contents.len() as u64)
            .ok_or_else(|| JobError::new("CanvasUnzip::SizeLimitExceeded"))?;
        output.push((name, contents));
    }
    output.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(output)
}

impl Batch {
    async fn save_file(&self, env: &Env<'_>, name: &str, display: &str, bytes: &[u8]) -> Result<i64, JobError> {
        let storage =
            file_store::LocalStore::from_env(super::super::super::app().test_mode).map_err(|e| JobError::new(e.0))?;
        let filename = file_store::sanitize_filename(name.rsplit('/').next().unwrap_or(name));
        let row = insert_attachment(
            env.pool,
            &NewAttachment {
                context_type: "SisBatch",
                context_id: self.id,
                root_account_id: self.root,
                folder_id: None,
                user_id: None,
                filename: &filename,
                display_name: display,
                content_type: file_store::mimetype(&filename),
                uuid: &file_store::generate_uuid(),
                locked: false,
                file_state: "available",
                workflow_state: "processed",
                category: "uncategorized",
                namespace: Some(&format!("account_{}", self.root)),
                size: Some(bytes.len() as i64),
                md5: Some(&file_store::md5_hex(bytes)),
                now: env.now(),
            },
        )
        .await?;
        storage.write(row.id, &filename, bytes).map_err(err)?;
        Ok(row.id)
    }

    async fn read_files(
        &self,
        env: &Env<'_>,
        source: i64,
        entries: Vec<(String, Vec<u8>)>,
        mut downloads: Option<&mut Vec<V>>,
    ) -> Result<Vec<Input>, JobError> {
        let mut files = vec![];
        let institutional = tags::enabled(env, self.root).await?;
        for (mut name, bytes) in entries {
            if !name.to_lowercase().ends_with(".csv") {
                self.error(env, Some(&name), "Skipping unknown file type", false)
                    .await?;
                continue;
            }
            let mut file = match File::parse(&bytes, institutional) {
                Ok(Some(file)) => file,
                Ok(None) => continue,
                Err(message) => {
                    self.error(env, Some(&name), message, true).await?;
                    continue;
                }
            };
            let mut id = source;
            if file.rows.len() >= 100 {
                let mut seen = std::collections::HashSet::new();
                let mut unique: Vec<_> = file.rows.iter().rev().filter(|r| seen.insert(*r)).cloned().collect();
                if file.rows.len() - unique.len() >= 100 {
                    unique.reverse();
                    file.rows = unique;
                    name.truncate(name.len() - 4);
                    name.push_str("_deduplicated.csv");
                    id = self
                        .save_file(env, &name, &name, &csv(&file.headers, &file.rows)?)
                        .await?;
                }
            }
            if id == 0 {
                id = self.save_file(env, &name, &name, &bytes).await?;
            }
            if let Some(list) = downloads.as_deref_mut() {
                let private = |s: &String| matches!(s.as_str(), "password" | "ssha_password");
                let downloadable = if file.kind == "user" && file.headers.iter().any(private) {
                    let keep = |row: &[String]| {
                        file.headers
                            .iter()
                            .enumerate()
                            .filter(|(_, h)| !private(h))
                            .map(|(i, _)| row.get(i).cloned().unwrap_or_default())
                            .collect::<Vec<_>>()
                    };
                    let filtered = csv(
                        &keep(&file.headers),
                        &file.rows.iter().map(|r| keep(r)).collect::<Vec<_>>(),
                    )?;
                    let filename = format!("{}_filtered.csv", &name[..name.len() - 4]);
                    self.save_file(env, &filename, &filename, &filtered).await?
                } else {
                    id
                };
                list.push(V::Int(downloadable));
            }
            files.push((id, name, file));
        }
        Ok(files)
    }

    async fn threshold(&self, env: &Env<'_>, message: &str) -> Result<(), JobError> {
        sqlx::query("UPDATE sis_batches SET diffing_threshold_exceeded=true WHERE id=$1")
            .bind(self.id)
            .execute(env.pool)
            .await?;
        self.error(env, None, message, false).await
    }

    pub(super) async fn prepare(&mut self, env: &Env<'_>, id: i64) -> Result<Option<Vec<Input>>, JobError> {
        let (name, bytes) = attachment(env, id).await?;
        let source = if name.to_lowercase().ends_with(".zip") { 0 } else { id };
        let inputs = entries(&name, bytes)?;
        let previous:Option<(i64,i64,Option<i32>,i64)>=sqlx::query_as(
            "SELECT p.id,p.attachment_id,b.change_threshold,
              (SELECT count(*) FROM sis_batches s WHERE s.account_id=b.account_id AND s.diffing_data_set_identifier=b.diffing_data_set_identifier
                 AND s.id>p.id AND s.id<b.id AND s.diffing_threshold_exceeded AND s.workflow_state IN ('imported','imported_with_messages'))
             FROM sis_batches b JOIN sis_batches p ON p.account_id=b.account_id AND p.diffing_data_set_identifier=b.diffing_data_set_identifier
             WHERE b.id=$1 AND b.diffing_remaster IS NOT TRUE AND p.workflow_state IN ('imported','imported_with_messages') AND p.attachment_id IS NOT NULL
             ORDER BY CASE WHEN p.diffing_remaster OR p.generated_diff_id IS NOT NULL THEN p.created_at END DESC NULLS LAST,p.created_at LIMIT 1")
            .bind(self.id).fetch_optional(env.pool).await?;
        let mut downloads = vec![];
        let mut against = None;
        if let Some((prior, att, limit, skipped)) = previous {
            let maximum = canvas_db::settings::get(env.pool, "sis_diffing_max_skip")
                .await?
                .and_then(|s| s.parse().ok())
                .unwrap_or(5);
            if skipped > maximum {
                self.error(
                    env,
                    None,
                    "Too many consecutive batches exceeded the change threshold. A remaster is required.",
                    true,
                )
                .await?;
                return Ok(None);
            }
            let (old_name, old) = attachment(env, att).await?;
            let old = entries(&old_name, old)?;
            let size = |items: &[(String, Vec<u8>)]| items.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() as f64;
            if limit.is_some_and(|max| (1. - size(&inputs) / size(&old)).abs() * 100. > max as f64) {
                self.threshold(
                    env,
                    "Diffing not performed because file size difference exceeded threshold",
                )
                .await?;
            } else {
                let base = if old_name.to_lowercase().ends_with(".zip") {
                    0
                } else {
                    id
                };
                against = Some((prior, self.read_files(env, base, old, None).await?));
            }
        }
        let files = self.read_files(env, source, inputs, Some(&mut downloads)).await?;
        put(
            &mut self.data,
            "downloadable_attachment_ids",
            V::Array(downloads.clone()),
        )?;
        let Some((prior, old)) = against else {
            return Ok(Some(files));
        };
        if files.is_empty() {
            return Ok(None);
        }
        let mut output = vec![];
        let mut count = 0;
        for &(kind, _) in csv_file::TYPES {
            let current: Vec<_> = files.iter().filter(|f| f.2.kind == kind).collect();
            let prev: Vec<_> = old.iter().filter(|f| f.2.kind == kind).collect();
            if current.is_empty() {
                continue;
            }
            let matched = current.len() == prev.len()
                && (current.len() == 1
                    || (current
                        .iter()
                        .map(|f| &f.1)
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        == current.len()
                        && current.iter().all(|f| prev.iter().any(|p| f.1 == p.1))));
            if !prev.is_empty() && !matched {
                self.error(
                    env,
                    Some(&current[0].1),
                    &format!("Unable to perform diffing against mismatched previous and current {kind} imports"),
                    false,
                )
                .await?;
            }
            let option = |k| self.options.get(k).and_then(V::as_str).unwrap_or("");
            let status = match kind {
                "enrollment" => match option("diffing_drop_status") {
                    s @ ("inactive" | "completed" | "deleted_last_completed") => s,
                    _ => "deleted",
                },
                "user" if option("diffing_user_remove_status") == "suspended" => "suspended",
                _ => "deleted",
            };
            for (att, name, file) in current {
                if matched {
                    let previous = if prev.len() == 1 {
                        prev[0]
                    } else {
                        prev.iter().copied().find(|p| p.1 == *name).unwrap()
                    };
                    match file.diff(&previous.2, status) {
                        Ok(rows) => {
                            count += rows.len();
                            output.push((name.clone(), csv(&file.headers, &rows)?));
                            continue;
                        }
                        Err(reason) => {
                            self.error(env, Some(name), &format!("Couldn't generate diff: {reason}"), false)
                                .await?
                        }
                    }
                }
                output.push((name.clone(), attachment(env, *att).await?.1));
            }
        }
        if self
            .options
            .get("diff_row_count_threshold")
            .and_then(V::as_i64)
            .is_some_and(|v| count as i64 > v)
        {
            self.threshold(
                env,
                "Diffing not performed because difference row count exceeded threshold",
            )
            .await?;
            return Ok(Some(files));
        }
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, content) in &output {
            archive
                .start_file(name.as_str(), zip::write::SimpleFileOptions::default())
                .map_err(err)?;
            archive.write_all(content).map_err(err)?;
        }
        let zip = archive.finish().map_err(err)?.into_inner();
        let filename = format!(
            "sis_csv_diff_generator{}-{}-{}.zip",
            env.now().format("%Y%m%d"),
            std::process::id(),
            &file_store::generate_uuid()[..6]
        );
        let diff_id = self
            .save_file(env, &filename, &format!("sis_upload_diffed_{}.zip", self.id), &zip)
            .await?;
        sqlx::query("UPDATE sis_batches SET generated_diff_id=$2,diffing_threshold_exceeded=false WHERE id=$1")
            .bind(self.id)
            .bind(diff_id)
            .execute(env.pool)
            .await?;
        let mut diffed = vec![];
        let files = self.read_files(env, 0, output, Some(&mut diffed)).await?;
        downloads.extend(diffed.iter().cloned());
        put(&mut self.data, "downloadable_attachment_ids", V::Array(downloads))?;
        put(&mut self.data, "diffed_against_sis_batch_id", V::Int(prior))?;
        if !diffed.is_empty() {
            put(&mut self.data, "diffed_attachment_ids", V::Array(diffed))?;
        }
        Ok(Some(files))
    }
}
