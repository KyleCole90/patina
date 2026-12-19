//! SIS archives and CSVs are streamed to and from disk in bounded chunks.
//! Archive entry names are never used as filesystem paths.
use super::super::restore::put;
use super::*;
use canvas_db::files_store::{NewAttachment, insert_attachment};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const CHUNK_SIZE: usize = 64 * 1024;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn err(e: impl std::fmt::Display) -> JobError {
    JobError::new(e.to_string())
}

pub(super) struct TempDir(PathBuf);

impl TempDir {
    pub(super) fn new(prefix: &str) -> Result<Self, JobError> {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(err)?;
        Ok(Self(dir))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Md5Hasher {
    state: [u32; 4],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Md5Hasher {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            buf: [0; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
            14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10,
            15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8,
            0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340,
            0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87,
            0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
            0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039,
            0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92,
            0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
            0xeb86d391,
        ];
        let mut m = [0u32; 16];
        for (i, w) in block.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let block: [u8; 64] = data[..64].try_into().unwrap();
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finish(mut self) -> String {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_le_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = String::with_capacity(32);
        for word in self.state {
            for b in word.to_le_bytes() {
                use std::fmt::Write as _;
                let _ = write!(out, "{b:02x}");
            }
        }
        out
    }
}

pub(super) fn stream_size_and_md5(path: &Path) -> Result<(u64, String), JobError> {
    let mut file = std::fs::File::open(path).map_err(err)?;
    let mut hasher = Md5Hasher::new();
    let mut buf = [0u8; CHUNK_SIZE];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok((total, hasher.finish()))
}

pub(super) async fn attachment_path(env: &Env<'_>, id: i64) -> Result<(String, PathBuf), JobError> {
    let att = canvas_db::files_store::attachment_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    let (path_id, filename) = file_store::resolve_storage_location(env.pool, &att)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    let storage = file_store::LocalStore::from_env(super::super::super::app().test_mode)
        .map_err(|e| JobError::new(e.0))?;
    let full = storage.full_filename(path_id, &filename);
    if !full.is_file() {
        return Err(JobError::new(format!("Attachment file missing: {}", full.display())));
    }
    if let Some(digest) = att.md5.as_deref().filter(|d| !d.is_empty()) {
        let (_, actual) = stream_size_and_md5(&full)?;
        if digest != actual {
            return Err(JobError::new("Attachment integrity check failed"));
        }
    }
    Ok((att.display_name.unwrap_or(filename), full))
}

fn is_ignored_entry(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with('.')
        || lower.contains("__macosx")
        || lower.contains("desktop db")
        || lower.contains("desktop df")
}

pub(super) struct ExtractedEntry {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
}

pub(super) fn uncompressed_size(name: &str, path: &Path) -> Result<u64, JobError> {
    let archive_len = std::fs::metadata(path).map_err(err)?.len();
    if !name.to_lowercase().ends_with(".zip") {
        return Ok(archive_len);
    }
    let mut remaining = archive_len.saturating_mul(100).min(50 << 30);
    let mut files = 0usize;
    let mut total = 0u64;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).map_err(err)?).map_err(err)?;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(err)?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        files += 1;
        if files > 100_000 {
            return Err(JobError::new("CanvasUnzip::FileLimitExceeded"));
        }
        let sz = entry.size();
        if sz > remaining {
            return Err(JobError::new("CanvasUnzip::SizeLimitExceeded"));
        }
        let Some(enclosed) = entry.enclosed_name() else { continue };
        let entry_name = enclosed.to_string_lossy();
        if is_ignored_entry(&entry_name) {
            continue;
        }
        remaining -= sz;
        total = total.saturating_add(sz);
    }
    Ok(total)
}

pub(super) fn extract_entries(name: &str, path: &Path, dir: &Path) -> Result<Vec<ExtractedEntry>, JobError> {
    let archive_len = std::fs::metadata(path).map_err(err)?.len();
    if !name.to_lowercase().ends_with(".zip") {
        return Ok(vec![ExtractedEntry {
            name: name.to_owned(),
            path: path.to_path_buf(),
            size: archive_len,
        }]);
    }
    // CanvasUnzip.default_limits counts the whole archive, including files
    // that will be skipped by SIS header detection.
    let mut remaining = archive_len.saturating_mul(100).min(50 << 30);
    let mut files = 0usize;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).map_err(err)?).map_err(err)?;
    std::fs::create_dir_all(dir).map_err(err)?;
    let mut output = Vec::new();
    let mut buf = [0u8; CHUNK_SIZE];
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
        let Some(enclosed) = entry.enclosed_name() else { continue };
        let entry_name = enclosed.to_string_lossy().into_owned();
        if is_ignored_entry(&entry_name) {
            continue;
        }
        let dest = dir.join(format!("entry_{i}.dat"));
        let mut out = BufWriter::with_capacity(CHUNK_SIZE, std::fs::File::create(&dest).map_err(err)?);
        let mut written = 0u64;
        loop {
            let n = entry.read(&mut buf).map_err(err)?;
            if n == 0 {
                break;
            }
            let n64 = n as u64;
            remaining = remaining
                .checked_sub(n64)
                .ok_or_else(|| JobError::new("CanvasUnzip::SizeLimitExceeded"))?;
            out.write_all(&buf[..n]).map_err(err)?;
            written += n64;
        }
        out.flush().map_err(err)?;
        output.push(ExtractedEntry {
            name: entry_name,
            path: dest,
            size: written,
        });
    }
    output.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(output)
}

pub(super) struct Input {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    pub meta: csv_file::FileMeta,
}

impl Batch {
    async fn save_from_path(&self, env: &Env<'_>, name: &str, display: &str, src: &Path) -> Result<i64, JobError> {
        let storage =
            file_store::LocalStore::from_env(super::super::super::app().test_mode).map_err(|e| JobError::new(e.0))?;
        let filename = file_store::sanitize_filename(name.rsplit('/').next().unwrap_or(name));
        let content_type = file_store::mimetype(&filename);
        let shard = active_shard(env, self.shard).await?;
        let att_root = crate::job_handlers::attachment_root(env.pool, self.root).await?;
        let namespace = format!("account_{}", global_id(shard, att_root));
        let (size, md5) = stream_size_and_md5(src)?;
        let existing_roots: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, filename FROM attachments
             WHERE md5 = $1 AND namespace = $2 AND root_attachment_id IS NULL
               AND content_type = $3 AND instfs_uuid IS NULL
               AND filename IS NOT NULL AND workflow_state <> 'pending_upload'
             ORDER BY id",
        )
        .bind(&md5)
        .bind(&namespace)
        .bind(content_type)
        .fetch_all(env.pool)
        .await?;
        let existing_root = existing_roots
            .into_iter()
            .find(|(eid, ef)| storage.full_filename(*eid, ef).is_file());
        let stored_filename = existing_root
            .as_ref()
            .map_or(filename.as_str(), |(_, ef)| ef.as_str());
        let row = insert_attachment(
            env.pool,
            &NewAttachment {
                context_type: "SisBatch",
                context_id: self.id,
                root_account_id: att_root,
                folder_id: None,
                user_id: None,
                filename: stored_filename,
                display_name: display,
                content_type,
                uuid: &file_store::generate_uuid(),
                locked: false,
                file_state: "available",
                workflow_state: "processed",
                category: "uncategorized",
                namespace: Some(&namespace),
                size: Some(size as i64),
                md5: Some(&md5),
                now: env.now(),
            },
        )
        .await?;
        if let Some((root_id, _)) = existing_root {
            sqlx::query("UPDATE attachments SET root_attachment_id = $2 WHERE id = $1")
                .bind(row.id)
                .bind(root_id)
                .execute(env.pool)
                .await?;
        } else {
            let dest = storage.full_filename(row.id, &filename);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(err)?;
            }
            let mut reader = BufReader::with_capacity(CHUNK_SIZE, std::fs::File::open(src).map_err(err)?);
            let mut writer = BufWriter::with_capacity(CHUNK_SIZE, std::fs::File::create(&dest).map_err(err)?);
            std::io::copy(&mut reader, &mut writer).map_err(err)?;
            writer.flush().map_err(err)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644));
            }
        }
        Ok(row.id)
    }

    async fn read_files(
        &self,
        env: &Env<'_>,
        source: i64,
        entries: Vec<ExtractedEntry>,
        dir: &Path,
        mut downloads: Option<&mut Vec<V>>,
    ) -> Result<Vec<Input>, JobError> {
        let mut files = vec![];
        let institutional = tags::enabled(env, self.root).await?;
        for (idx, mut entry) in entries.into_iter().enumerate() {
            let mut id = source;
            let is_csv = entry.name.to_lowercase().ends_with(".csv");
            if is_csv {
                let dedup_path = dir.join(format!("dedup_{idx}.csv"));
                if csv_file::dedup_csv_path(&entry.path, &dedup_path).map_err(JobError::new)? {
                    entry.name.truncate(entry.name.len() - 4);
                    entry.name.push_str("_deduplicated.csv");
                    entry.size = std::fs::metadata(&dedup_path).map_err(err)?.len();
                    entry.path = dedup_path;
                    id = 0;
                }
            }
            if id == 0 && entry.size > 0 {
                id = self
                    .save_from_path(env, &entry.name, &entry.name, &entry.path)
                    .await?;
            }
            if !is_csv {
                self.error(env, Some(&entry.name), "Skipping unknown file type", false)
                    .await?;
                continue;
            }
            let meta = match csv_file::inspect_path(&entry.path, institutional) {
                Ok(Some(meta)) => meta,
                Ok(None) => continue,
                Err(message) => {
                    self.error(env, Some(&entry.name), message, true).await?;
                    continue;
                }
            };
            if let Some(list) = downloads.as_deref_mut() {
                let private = |s: &String| matches!(s.as_str(), "password" | "ssha_password");
                let downloadable = if meta.kind == "user" && meta.headers.iter().any(private) {
                    let filtered_path = dir.join(format!("filtered_{idx}.csv"));
                    csv_file::filter_columns_path(
                        &entry.path,
                        &filtered_path,
                        &meta.headers,
                        &["password", "ssha_password"],
                    )
                    .map_err(JobError::new)?;
                    let filename = format!("{}_filtered.csv", &entry.name[..entry.name.len() - 4]);
                    self.save_from_path(env, &filename, &filename, &filtered_path).await?
                } else {
                    id
                };
                if downloadable != 0 {
                    list.push(V::Int(downloadable));
                }
            }
            let stored_path = if id != 0 {
                attachment_path(env, id).await?.1
            } else {
                entry.path
            };
            files.push(Input {
                id,
                name: entry.name,
                path: stored_path,
                meta,
            });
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
        let tmp = TempDir::new("sis_prepare")?;
        let (name, path) = attachment_path(env, id).await?;
        let source = if name.to_lowercase().ends_with(".zip") { 0 } else { id };
        let cur_size = uncompressed_size(&name, &path)?;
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
            let ctrl = env.login_pool();
            let maximum = canvas_db::settings::get(&ctrl, "sis_diffing_max_skip")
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
            let (old_name, old_path) = attachment_path(env, att).await?;
            let old_size = uncompressed_size(&old_name, &old_path)?;
            if limit.is_some_and(|max| (1. - cur_size as f64 / old_size as f64).abs() * 100. > max as f64) {
                self.threshold(
                    env,
                    "Diffing not performed because file size difference exceeded threshold",
                )
                .await?;
            } else {
                let old_dir = tmp.path().join("old");
                std::fs::create_dir_all(&old_dir).map_err(err)?;
                let old_entries = extract_entries(&old_name, &old_path, &old_dir)?;
                let base = if old_name.to_lowercase().ends_with(".zip") { 0 } else { att };
                against = Some((prior, self.read_files(env, base, old_entries, &old_dir, None).await?));
            }
        }
        let cur_dir = tmp.path().join("cur");
        std::fs::create_dir_all(&cur_dir).map_err(err)?;
        let inputs = extract_entries(&name, &path, &cur_dir)?;
        let files = self
            .read_files(env, source, inputs, &cur_dir, Some(&mut downloads))
            .await?;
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
        let diff_dir = tmp.path().join("diff");
        std::fs::create_dir_all(&diff_dir).map_err(err)?;
        let mut output: Vec<ExtractedEntry> = vec![];
        let mut count = 0usize;
        let mut out_idx = 0usize;
        for &(kind, _) in csv_file::TYPES {
            let current: Vec<_> = files.iter().filter(|f| f.meta.kind == kind).collect();
            let prev: Vec<_> = old.iter().filter(|f| f.meta.kind == kind).collect();
            if current.is_empty() {
                continue;
            }
            let matched = current.len() == prev.len()
                && (current.len() == 1
                    || (current
                        .iter()
                        .map(|f| &f.name)
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        == current.len()
                        && current.iter().all(|f| prev.iter().any(|p| f.name == p.name))));
            if !prev.is_empty() && !matched {
                self.error(
                    env,
                    Some(&current[0].name),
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
            for item in current {
                out_idx += 1;
                if matched {
                    let previous = if prev.len() == 1 {
                        prev[0]
                    } else {
                        prev.iter().copied().find(|p| p.name == item.name).unwrap()
                    };
                    let diff_csv_path = diff_dir.join(format!("diff_{out_idx}.csv"));
                    match csv_file::diff_paths(
                        &item.meta,
                        &item.path,
                        &previous.meta,
                        &previous.path,
                        status,
                        &diff_csv_path,
                    ) {
                        Ok(rows) => {
                            count += rows;
                            let size = std::fs::metadata(&diff_csv_path).map_err(err)?.len();
                            output.push(ExtractedEntry {
                                name: item.name.clone(),
                                path: diff_csv_path,
                                size,
                            });
                            continue;
                        }
                        Err(reason) => {
                            self.error(
                                env,
                                Some(&item.name),
                                &format!("Couldn't generate diff: {reason}"),
                                false,
                            )
                            .await?
                        }
                    }
                }
                let size = std::fs::metadata(&item.path).map_err(err)?.len();
                output.push(ExtractedEntry {
                    name: item.name.clone(),
                    path: item.path.clone(),
                    size,
                });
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
        let zip_path = diff_dir.join("diff.zip");
        {
            let zip_file = BufWriter::with_capacity(CHUNK_SIZE, std::fs::File::create(&zip_path).map_err(err)?);
            let mut archive = zip::ZipWriter::new(zip_file);
            for item in &output {
                archive
                    .start_file(item.name.as_str(), zip::write::SimpleFileOptions::default())
                    .map_err(err)?;
                let mut reader = BufReader::with_capacity(CHUNK_SIZE, std::fs::File::open(&item.path).map_err(err)?);
                std::io::copy(&mut reader, &mut archive).map_err(err)?;
            }
            let mut writer = archive.finish().map_err(err)?;
            writer.flush().map_err(err)?;
        }
        let filename = format!(
            "sis_csv_diff_generator{}-{}-{}.zip",
            env.now().format("%Y%m%d"),
            std::process::id(),
            &file_store::generate_uuid()[..6]
        );
        let diff_id = self
            .save_from_path(env, &filename, &format!("sis_upload_diffed_{}.zip", self.id), &zip_path)
            .await?;
        sqlx::query("UPDATE sis_batches SET generated_diff_id=$2,diffing_threshold_exceeded=false WHERE id=$1")
            .bind(self.id)
            .bind(diff_id)
            .execute(env.pool)
            .await?;
        let mut diffed = vec![];
        let diff_read_dir = tmp.path().join("diff_read");
        std::fs::create_dir_all(&diff_read_dir).map_err(err)?;
        let files = self
            .read_files(env, 0, output, &diff_read_dir, Some(&mut diffed))
            .await?;
        downloads.extend(diffed.iter().cloned());
        put(&mut self.data, "downloadable_attachment_ids", V::Array(downloads))?;
        put(&mut self.data, "diffed_against_sis_batch_id", V::Int(prior))?;
        if !diffed.is_empty() {
            put(&mut self.data, "diffed_attachment_ids", V::Array(diffed))?;
        }
        Ok(Some(files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_md5_matches_in_memory() {
        let dir = TempDir::new("sis_md5_test").unwrap();
        for len in [0usize, 1, 55, 56, 63, 64, 65, 65_536, 131_073] {
            let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            let path = dir.path().join(format!("b_{len}.bin"));
            std::fs::write(&path, &data).unwrap();
            let (sz, hex) = stream_size_and_md5(&path).unwrap();
            assert_eq!(sz, len as u64);
            assert_eq!(hex, file_store::md5_hex(&data), "len={len}");
        }
    }

    #[test]
    fn streams_zip_entries_to_disk_and_enforces_limits() {
        let dir = TempDir::new("sis_zip_stream_test").unwrap();
        let zip_path = dir.path().join("multi.zip");
        let mut large_csv = String::from("term_id,name,status\n");
        for i in 0..5000 {
            large_csv.push_str(&format!("T{i},Term Number {i} Padding Value,active\n"));
        }
        assert!(large_csv.len() > CHUNK_SIZE * 2);
        {
            let mut zw = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("__MACOSX/._terms.csv", opts).unwrap();
            zw.write_all(b"junk").unwrap();
            zw.start_file(".DS_Store", opts).unwrap();
            zw.write_all(b"junk").unwrap();
            zw.start_file("../escape.csv", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.start_file("sub/terms.csv", opts).unwrap();
            zw.write_all(large_csv.as_bytes()).unwrap();
            zw.start_file("readme.txt", opts).unwrap();
            zw.write_all(b"hello").unwrap();
            zw.finish().unwrap();
        }
        assert_eq!(
            uncompressed_size("multi.zip", &zip_path).unwrap(),
            (large_csv.len() + 5) as u64
        );
        let extract_dir = dir.path().join("out");
        let entries = extract_entries("multi.zip", &zip_path, &extract_dir).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "readme.txt");
        assert_eq!(entries[1].name, "sub/terms.csv");
        // Extracted paths stay flat inside extract_dir (never using archive subdirs).
        assert_eq!(entries[1].path.parent().unwrap(), extract_dir.as_path());
        assert_eq!(std::fs::read(&entries[1].path).unwrap(), large_csv.as_bytes());
        let meta = csv_file::inspect_path(&entries[1].path, false).unwrap().unwrap();
        assert_eq!(meta.kind, "term");
        assert_eq!(meta.row_count, 5000);
        let seg = csv_file::read_segment_rows(&entries[1].path, 4998, 10).unwrap();
        assert_eq!(seg.len(), 2);
        assert_eq!(seg[0].0, 4998);
        assert_eq!(seg[0].1[0], "T4998");
        assert_eq!(seg[1].1[0], "T4999");

        // Zip bomb exceeding 100x archive size fails with SizeLimitExceeded.
        let bomb_path = dir.path().join("bomb.zip");
        {
            let mut zw = zip::ZipWriter::new(std::fs::File::create(&bomb_path).unwrap());
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("zeros.csv", opts).unwrap();
            let zeros = vec![b'0'; 2 * 1024 * 1024];
            zw.write_all(&zeros).unwrap();
            zw.finish().unwrap();
        }
        let bomb_dir = dir.path().join("bomb_out");
        let err = extract_entries("bomb.zip", &bomb_path, &bomb_dir).err().unwrap();
        assert_eq!(err.message, "CanvasUnzip::SizeLimitExceeded");
    }
}
