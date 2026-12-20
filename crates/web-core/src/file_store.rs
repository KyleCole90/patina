//! Shared piece 8: local file storage (`attachment_fu` path layout),
//! upload preflight (`api_attachment_preflight`), `Attachment` creation,
//! local upload receive/completion (`POST /files_api`, `create_success`),
//! and file download with verifiers (`Attachments::Verification`).
//!
//! # Consumer API
//!
//! Designed for the seven route groups that upload or serve files (`files`,
//! `submissions`, `discussions`, `inbox`, `quizzes`, `migrations`, `users`):
//!
//! - **Storage**: [`LocalStore::from_env`] resolves `config/file_store.yml`
//!   (or `rust/config/file_store.yml` with `PARALLEL_INDEX` in test slots),
//!   [`LocalStore::full_filename`] builds the `attachment_fu` 4-digit
//!   partitioned path (`0000/0001/name.ext`), and [`LocalStore::write`] /
//!   [`LocalStore::read`] persist and read bytes with MD5 calculation.
//! - **Upload preflight**: [`preflight`] implements `Api::V1::Attachment#api_attachment_preflight`
//!   (folder resolution, `manage_contents` check, quota check, `on_duplicate`,
//!   pending `Attachment` creation, and signed `ajax_upload_params`).
//! - **Upload receive & completion**: [`receive_upload`] handles `POST /files_api`
//!   (multipart parsing, policy signature verification, writing to [`LocalStore`],
//!   302 redirect to `create_success`); [`complete_upload`] handles `create_success`
//!   (quota/exemption verification, `file_state = 'available'`, duplicate handling,
//!   and `attachment_json` response).
//! - **Download**: [`send_local_file`] streams the
//!   stored file with Canvas's headers (`Content-Disposition`, `Cache-Control`,
//!   `Expires`, `X-Robots-Tag`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use canvas_db::files_store::{self as fdb, AttachmentRow, NewAttachment};
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::files_facts::{FileContext, FilesScope, load_files};
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use chrono::{DateTime, NaiveDateTime, TimeDelta};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Sha256, Sha512};

use crate::api::{ApiError, Call, Fallback, Param, Params};
use crate::policy_flags::PolicyFlags;
use crate::{AppState, Source};

const CONTENT_LENGTH_RANGE: i64 = 10_737_418_240; // 10.gigabytes
const POLICY_EXPIRATION_MINUTES: i64 = 30;

// ---------------------------------------------------------------------------
// Local file store (attachment_fu FileSystemBackend layout)
// ---------------------------------------------------------------------------

pub mod s3;

/// Local filesystem file store matching `Attachments::LocalStorage` and
/// `AttachmentFu::Backends::FileSystemBackend`.
#[derive(Clone)]
pub struct LocalStore {
    bucket: Option<s3::Bucket>,
    root: PathBuf,
    path_prefix: String,
    test_mode: bool,
}

#[derive(Clone, Debug)]
pub struct StoredFile {
    pub path: PathBuf,
    pub size: i64,
    pub md5: String,
}

impl LocalStore {
    pub fn s3_object(&self, row: &AttachmentRow) -> Option<(&s3::Bucket, String)> {
        self.bucket.as_ref().map(|bucket| (bucket, s3::Bucket::key(row, &self.path_prefix)))
    }

    /// Resolves the local file store from `config/file_store.yml` (or
    /// `rust/config/file_store.yml` in parallel test slots when `PARALLEL_INDEX`
    /// is set). S3 uses the same metadata and a signed form instead of a local path.
    pub fn from_env(test_mode: bool) -> Result<LocalStore, Fallback> {
        let root = PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
        let env_name = if test_mode { "test" } else { "production" };
        let parallel_idx = std::env::var("PARALLEL_INDEX").unwrap_or_default();

        let primary = root.join("config/file_store.yml");
        let fallback_cfg = root.join("rust/config/file_store.yml");

        let raw = std::fs::read_to_string(&primary)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                if test_mode && !parallel_idx.is_empty() {
                    std::fs::read_to_string(&fallback_cfg).ok()
                } else {
                    None
                }
            });

        let mut storage = "local".to_string();
        let mut path_prefix = "tmp/files".to_string();

        if let Some(text) = raw {
            let expanded = text.replace("<%= ENV[\"PARALLEL_INDEX\"] %>", &parallel_idx);
            if let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(&expanded) {
                if let Some(section) = docs
                    .first()
                    .and_then(|d| d.as_hash())
                    .and_then(|h| h.get(&yaml_rust2::Yaml::String(env_name.into())))
                    .and_then(|v| v.as_hash())
                {
                    if let Some(s) = section
                        .get(&yaml_rust2::Yaml::String("storage".into()))
                        .and_then(|v| v.as_str())
                    {
                        storage = s.to_string();
                    }
                    if let Some(p) = section
                        .get(&yaml_rust2::Yaml::String("path_prefix".into()))
                        .or_else(|| section.get(&yaml_rust2::Yaml::String("path".into())))
                        .and_then(|v| v.as_str())
                    {
                        if !p.is_empty() {
                            path_prefix = p.to_string();
                        }
                    }
                }
            }
        }

        if storage == "s3" && path_prefix == "tmp/files" {
            path_prefix = "attachments".to_string();
        }

        let bucket = match storage.as_str() {
            "local" => None,
            "s3" => Some(s3::Bucket::load(&root, env_name, test_mode)?),
            _ => return Err(Fallback::raised("ArgumentError", format!("Unknown storage backend {storage}"))),
        };
        Ok(LocalStore { root, path_prefix, bucket, test_mode })
    }

    /// `AttachmentFu::Backends::FileSystemBackend#partitioned_path`:
    /// `("%08d" % attachment_path_id).scan(/..../)`
    pub fn partitioned_segments(path_id: i64) -> Vec<String> {
        let s = format!("{path_id:08}");
        s.as_bytes()
            .chunks_exact(4)
            .map(|c| std::str::from_utf8(c).unwrap_or("0000").to_string())
            .collect()
    }

    /// `Attachment#full_filename` (absolute or `CANVAS_ROOT`-relative path matching Rails).
    pub fn full_filename(&self, path_id: i64, filename: &str) -> PathBuf {
        let mut p = self.root.join(&self.path_prefix);
        for seg in Self::partitioned_segments(path_id) {
            p.push(seg);
        }
        p.push(filename);
        p
    }

    /// The relative string Rails embeds in `ajax_upload_params` (`Rails.root.join(...)`).
    pub fn rails_full_filename(&self, path_id: i64, filename: &str) -> String {
        let full = self.full_filename(path_id, filename);
        if full.is_absolute() {
            full.to_string_lossy().into_owned()
        } else {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/usr/src/app"));
            cwd.join(full.strip_prefix(".").unwrap_or(&full)).to_string_lossy().into_owned()
        }
    }

    /// Writes `bytes` to the `attachment_fu` path, creating parent directories and setting `0644`.
    pub fn write(
        &self,
        path_id: i64,
        filename: &str,
        bytes: &[u8],
    ) -> std::io::Result<StoredFile> {
        let path = self.full_filename(path_id, filename);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
        }
        Ok(StoredFile {
            path,
            size: bytes.len() as i64,
            md5: md5_hex(bytes),
        })
    }

    /// Persist a streamed upload tempfile to local storage without buffering
    /// the file in memory. Uses `rename` when on the same filesystem, falling
    /// back to `copy` + unlink across mounts.
    pub fn persist_file(
        &self,
        path_id: i64,
        filename: &str,
        temp: &mut TempUploadFile,
        size: i64,
        md5: String,
    ) -> std::io::Result<StoredFile> {
        let dest = self.full_filename(path_id, filename);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::rename(&temp.path, &dest).is_err() {
            std::fs::copy(&temp.path, &dest)?;
            let _ = std::fs::remove_file(&temp.path);
        }
        temp.persisted = true;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644));
        }
        Ok(StoredFile { path: dest, size, md5 })
    }

    pub fn read(&self, path_id: i64, filename: &str) -> std::io::Result<Vec<u8>> {
        let path = self.full_filename(path_id, filename);
        std::fs::read(path)
    }

    pub fn exists(&self, path_id: i64, filename: &str) -> bool {
        self.full_filename(path_id, filename).is_file()
    }

    pub async fn read_attachment(
        &self,
        pool: &canvas_db::PgPool,
        att: &AttachmentRow,
        now: NaiveDateTime,
    ) -> std::io::Result<Vec<u8>> {
        let target = if let Some(root_id) = att.root_attachment_id {
            fdb::attachment_by_id(pool, root_id)
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))?
                .unwrap_or_else(|| att.clone())
        } else {
            att.clone()
        };
        if target.instfs_uuid.is_some() {
            return instfs_read_attachment(&target, self.test_mode, now).await;
        }
        if att.instfs_uuid.is_some() {
            return instfs_read_attachment(att, self.test_mode, now).await;
        }
        if let Some((bucket, key)) = self.s3_object(&target) {
            return bucket.get_bytes(&key, now).await;
        }
        let name = target
            .filename
            .as_deref()
            .or(att.filename.as_deref())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "missing attachment filename"))?;
        self.read(target.id, name)
    }

    pub async fn write_attachment(
        &self,
        att: &AttachmentRow,
        bytes: &[u8],
        now: NaiveDateTime,
    ) -> std::io::Result<()> {
        if let Some((bucket, key)) = self.s3_object(att) {
            let ct = att
                .content_type
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("application/octet-stream");
            return bucket.put_bytes(&key, ct, bytes, now).await;
        }
        let name = att
            .filename
            .as_deref()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing attachment filename"))?;
        self.write(att.id, name, bytes).map(|_| ())
    }

    /// Store attachment content via InstFS (`InstFS.direct_upload`) when the
    /// `inst_fs` plugin is enabled and credentials are configured, falling back
    /// to S3 or local disk storage otherwise (`Attachments::Storage.store_for_attachment`).
    pub async fn store_attachment(
        &self,
        pool: &canvas_db::PgPool,
        att: &AttachmentRow,
        bytes: &[u8],
        now: NaiveDateTime,
    ) -> std::io::Result<Option<String>> {
        self.store_attachment_with_upload(pool, att, bytes, now, None).await
    }

    /// An upload from a temporary file can have a different multipart
    /// filename and MIME type from the stored attachment's metadata.
    pub async fn store_attachment_with_upload(
        &self,
        pool: &canvas_db::PgPool,
        att: &AttachmentRow,
        bytes: &[u8],
        now: NaiveDateTime,
        multipart: Option<(&str, &str)>,
    ) -> std::io::Result<Option<String>> {
        if let Some((host, secret)) = instfs_enabled(pool, self.test_mode).await? {
            let file_name = att
                .display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(att.filename.as_deref())
                .filter(|s| !s.is_empty())
                .unwrap_or("attachment");
            let ct = att
                .content_type
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("application/octet-stream");
            let (file_name, ct) = multipart.unwrap_or((file_name, ct));
            let uuid = instfs_direct_upload(&host, &secret, file_name, ct, bytes, now, self.test_mode).await?;
            let digest = sha512_hex(bytes);
            fdb::mark_attachment_instfs_uploaded(pool, att.id, &uuid, &digest, bytes.len() as i64, now)
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            return Ok(Some(uuid));
        }
        self.write_attachment(att, bytes, now).await?;
        Ok(None)
    }
}

pub fn sha512_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha512};
    let digest = Sha512::digest(bytes);
    let mut out = String::with_capacity(128);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Returns `(app_host, decoded_jwt_secret)` only when BOTH `app_host` and `secret`
/// are explicitly present in `Rails.application.credentials.inst_fs`.
pub fn instfs_credentials(test_mode: bool) -> std::io::Result<Option<(String, Vec<u8>)>> {
    use base64::Engine;
    let creds = crate::vault::credential("inst_fs", test_mode)
        .map_err(|e| std::io::Error::other(e.0))?;
    let Some(c) = creds else {
        return Ok(None);
    };
    let host = c["app_host"].as_str().unwrap_or_default().trim();
    let raw_secret = c["secret"]
        .as_str()
        .and_then(|s| s.split_whitespace().next())
        .unwrap_or_default();
    if host.is_empty() || raw_secret.is_empty() {
        return Ok(None);
    }
    let key = base64::engine::general_purpose::STANDARD
        .decode(raw_secret)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(raw_secret))
        .map_err(|e| std::io::Error::other(format!("invalid inst_fs secret: {e}")))?;
    if key.is_empty() {
        return Ok(None);
    }
    Ok(Some((host.trim_end_matches('/').to_string(), key)))
}

/// Exact port of `InstFS.enabled?`: plugin enabled in `plugin_settings` AND
/// `app_host` + `secret` present in `inst_fs` credentials.
pub async fn instfs_enabled(
    pool: &canvas_db::PgPool,
    test_mode: bool,
) -> std::io::Result<Option<(String, Vec<u8>)>> {
    let Some((host, secret)) = instfs_credentials(test_mode)? else {
        return Ok(None);
    };
    let enabled = fdb::instfs_plugin_enabled(pool)
        .await
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    if enabled {
        Ok(Some((host, secret)))
    } else {
        Ok(None)
    }
}

pub async fn instfs_read_attachment(
    att: &AttachmentRow,
    test_mode: bool,
    now: NaiveDateTime,
) -> std::io::Result<Vec<u8>> {
    let uuid = att
        .instfs_uuid
        .as_deref()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "missing instfs_uuid"))?;
    let url = crate::routes::files::safe_domain::instfs_url(
        test_mode,
        att,
        uuid,
        crate::routes::files::safe_domain::InstFsRequest::File { download: true },
        now.and_utc().timestamp(),
        300,
        "",
        None,
        None,
        None,
        None,
    )
    .map_err(|e| std::io::Error::other(e.0))?;
    // `streaming_download` reads through `CanvasHttp.get`.
    let resp = crate::canvas_http::request_checked("GET", &url, &[], b"", test_mode)
        .await
        .map_err(|e| std::io::Error::other(format!("InstFS GET failed: {e:?}")))?;
    if resp.status != 200 {
        return Err(std::io::Error::other(format!(
            "InstFS GET returned status {} for {uuid}",
            resp.status
        )));
    }
    Ok(resp.body)
}

pub async fn instfs_direct_upload(
    host: &str,
    secret: &[u8],
    file_name: &str,
    content_type: &str,
    bytes: &[u8],
    now: NaiveDateTime,
    test_mode: bool,
) -> std::io::Result<String> {
    let now_unix = now.and_utc().timestamp();
    let claims = serde_json::json!({
        "iat": now_unix,
        "user_id": serde_json::Value::Null,
        "host": "canvas",
        "resource": "/files",
        "filesize": bytes.len(),
        "exp": now_unix + 600,
    });
    let token = crate::routes::files::safe_domain::sign_hs512(&claims, secret);
    let url = format!("{}/files?token={token}", host.trim_end_matches('/'));
    let boundary = format!("----CanvasInstFs{}", crate::page::uuid_v4().replace('-', ""));
    let safe_fname = file_name.replace(['"', '\r', '\n'], "_");
    let mut body = Vec::with_capacity(bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{safe_fname}\"; filename=\"{safe_fname}\"\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let ct_header = format!("multipart/form-data; boundary={boundary}");

    // `Canvas.retriable` intervals: one retry, plus a second inside a job
    // (`Delayed::Worker.current_job`); 0.5s then 4.5s apart, none in tests.
    let intervals = [500u64, 4500];
    let max_tries = if canvas_jobs::worker::current_job().is_some() { 3 } else { 2 };
    let mut last_status = 0u16;
    let mut last_body = String::new();
    for attempt in 0..max_tries {
        // `CanvasHttp.post`: the InstFS host must pass `insecure_host?`.
        let resp = crate::canvas_http::request_checked(
            "POST",
            &url,
            &[("Content-Type", ct_header.as_str())],
            &body,
            test_mode,
        )
        .await
        .map_err(|e| std::io::Error::other(format!("InstFS upload error: {e:?}")))?;
        if resp.status == 201 {
            let parsed: serde_json::Value = serde_json::from_slice(&resp.body)
                .map_err(|e| std::io::Error::other(format!("InstFS invalid JSON: {e}")))?;
            if let Some(uuid) = parsed.get("instfs_uuid").and_then(|v| v.as_str()) {
                return Ok(uuid.to_string());
            }
            return Err(std::io::Error::other(
                "upload succeeded, but response did not contain an \"instfs_uuid\" key",
            ));
        }
        last_status = resp.status;
        last_body = String::from_utf8_lossy(&resp.body).into_owned();
        if resp.status >= 500 && attempt + 1 < max_tries {
            if !test_mode {
                tokio::time::sleep(std::time::Duration::from_millis(intervals[attempt])).await;
            }
            continue;
        }
        break;
    }
    Err(std::io::Error::other(format!(
        "received code \"{last_status}\" from service, with message \"{last_body}\""
    )))
}

pub async fn instfs_duplicate_file(
    host: &str,
    secret: &[u8],
    instfs_uuid: &str,
    now: NaiveDateTime,
) -> std::io::Result<String> {
    let now_unix = now.and_utc().timestamp();
    let resource = format!("/files/{instfs_uuid}/duplicate");
    let claims = serde_json::json!({
        "iat": now_unix,
        "resource": resource,
        "exp": now_unix + 300,
    });
    let token = crate::routes::files::safe_domain::sign_hs512(&claims, secret);
    let url = format!("{}{resource}?token={token}", host.trim_end_matches('/'));
    let resp = crate::canvas_http::post_with_headers(&url, &[], &[])
        .await
        .map_err(|e| std::io::Error::other(format!("InstFS duplicate error: {e:?}")))?;
    if resp.status == 201 {
        let parsed: serde_json::Value = serde_json::from_slice(&resp.body)
            .map_err(|e| std::io::Error::other(format!("InstFS invalid JSON: {e}")))?;
        if let Some(id) = parsed.get("id").and_then(|v| v.as_str()) {
            return Ok(id.to_string());
        }
        return Err(std::io::Error::other(
            "duplication succeeded, but response did not contain an \"id\" key",
        ));
    }
    Err(std::io::Error::other(format!(
        "received code \"{}\" from service, with message \"{}\"",
        resp.status,
        String::from_utf8_lossy(&resp.body)
    )))
}

/// AttachmentFu#uploaded_data= gives replacement content a fresh name,
/// stripping the previous timestamp and random suffix before adding its own.
pub fn replacement_filename(name: &str, now: NaiveDateTime) -> String {
    let tail = name.split_once("__").and_then(|(prefix, tail)| {
        let (time, number) = prefix.split_once('_')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        (digits(time) && digits(number)).then_some(tail)
    }).unwrap_or(name);
    let mut r = [0u8; 2];
    let _ = getrandom::fill(&mut r);
    let suffix = u16::from_le_bytes(r) % 999;
    truncate_filename(&format!("{}_{suffix}__{tail}", now.and_utc().timestamp()), 255)
}

/// Resolves the storage `(path_id, filename)` for an attachment, following `root_attachment_id`.
pub async fn resolve_storage_location(
    pool: &canvas_db::PgPool,
    att: &AttachmentRow,
) -> Result<Option<(i64, String)>, canvas_db::Error> {
    if let Some(root_id) = att.root_attachment_id {
        if let Some(root) = fdb::attachment_by_id(pool, root_id).await? {
            let fname = root.filename.or_else(|| att.filename.clone());
            return Ok(fname.map(|f| (root.id, f)));
        }
    }
    Ok(att.filename.clone().map(|f| (att.id, f)))
}

// ---------------------------------------------------------------------------
// Upload preflight (`Api::V1::Attachment#api_attachment_preflight`)
// ---------------------------------------------------------------------------

/// Caller-supplied parameters for [`preflight`].
#[derive(Clone, Debug)]
pub struct PreflightOpts<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub user_id: Option<i64>,
    /// Preferred fallback folder when neither `parent_folder_id` nor `parent_folder_path` is passed.
    pub default_folder_id: Option<i64>,
    pub check_quota: bool,
    pub temporary: bool,
    pub file_param: Option<&'a str>,
    pub usage_rights_required: bool,
}

/// Result of [`preflight`]: either a ready HTTP response (error or upload params)
/// plus the created `AttachmentRow` and raw JSON payload on success.
pub struct PreflightOutcome {
    pub response: Response,
    pub attachment: Option<AttachmentRow>,
    pub json_body: Option<Value>,
}

/// Optional context for `params[:url]` uploads (`Services::SubmitHomeworkService`).
#[derive(Clone, Debug, Default)]
pub struct UrlUploadOpts {
    /// `opts[:assignment]` when passed (e.g. `submissions_api#create_file`).
    pub assignment_id: Option<i64>,
    /// `opts[:submit_assignment]` (auto-submits after download when `progress.context` is an `Assignment`).
    pub submit_assignment: bool,
}

/// `Api::V1::Attachment#api_attachment_preflight` for local storage.
/// Falls back to Rails for InstFS or non-local storage.
pub async fn preflight(
    call: &Call,
    store: &LocalStore,
    opts: &PreflightOpts<'_>,
    override_params: Option<&Params>,
) -> Result<PreflightOutcome, Fallback> {
    preflight_with_url_opts(call, store, opts, override_params, UrlUploadOpts::default()).await
}

/// Course#horizon_course? uses the course account's feature flag.
pub async fn horizon_course(call: &Call, course_id: i64) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if !fdb::course_is_horizon(pool, course_id).await? {
        return Ok(false);
    }
    let Some(course) = fdb::find_course(pool, course_id).await? else { return Ok(false) };
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(crate::site_admin::id(&call.ctx).await?),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = canvas_flags::Target::existing(&env, canvas_db::feature_flags::ContextRef::Account(course.account_id))
        .await.map_err(crate::api::raised::db_err)?;
    env.feature_enabled(&target, "horizon_course_setting").await.map_err(crate::api::raised::db_err)
}

/// EstimatedDuration#minutes= assigns PT<minutes>M. The interval cast
/// accepts a signed decimal (dot or comma) and casts invalid input to nil.
fn duration_seconds(minutes: &Param) -> Option<f64> {
    let raw = minutes.ruby_to_s();
    let digits = raw.strip_prefix('-').unwrap_or(&raw);
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits.split_once(['.', ',']).map_or_else(|| number(digits), |(a, b)| number(a) && number(b)) {
        return None;
    }
    let seconds = raw.replace(',', ".").parse::<f64>().ok()? * 60.0;
    seconds.is_finite().then_some(seconds)
}

/// `accepts_nested_attributes_for :estimated_duration, allow_destroy: true`.
/// Upload preflight takes only minutes. An update may name or destroy the
/// attached record, but must never address another attachment's duration.
pub async fn duration_change(
    call: &Call,
    params: &Params,
    course: i64,
    attachment: Option<i64>,
) -> Result<Option<fdb::DurationChange>, Fallback> {
    let Some(attrs) = params.value("estimated_duration_attributes") else { return Ok(None) };
    if matches!(attrs, Param::Null | Param::Bool(false)) || (attachment.is_none() && attrs.blank())
        || !horizon_course(call, course).await? {
        return Ok(None);
    }
    let minutes = attrs.get("minutes");
    let seconds = minutes.and_then(duration_seconds);
    let Some(att) = attachment else {
        return Ok(Some(fdb::DurationChange::Replace(seconds)));
    };
    if !matches!(attrs, Param::Hash(_)) {
        return Err(Fallback::no_method_on("permit", attrs));
    }
    let destroy = attrs.get("_destroy").and_then(Param::text).is_some_and(|s|
        !matches!(s.to_ascii_lowercase().as_str(), "" | "0" | "false" | "f" | "off"));
    let Some(raw_id) = attrs.get("id").filter(|v| !v.blank()).and_then(Param::text) else {
        return Ok((!destroy).then_some(fdb::DurationChange::Replace(seconds)));
    };
    let existing = canvas_db::modules_rows::find_estimated_duration_id(
        call.ctx.app.db.default_pool(), "attachment_id", att,
    ).await?;
    let id = existing.filter(|id| id.to_string() == raw_id).ok_or(Fallback::NOT_FOUND)?;
    Ok(if destroy {
        Some(fdb::DurationChange::Destroy(id))
    } else {
        minutes.map(|_| fdb::DurationChange::Update(id, seconds))
    })
}

/// `Api::V1::Attachment#api_attachment_preflight` with explicit URL-upload options.
pub async fn preflight_with_url_opts(
    call: &Call,
    store: &LocalStore,
    opts: &PreflightOpts<'_>,
    override_params: Option<&Params>,
    url_opts: UrlUploadOpts,
) -> Result<PreflightOutcome, Fallback> {
    let params = override_params.unwrap_or(&call.params);
    // a raise from here on reports the `as` meta header and `@context`
    // (`sis_imports` adds its own)
    if opts.context_type != "SisBatch" {
        crate::after_write::note_preflight_context(url_opts.submit_assignment, opts.context_type, opts.context_id);
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let duration = if opts.context_type == "Course" {
        duration_change(call, params, opts.context_id, None).await?
    } else {
        None
    };

    // Handle deprecated `folder` alias for `parent_folder_path`.
    let parent_folder_path = params
        .get("parent_folder_path")
        .or_else(|| params.get("folder"));
    let parent_folder_id_raw = params.get("parent_folder_id");

    if parent_folder_path.is_some() && parent_folder_id_raw.is_some() {
        return Ok(PreflightOutcome {
            response: call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Can't set folder path and folder id" }),
            )),
            attachment: None,
            json_body: None,
        });
    }

    // validate_on_duplicate
    let on_duplicate = params.get("on_duplicate").filter(|s| !s.is_empty());
    if let Some(od) = on_duplicate {
        if !matches!(od, "rename" | "overwrite" | "error") {
            return Ok(PreflightOutcome {
                response: call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "invalid on_duplicate option" }),
                )),
                attachment: None,
                json_body: None,
            });
        }
    }

    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);

    // Quota check
    if opts.check_quota {
        if let Some(size_s) = params.get("size") {
            let size = crate::api::paginate::ruby_to_i(size_s);
            let (quota, used) =
                fdb::get_quota(pool, opts.context_type, opts.context_id, site_admin).await?;
            if quota < used.saturating_add(size) {
                return Ok(PreflightOutcome {
                    response: call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "file size exceeds quota" }),
                    )),
                    attachment: None,
                    json_body: None,
                });
            }
        }
    }

    // a user's folders take no root account (`Folder#infer_root_account_id`)
    let folder_root_account = if opts.context_type == "User" { 0 } else { opts.root_account_id };

    // Folder resolution + `manage_contents` check
    let mut folder = None;
    let has_folders = matches!(opts.context_type, "Course" | "Group" | "User" | "Account");
    if has_folders {
        if let Some(fid_raw) = parent_folder_id_raw {
            // `context.folders.active.find_by(id: params[:parent_folder_id])`
            folder = match crate::api::find::find_id(fid_raw)? {
                Some(fid) => {
                    fdb::active_folder_in_context(pool, opts.context_type, opts.context_id, fid).await?
                }
                None => None,
            };
            if folder.is_none() {
                return Ok(PreflightOutcome {
                    response: call.error(ApiError::Json(
                        StatusCode::NOT_FOUND,
                        json!({ "message": "The specified resource does not exist." }),
                    )),
                    attachment: None,
                    json_body: None,
                });
            }
        } else if let Some(path) = parent_folder_path {
            folder = Some(
                fdb::assert_folder_path(
                    pool,
                    opts.context_type,
                    opts.context_id,
                    folder_root_account,
                    path,
                    now,
                )
                .await?,
            );
        }
    } else if parent_folder_id_raw.is_some() {
        return Ok(PreflightOutcome {
            response: call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": "The specified resource does not exist." }),
            )),
            attachment: None,
            json_body: None,
        });
    }

    if let Some(ref f) = folder {
        let can_manage = check_folder_right(call, f.id, "manage_contents").await?;
        if !can_manage {
            return Ok(PreflightOutcome {
                response: unauthorized(call),
                attachment: None,
                json_body: None,
            });
        }
    }

    let folder_id = match folder {
        Some(ref f) => Some(f.id),
        None => match opts.default_folder_id {
            Some(id) => Some(id),
            None if has_folders => Some(
                fdb::get_or_create_unfiled_folder(
                    pool,
                    opts.context_type,
                    opts.context_id,
                    folder_root_account,
                    now,
                )
                .await?
                .id,
            ),
            None => None,
        },
    };

    let raw_name = infer_upload_filename(params);
    let display_name_check = raw_name.as_deref().unwrap_or("");
    if on_duplicate == Some("error") {
        if let Some(fid) = folder_id {
            if fdb::active_display_name_exists(pool, fid, display_name_check, None).await? {
                return Ok(PreflightOutcome {
                    response: call.error(ApiError::Json(
                        StatusCode::CONFLICT,
                        json!({ "message": "file already exists; use on_duplicate='overwrite' or 'rename'" }),
                    )),
                    attachment: None,
                    json_body: None,
                });
            }
        }
    }

    // Create pending Attachment row
    let content_type = infer_upload_content_type(params, "unknown/unknown");
    let raw_filename = raw_name.as_deref().unwrap_or("File");
    let mut sanitized = sanitize_filename(raw_filename);
    let display_name = truncate_filename(raw_filename, 255);
    // assert_file_extension: append extension if filename lacks a dot
    if !sanitized.contains('.') {
        if let Some(ext) = extension_for_mime(&content_type) {
            sanitized.push('.');
            sanitized.push_str(ext);
        }
    }
    let uuid = generate_uuid();
    let is_submissions_folder = match folder_id {
        Some(fid) => fdb::folder_by_id(pool, fid)
            .await?
            .is_some_and(|f| f.submission_context_code.is_some()),
        None => false,
    };
    let locked = opts.usage_rights_required && !is_submissions_folder;
    let workflow_state = if opts.temporary {
        "unattached_temporary"
    } else {
        "unattached"
    };
    let category = params
        .get("category")
        .filter(|s| !s.is_empty())
        .unwrap_or("uncategorized");

    // The URL upload's Progress context, read before the row is written
    // (`None`: a missing assignment or user, which `progress.reset!` refuses).
    let url_progress = match params.get("url").filter(|s| !s.is_empty()) {
        None => None,
        Some(_) => {
            let current_user_id = call.ctx.login.as_ref().map(|l| l.user.id).or(opts.user_id);
            let ctx = if let Some(asg_id) = url_opts.assignment_id {
                Some(("Assignment", asg_id))
            } else if opts.context_type == "Assignment" {
                Some(("Assignment", opts.context_id))
            } else if let Some(raw_asg_id) = params.get("assignment_id").filter(|s| !s.is_empty()) {
                // `Assignment.find_by(id: params[:assignment_id])`
                match crate::api::find::find_id(raw_asg_id)? {
                    Some(id) if canvas_db::submissions_grading::assignment_exists(pool, id).await? => Some(("Assignment", id)),
                    _ => None,
                }
            } else {
                current_user_id.map(|uid| ("User", uid))
            };
            Some((current_user_id, ctx))
        }
    };

    let sis_upload = opts.context_type == "SisBatch";
    // `infer_namespace`: `Attachment.current_namespace`, the domain root account's
    let namespace_account = if sis_upload { opts.root_account_id } else { call.ctx.domain_root_account.id };
    let namespace = Some(current_namespace(pool, namespace_account, opts.context_id).await?);
    // `attachment.filename = infer_upload_filename(params)`, nil without one
    let has_filename = raw_name.is_some();
    let att = fdb::precreate_attachment(
        pool,
        &NewAttachment {
            context_type: opts.context_type,
            context_id: opts.context_id,
            root_account_id: opts.root_account_id,
            folder_id,
            user_id: opts.user_id,
            filename: &sanitized,
            display_name: &display_name,
            content_type: &content_type,
            uuid: &uuid,
            locked,
            file_state: "deleted",
            workflow_state,
            category,
            namespace: namespace.as_deref(),
            size: None,
            md5: None,
            now,
        },
        has_filename,
    )
    .await?;
    // `ajax_upload_params` (not a URL upload) raises on a nil or empty `filename`
    if raw_name.as_deref().is_none_or(str::is_empty) && params.get("url").is_none_or(str::is_empty) {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError", message: "undefined method 'tr' for nil".into(),
        }));
    }
    if let Some(change) = duration {
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        fdb::save_attachment_duration(&mut conn, &att, change, now).await.map_err(Fallback::after_write)?;
    }

    // URL upload path (`params[:url]`): create `Progress` + enqueue `SubmitHomeworkService` job.
    if let Some(url_str) = params.get("url").filter(|s| !s.is_empty()) {
        use canvas_jobs::progress;
        use canvas_jobs::queue::{Strand, priority};
        use canvas_jobs::ruby::{
            self as ruby_jobs, RubyJob, RubyOptions, RubyValue, shard_id_from_default,
        };

        let (current_user_id, prog_ctx) = url_progress.expect("set with params[:url]");
        let Some((prog_ctx_type, prog_ctx_id)) = prog_ctx else {
            // `Progress.new(context: nil, user: current_user).reset!`
            let user = if current_user_id.is_some() { "" } else { "User must exist, " };
            return Err(Fallback::after_write(crate::after_write::RubyError {
                class: "ActiveRecord::RecordInvalid",
                message: format!(
                    "Validation failed: Context must exist, {user}Context can't be blank, Context type can't be blank"
                ),
            }));
        };

        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);

        let mut tx = pool.begin().await?;
        let mut prog = progress::create(
            &mut tx,
            "upload_via_url",
            prog_ctx_type,
            prog_ctx_id,
            current_user_id,
            now,
        )
        .await?;
        canvas_db::submissions_grading::set_progress_completion(&mut tx, prog.id, 0.0).await?;
        prog.completion = Some(0.0);
        tx.commit().await?;

        let on_dup = on_duplicate.unwrap_or("overwrite");
        let executor = RubyValue::Struct {
            class: "Services::SubmitHomeworkService::CloneUrlExecutor".into(),
            fields: vec![
                (RubyValue::Str("url".into()), RubyValue::Str(url_str.to_string())),
                (
                    RubyValue::Str("duplicate_handling".into()),
                    RubyValue::Str(on_dup.to_string()),
                ),
                (RubyValue::Str("check_quota".into()), RubyValue::Bool(opts.check_quota)),
                (
                    RubyValue::Str("opts".into()),
                    RubyValue::Hash(vec![(
                        RubyValue::Symbol("progress".into()),
                        RubyValue::ActiveRecord {
                            class: "Progress".into(),
                            id: prog.id,
                        },
                    )]),
                ),
            ],
        };

        let job = if prog_ctx_type == "Assignment" && url_opts.submit_assignment {
            let eula = params
                .get("eula_agreement_timestamp")
                .map(|s| RubyValue::Str(s.to_string()))
                .unwrap_or(RubyValue::Nil);
            let comment = params
                .get("comment")
                .map(|s| RubyValue::Str(s.to_string()))
                .unwrap_or(RubyValue::Nil);
            RubyJob::Struct {
                class: "Services::SubmitHomeworkService::SubmitWorker".into(),
                fields: vec![
                    ("attachment_id".into(), RubyValue::Int(att.id)),
                    ("progress_id".into(), RubyValue::Int(prog.id)),
                    ("eula_agreement_timestamp".into(), eula),
                    ("comment".into(), comment),
                    ("clone_url_executor".into(), executor),
                ],
                tag: None,
            }
        } else {
            RubyJob::Struct {
                class: "Services::SubmitHomeworkService::CopyWorker".into(),
                fields: vec![
                    ("attachment_id".into(), RubyValue::Int(att.id)),
                    ("progress_id".into(), RubyValue::Int(prog.id)),
                    ("clone_url_executor".into(), executor),
                ],
                tag: None,
            }
        };

        let strand = match clone_url_strand_suffix(url_str) {
            Some(host_part) => Strand::N("file_download".into(), Some(host_part)),
            None => Strand::N("file_download".into(), None),
        };
        let job_opts = RubyOptions {
            priority: priority::HIGH,
            strand,
            shard_id,
            ..RubyOptions::default()
        };

        let mut conn = pool.acquire().await?;
        ruby_jobs::enqueue(&mut conn, &job, &job_opts, now)
            .await
            .map_err(Fallback::after_write)?;

        let body_val = json!({ "progress": prog.json(None, &call.origin) });
        return Ok(PreflightOutcome {
            response: call.json(body_val.clone()),
            attachment: Some(att),
            json_body: Some(body_val),
        });
    }

    // Build ajax_upload_params
    let od_for_url = match on_duplicate {
        None | Some("overwrite") => None,
        Some(other) => Some(other),
    };
    let encryption_key = call
        .ctx
        .app
        .encryption_keys
        .first()
        .ok_or(Fallback::AFTER_WRITE)?;
    let quota_exemption = if !opts.check_quota {
        Some(quota_exemption_key(&uuid, encryption_key))
    } else {
        None
    };

    let success_include = params.array("success_include");
    let mut upload_url = build_files_api_url(
        &call.origin,
        od_for_url,
        quota_exemption.as_deref(),
        &success_include,
    );

    let mut success_url = None;
    let full_key = if let Some(bucket) = &store.bucket {
        let mut query: Vec<_> = success_include.iter().map(|s| format!("include%5B%5D={}", pct_encode(s))).collect();
        if let Some(od) = od_for_url { query.push(format!("on_duplicate={}", pct_encode(od))); }
        if let Some(key) = &quota_exemption { query.push(format!("quota_exemption={}", pct_encode(key))); }
        query.push(format!("uuid={uuid}"));
        success_url = Some(format!("{}/api/v1/files/{}/create_success?{}", call.origin, att.id, query.join("&")));
        upload_url = bucket.url.clone();
        s3::Bucket::key(&att, &store.path_prefix)
    } else {
        store.rails_full_filename(att.id, att.filename.as_deref().unwrap_or(&sanitized)).replace('+', " ")
    };
    let expiration = (now + TimeDelta::minutes(POLICY_EXPIRATION_MINUTES))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();

    let mut conditions = vec![
        json!({ "key": full_key }),
        json!({ "acl": "private" }),
        json!(["starts-with", "$Filename", ""]),
        json!(["content-length-range", 1, CONTENT_LENGTH_RANGE]),
    ];
    let timestamp = now.format("%Y%m%dT%H%M%SZ").to_string();
    let mut upload_params = serde_json::Map::new();
    if let Some(bucket) = &store.bucket {
        conditions.insert(0, json!({"bucket": bucket.name}));
        upload_params = bucket.fields(&timestamp);
        for (key, value) in &upload_params {
            conditions.push(json!({(key):value}));
        }
    }
    let mut extras: Vec<(&str, Value)> = Vec::new();
    if params.get("no_redirect").is_some_and(|s| !s.is_empty() && s != "false" && s != "0") {
        extras.push(("success_action_status", Value::String("201".into())));
        extras.push(("success_url", json!(success_url)));
    } else if let Some(url) = success_url {
        extras.push(("success_action_redirect", url.into()));
    }
    if content_type != "unknown/unknown" {
        extras.push(("content-type", Value::String(content_type.clone())));
    }
    for (k, v) in &extras {
        let mut obj = serde_json::Map::new();
        obj.insert((*k).into(), v.clone());
        conditions.push(Value::Object(obj));
    }

    let mut policy_obj = serde_json::Map::new();
    policy_obj.insert("expiration".into(), expiration.into());
    policy_obj.insert("conditions".into(), Value::Array(conditions));
    if store.bucket.is_none() {
        policy_obj.insert("attachment_id".into(), att.id.into());
    }
    let policy_json = serde_json::to_string(&policy_obj).unwrap_or_default();
    let policy_encoded = B64.encode(policy_json.as_bytes());
    let (signature_key, signature) = match &store.bucket {
        Some(bucket) => ("x-amz-signature", bucket.sign(&timestamp, &policy_encoded)),
        None => ("Signature", sign_local_policy(&policy_encoded, encryption_key)),
    };
    upload_params.insert(
        "Filename".into(),
        att.filename.clone().unwrap_or(sanitized).into(),
    );
    upload_params.insert("key".into(), full_key.into());
    upload_params.insert("acl".into(), "private".into());
    upload_params.insert("Policy".into(), policy_encoded.into());
    upload_params.insert(signature_key.into(), signature.into());
    for (k, v) in extras {
        upload_params.insert(k.into(), v);
    }

    let mut body = serde_json::Map::new();
    body.insert("upload_url".into(), upload_url.into());
    body.insert("upload_params".into(), Value::Object(upload_params));
    body.insert(
        "file_param".into(),
        if store.bucket.is_some() { "file" } else { opts.file_param.unwrap_or("attachment[uploaded_data]") }.into(),
    );

    let body_val = Value::Object(body);
    Ok(PreflightOutcome {
        response: call.json(body_val.clone()),
        attachment: Some(att),
        json_body: Some(body_val),
    })
}

// ---------------------------------------------------------------------------
// Local upload receive (`POST /files_api`) & completion (`create_success`)
// ---------------------------------------------------------------------------

/// Parsed multipart form upload.
pub struct MultipartForm {
    pub fields: Vec<(String, String)>,
    pub file: Option<UploadedFile>,
}

pub struct UploadedFile {
    pub field_name: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
}

impl MultipartForm {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Parses an RFC 7578 `multipart/form-data` request body without extra crates.
pub fn parse_multipart(content_type: &str, body: &[u8]) -> Option<MultipartForm> {
    let boundary = extract_boundary(content_type)?;
    let delim = format!("--{boundary}").into_bytes();
    let mut fields = Vec::new();
    let mut file = None;

    let mut pos = find_bytes(body, &delim)?;
    loop {
        pos += delim.len();
        if body.get(pos..pos + 2) == Some(b"--") {
            break;
        }
        if body.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        } else if body.get(pos) == Some(&b'\n') {
            pos += 1;
        } else {
            return None;
        }

        let header_end_rel = find_bytes(&body[pos..], b"\r\n\r\n")
            .map(|i| (i, 4))
            .or_else(|| find_bytes(&body[pos..], b"\n\n").map(|i| (i, 2)))?;
        let header_bytes = &body[pos..pos + header_end_rel.0];
        let data_start = pos + header_end_rel.0 + header_end_rel.1;

        let next_delim_rel = find_bytes(&body[data_start..], &delim)?;
        let mut data_end = data_start + next_delim_rel;
        if data_end >= 2 && &body[data_end - 2..data_end] == b"\r\n" {
            data_end -= 2;
        } else if data_end >= 1 && body[data_end - 1] == b'\n' {
            data_end -= 1;
        }
        let part_data = &body[data_start..data_end];
        pos = data_start + next_delim_rel;

        let headers_str = std::str::from_utf8(header_bytes).ok()?;
        let mut name = None;
        let mut filename = None;
        let mut part_ct = None;
        for line in headers_str.lines() {
            let line = line.trim_end_matches('\r');
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let v = v.trim();
                if kl == "content-disposition" {
                    name = extract_header_param(v, "name");
                    filename = extract_header_param(v, "filename");
                } else if kl == "content-type" {
                    part_ct = Some(v.to_string());
                }
            }
        }
        let Some(field_name) = name else { continue };
        if filename.is_some()
            || field_name == "file"
            || field_name == "attachment[uploaded_data]"
        {
            file = Some(UploadedFile {
                field_name,
                filename,
                content_type: part_ct,
                bytes: part_data.to_vec(),
            });
        } else {
            fields.push((field_name, String::from_utf8_lossy(part_data).into_owned()));
        }
    }

    Some(MultipartForm { fields, file })
}

/// Tempfile backing a streamed multipart file part; deleted automatically on
/// drop unless persisted into [`LocalStore`].
pub struct TempUploadFile {
    path: PathBuf,
    persisted: bool,
}

impl TempUploadFile {
    fn create() -> std::io::Result<(Self, std::fs::File)> {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let pid = std::process::id();
        let dir = std::env::temp_dir();
        for _ in 0..64 {
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = dir.join(format!("canvas-upload-{pid}-{n}.tmp"));
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((Self { path, persisted: false }, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "temp upload file collision"))
    }
}

impl Drop for TempUploadFile {
    fn drop(&mut self) {
        if !self.persisted {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct StreamedFile {
    filename: Option<String>,
    content_type: Option<String>,
    temp: TempUploadFile,
    size: i64,
    md5: String,
}

struct StreamedMultipart {
    fields: Vec<(String, String)>,
    file: Option<StreamedFile>,
}

impl StreamedMultipart {
    fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

enum MultipartStreamErr {
    BadRequest,
    RetainedLimit,
    Io(std::io::Error),
}

async fn drain_body(body: &mut std::pin::Pin<&mut Body>) {
    use axum::body::HttpBody;
    while let Some(Ok(_)) = std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {}
}

/// Stream a `multipart/form-data` upload directly from the request body:
/// file parts spill to a tempfile with incremental MD5 (no 64 MiB cap), while
/// non-file fields enforce Rack's 16 MiB retained-size limit.
async fn stream_multipart_upload(
    ct: &str,
    body: Body,
) -> Result<StreamedMultipart, MultipartStreamErr> {
    use axum::body::HttpBody;
    use std::io::Write;

    let mut body = std::pin::pin!(body);
    let Some(boundary) = extract_boundary(ct) else {
        drain_body(&mut body).await;
        return Err(MultipartStreamErr::BadRequest);
    };
    if boundary.is_empty() || boundary.len() > 70 {
        drain_body(&mut body).await;
        return Err(MultipartStreamErr::BadRequest);
    }
    let delim = format!("--{boundary}").into_bytes();
    let tail_keep = delim.len() + 2;

    enum State {
        Preamble,
        AfterBoundary,
        PartHeaders,
        FieldBody {
            name: String,
            data: Vec<u8>,
        },
        FileBody {
            field_name: String,
            filename: Option<String>,
            content_type: Option<String>,
            writer: std::io::BufWriter<std::fs::File>,
            temp: TempUploadFile,
            hasher: Md5Hasher,
            size: i64,
        },
        Done,
    }

    let mut state = State::Preamble;
    let mut buf: Vec<u8> = Vec::new();
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut file_out: Option<StreamedFile> = None;
    let mut retained_size: usize = 0;
    let mut part_count: usize = 0;
    let mut eof = false;

    loop {
        // Make progress on buffered bytes before reading the next frame.
        let mut progressed = true;
        while progressed {
            progressed = false;
            match &mut state {
                State::Preamble => {
                    if let Some(pos) = find_bytes(&buf, &delim) {
                        buf.drain(..pos + delim.len());
                        state = State::AfterBoundary;
                        progressed = true;
                    } else if buf.len() > 16 * 1024 + delim.len() || eof {
                        drain_body(&mut body).await;
                        return Err(MultipartStreamErr::BadRequest);
                    }
                }
                State::AfterBoundary => {
                    if buf.len() >= 2 {
                        if &buf[..2] == b"--" {
                            state = State::Done;
                            progressed = true;
                        } else if &buf[..2] == b"\r\n" {
                            buf.drain(..2);
                            state = State::PartHeaders;
                            progressed = true;
                        } else if buf[0] == b'\n' {
                            buf.drain(..1);
                            state = State::PartHeaders;
                            progressed = true;
                        } else {
                            drain_body(&mut body).await;
                            return Err(MultipartStreamErr::BadRequest);
                        }
                    } else if eof {
                        if buf.first() == Some(&b'\n') {
                            buf.drain(..1);
                            state = State::PartHeaders;
                            progressed = true;
                        } else {
                            return Err(MultipartStreamErr::BadRequest);
                        }
                    }
                }
                State::PartHeaders => {
                    let found = find_bytes(&buf, b"\r\n\r\n")
                        .map(|i| (i, 4))
                        .or_else(|| find_bytes(&buf, b"\n\n").map(|i| (i, 2)));
                    if let Some((hdr_end, sep_len)) = found {
                        if hdr_end > 64 * 1024 {
                            drain_body(&mut body).await;
                            return Err(MultipartStreamErr::BadRequest);
                        }
                        part_count += 1;
                        if part_count >= 4096 {
                            drain_body(&mut body).await;
                            return Err(MultipartStreamErr::RetainedLimit);
                        }
                        let headers_str = match std::str::from_utf8(&buf[..hdr_end]) {
                            Ok(s) => s.to_owned(),
                            Err(_) => {
                                drain_body(&mut body).await;
                                return Err(MultipartStreamErr::BadRequest);
                            }
                        };
                        buf.drain(..hdr_end + sep_len);
                        let mut name = None;
                        let mut filename = None;
                        let mut part_ct = None;
                        for line in headers_str.lines() {
                            let line = line.trim_end_matches('\r');
                            if let Some((k, v)) = line.split_once(':') {
                                let kl = k.trim().to_ascii_lowercase();
                                let v = v.trim();
                                if kl == "content-disposition" {
                                    name = extract_header_param(v, "name");
                                    filename = extract_header_param(v, "filename");
                                } else if kl == "content-type" {
                                    part_ct = Some(v.to_string());
                                }
                            }
                        }
                        let field_name = name.unwrap_or_default();
                        if filename.is_some()
                            || field_name == "file"
                            || field_name == "attachment[uploaded_data]"
                        {
                            let (temp, f) = match TempUploadFile::create() {
                                Ok(v) => v,
                                Err(e) => {
                                    drain_body(&mut body).await;
                                    return Err(MultipartStreamErr::Io(e));
                                }
                            };
                            state = State::FileBody {
                                field_name,
                                filename,
                                content_type: part_ct,
                                writer: std::io::BufWriter::with_capacity(64 * 1024, f),
                                temp,
                                hasher: Md5Hasher::new(),
                                size: 0,
                            };
                        } else {
                            state = State::FieldBody { name: field_name, data: Vec::new() };
                        }
                        progressed = true;
                    } else if buf.len() > 64 * 1024 || eof {
                        drain_body(&mut body).await;
                        return Err(MultipartStreamErr::BadRequest);
                    }
                }
                State::FieldBody { name, data } => {
                    if let Some((data_end, next_start)) = find_part_boundary(&buf, &delim, eof) {
                        let chunk = &buf[..data_end];
                        retained_size = retained_size.saturating_add(chunk.len());
                        if retained_size > crate::api::params::MULTIPART_RETAINED_LIMIT {
                            drain_body(&mut body).await;
                            return Err(MultipartStreamErr::RetainedLimit);
                        }
                        data.extend_from_slice(chunk);
                        let field_name = std::mem::take(name);
                        let field_val = String::from_utf8_lossy(data).into_owned();
                        if !field_name.is_empty() {
                            fields.push((field_name, field_val));
                        }
                        buf.drain(..next_start);
                        state = State::AfterBoundary;
                        progressed = true;
                    } else if eof {
                        return Err(MultipartStreamErr::BadRequest);
                    } else if buf.len() > tail_keep {
                        let safe = buf.len() - tail_keep;
                        retained_size = retained_size.saturating_add(safe);
                        if retained_size > crate::api::params::MULTIPART_RETAINED_LIMIT {
                            drain_body(&mut body).await;
                            return Err(MultipartStreamErr::RetainedLimit);
                        }
                        data.extend_from_slice(&buf[..safe]);
                        buf.drain(..safe);
                    }
                }
                State::FileBody { writer, hasher, size, .. } => {
                    if let Some((data_end, next_start)) = find_part_boundary(&buf, &delim, eof) {
                        let chunk = &buf[..data_end];
                        if let Err(e) = writer.write_all(chunk).and_then(|()| writer.flush()) {
                            drain_body(&mut body).await;
                            return Err(MultipartStreamErr::Io(e));
                        }
                        hasher.update(chunk);
                        *size += chunk.len() as i64;
                        buf.drain(..next_start);
                        let finished = std::mem::replace(&mut state, State::AfterBoundary);
                        if let State::FileBody { field_name, filename, content_type, temp, hasher, size, .. } = finished {
                            if !field_name.is_empty() {
                                file_out = Some(StreamedFile {
                                    filename,
                                    content_type,
                                    temp,
                                    size,
                                    md5: hasher.finish(),
                                });
                            }
                        }
                        progressed = true;
                    } else if eof {
                        return Err(MultipartStreamErr::BadRequest);
                    } else if buf.len() > tail_keep {
                        let safe = buf.len() - tail_keep;
                        if let Err(e) = writer.write_all(&buf[..safe]) {
                            drain_body(&mut body).await;
                            return Err(MultipartStreamErr::Io(e));
                        }
                        hasher.update(&buf[..safe]);
                        *size += safe as i64;
                        buf.drain(..safe);
                    }
                }
                State::Done => {
                    drain_body(&mut body).await;
                    return Ok(StreamedMultipart { fields, file: file_out });
                }
            }
        }
        if eof {
            return Err(MultipartStreamErr::BadRequest);
        }
        match std::future::poll_fn(|cx| body.as_mut().poll_frame(cx)).await {
            Some(Ok(frame)) => {
                if let Ok(chunk) = frame.into_data() {
                    buf.extend_from_slice(&chunk);
                }
            }
            Some(Err(_)) => return Err(MultipartStreamErr::BadRequest),
            None => eof = true,
        }
    }
}

/// Find the end of the current part body and the start of the bytes immediately
/// after `--{boundary}` inside `buf`. Returns `(data_end, after_delim)`.
fn find_part_boundary(buf: &[u8], delim: &[u8], eof: bool) -> Option<(usize, usize)> {
    let mut offset = 0;
    while let Some(rel) = find_bytes(&buf[offset..], delim) {
        let pos = offset + rel;
        let (data_end, line_ok) = if pos >= 2 && &buf[pos - 2..pos] == b"\r\n" {
            (pos - 2, true)
        } else if pos >= 1 && buf[pos - 1] == b'\n' {
            (pos - 1, true)
        } else if pos == 0 {
            (0, true)
        } else {
            (pos, false)
        };
        let after = pos + delim.len();
        if line_ok {
            if buf.len() >= after + 2 {
                if &buf[after..after + 2] == b"--"
                    || &buf[after..after + 2] == b"\r\n"
                    || buf[after] == b'\n'
                {
                    return Some((data_end, after));
                }
            } else if eof {
                if buf.get(after) == Some(&b'\n') {
                    return Some((data_end, after));
                }
            } else {
                // Wait for the 2 bytes following the boundary to arrive.
                return None;
            }
        }
        offset = pos + 1;
    }
    None
}

/// `FilesController#api_create` (`POST /files_api`): receives the multipart file
/// upload for local storage, writes it to [`LocalStore`], updates the `Attachment`
/// row, and redirects `302 Found` to `/api/v1/files/:id/create_success`.
pub async fn receive_upload(app: AppState, req: axum::extract::Request) -> Response {
    let (parts, body) = req.into_parts();
    // Only multipart requests can supply a signed policy and a file.
    // Drain other media types without closing the socket mid-upload.
    let ct = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let multipart = ct.to_ascii_lowercase().starts_with("multipart/form-data");
    let form = if multipart {
        match stream_multipart_upload(ct, body).await {
            Ok(form) => Some(form),
            Err(MultipartStreamErr::BadRequest) => None,
            Err(MultipartStreamErr::RetainedLimit) => return crate::api::failsafe(),
            Err(MultipartStreamErr::Io(e)) => {
                upload_error(e);
                return crate::after_write::respond(&app, &parts, Body::empty()).await;
            }
        }
    } else {
        let mut body = std::pin::pin!(body);
        drain_body(&mut body).await;
        None
    };
    let res = receive_upload_inner(&app, &parts, form).await;
    match res {
        Ok(mut resp) => {
            if resp.status() == StatusCode::BAD_REQUEST {
                let json = parts.headers.get(header::ACCEPT)
                    .is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
                let mime = if json { "application/json" } else { "text/html" };
                resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
            }
            // ApplicationController#cache_buster: every non-XHR response,
            // the success redirect included (/files_api is not api_request?).
            if !parts.headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest")) {
                resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                resp.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
            }
            resp
        }
        Err(()) => crate::after_write::respond(&app, &parts, Body::empty()).await,
    }
}

// The upload endpoint runs outside the normal action wrapper. Storage
// configuration already records its exception with Fallback::raised.
// Record IO and SQL errors here so a failed upload is never replayed.
fn upload_error(error: impl std::fmt::Debug + 'static) {
    crate::after_write::note_error(&error, &error);
}

async fn receive_upload_inner(
    app: &AppState,
    parts: &axum::http::request::Parts,
    form: Option<StreamedMultipart>,
) -> Result<Response, ()> {
    let store = LocalStore::from_env(app.test_mode).map_err(|_| ())?;
    let now = crate::ctx::request_clock(app, &parts.headers).now_naive();
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let query_params = Params::from_query(parts.uri.query().unwrap_or(""));

    let Some(form) = form else {
        return Ok(StatusCode::BAD_REQUEST.into_response_empty());
    };
    let policy_str = form.field("Policy").map(str::to_string);
    let sig_str = form.field("Signature").map(str::to_string);
    let extra_on_dup = form.field("on_duplicate").map(str::to_string);
    let extra_quota = form.field("quota_exemption").map(str::to_string);
    let extra_inc: Vec<String> = form
        .fields
        .iter()
        .filter(|(k, _)| k == "success_include" || k == "success_include[]")
        .map(|(_, v)| v.clone())
        .collect();
    let file_opt = form.file;

    let (Some(policy_str), Some(sig_str)) = (policy_str, sig_str) else {
        return Ok(StatusCode::BAD_REQUEST.into_response_empty());
    };
    let Some(att_id) = decode_local_policy(&policy_str, &sig_str, &app.encryption_keys, now) else {
        return Ok(StatusCode::BAD_REQUEST.into_response_empty());
    };

    let pool = app.db.default_pool();
    let Some(att) = fdb::attachment_by_id(pool, att_id).await.map_err(upload_error)? else {
        return Ok(StatusCode::BAD_REQUEST.into_response_empty());
    };
    if !matches!(
        att.workflow_state.as_deref(),
        Some("unattached" | "unattached_temporary")
    ) {
        return Ok(StatusCode::BAD_REQUEST.into_response_empty());
    }

    let Some(mut uploaded) = file_opt else {
        return Ok(StatusCode::BAD_REQUEST.into_response_empty());
    };

    // Determine filename & content_type from uploaded file or precreated attachment
    let orig_name = uploaded
        .filename
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(att.filename.as_deref())
        .unwrap_or("file");
    let fname = att
        .filename
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| sanitize_filename(orig_name));
    let display_name = att
        .display_name
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| truncate_filename(orig_name, 255));
    let content_type = att
        .content_type
        .clone()
        .filter(|s| !s.is_empty() && s != "unknown/unknown")
        .or_else(|| {
            uploaded
                .content_type
                .clone()
                .filter(|s| !s.is_empty() && s != "application/octet-stream")
        })
        .unwrap_or_else(|| mimetype(&fname).to_string());

    let stored_fname = replacement_filename(&fname, now);
    let stored = store
        .persist_file(att.id, &stored_fname, &mut uploaded.temp, uploaded.size, uploaded.md5)
        .map_err(upload_error)?;

    let att = fdb::update_uploaded_attachment(
        pool,
        att.id,
        &stored_fname,
        &display_name,
        &content_type,
        stored.size,
        &stored.md5,
        now,
    )
    .await.map_err(upload_error)?;

    let scheme = h("x-forwarded-proto").unwrap_or("http");
    let host = h("host").unwrap_or("localhost");
    let origin = format!("{scheme}://{host}");

    let on_dup = query_params
        .get("on_duplicate")
        .map(str::to_string)
        .or(extra_on_dup);
    let quota_ex = query_params
        .get("quota_exemption")
        .map(str::to_string)
        .or(extra_quota);
    let mut includes = query_params.array("success_include");
    if includes.is_empty() {
        includes = extra_inc;
    }

    let mut q_parts: Vec<(String, String)> = Vec::new();
    for inc in &includes {
        q_parts.push(("include[]".into(), inc.clone()));
    }
    if let Some(od) = on_dup.filter(|s| !s.is_empty()) {
        q_parts.push(("on_duplicate".into(), od));
    }
    if let Some(qe) = quota_ex.filter(|s| !s.is_empty()) {
        q_parts.push(("quota_exemption".into(), qe));
    }
    if let Some(uuid) = att.uuid.as_deref() {
        q_parts.push(("uuid".into(), uuid.to_string()));
    }
    q_parts.sort_by(|a, b| a.0.cmp(&b.0));
    let qs = q_parts
        .iter()
        .map(|(k, v)| format!("{}={}", pct_encode(k), pct_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let location = format!("{origin}/api/v1/files/{}/create_success?{qs}", att.id);

    Ok(crate::redirect::found(&location))
}

/// `FilesController#api_create_success` (`GET|POST /api/v1/files/:id/create_success`).
pub enum ContextCallback {
    None,
    ContentMigration(canvas_db::migrations_rows::ContentMigrationRow),
    SisBatch(canvas_db::sis_jobs_rows::SisBatchRow),
}

pub enum CompleteUploadStep {
    Response(Response),
    Ready {
        att: AttachmentRow,
        callback: ContextCallback,
        now: NaiveDateTime,
    },
}

pub async fn complete_upload_begin(
    call: &Call,
    id: i64,
) -> Result<CompleteUploadStep, Fallback> {
    let _store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let Some(uuid) = call.params.get("uuid") else {
        return Ok(CompleteUploadStep::Response(StatusCode::BAD_REQUEST.into_response_empty()));
    };
    let Some(att) = fdb::attachment_by_id_and_uuid(pool, id, uuid).await? else {
        return Ok(CompleteUploadStep::Response(StatusCode::BAD_REQUEST.into_response_empty()));
    };
    if att.file_state.as_deref() != Some("deleted") {
        return Ok(CompleteUploadStep::Response(StatusCode::BAD_REQUEST.into_response_empty()));
    }

    // validate_on_duplicate
    let on_dup = call.params.get("on_duplicate").filter(|s| !s.is_empty());
    if let Some(od) = on_dup {
        if !matches!(od, "rename" | "overwrite" | "error") {
            return Ok(CompleteUploadStep::Response(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "invalid on_duplicate option" }),
            ))));
        }
    }

    // Check quota unless valid `quota_exemption` hmac or submission folder is present.
    let folder_for_submissions = match att.folder_id {
        Some(fid) => fdb::folder_by_id(pool, fid)
            .await?
            .is_some_and(|f| f.submission_context_code.is_some()),
        None => false,
    };
    let exempt = folder_for_submissions
        || call
            .params
            .get("quota_exemption")
            .is_some_and(|hmac| verify_quota_exemption_key(hmac, uuid, &call.ctx.app.encryption_keys));

    // Only ContentMigration and SisBatch implement file_upload_success_callback.
    // A dangling polymorphic association is nil: get_quota(nil) returns zero
    // and a quota-exempt upload skips both the quota check and the callback.
    let (quota_ctx, callback) = match (att.context_type.as_deref(), att.context_id) {
        (Some("ContentMigration"), Some(cid)) => {
            match canvas_db::migrations_rows::content_migration_by_id(pool, cid).await? {
                Some(cm) => (
                    cm.context_type.clone().map(|kind| (kind, cm.context_id)),
                    ContextCallback::ContentMigration(cm),
                ),
                None => (None, ContextCallback::None),
            }
        }
        (Some("SisBatch"), Some(cid)) => {
            let batch = match canvas_db::sis_jobs_rows::sis_batch_account_id(pool, cid).await? {
                Some(account) => canvas_db::sis_jobs_rows::find_sis_batch(pool, account, cid).await?,
                None => None,
            };
            match batch {
                Some(batch) => (Some(("Account".to_string(), batch.account_id)), ContextCallback::SisBatch(batch)),
                None => (None, ContextCallback::None),
            }
        }
        (Some(kind), Some(cid)) => (Some((kind.to_string(), cid)), ContextCallback::None),
        _ => (None, ContextCallback::None),
    };

    if !exempt {
        let (quota, used) = match quota_ctx {
            Some((ct, cid)) => {
                let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
                fdb::get_quota(pool, &ct, cid, site_admin).await?
            }
            None => (0, 0),
        };
        if quota < used.saturating_add(att.size.unwrap_or(0)) {
            return Ok(CompleteUploadStep::Response(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "file size exceeds quota limits" }),
            ))));
        }
    }

    let att = fdb::mark_attachment_available(pool, att.id, now).await?;
    if let (Some(kind), Some(id)) = (att.context_type.as_deref(), att.context_id) {
        fdb::touch_context(pool, kind, id, now).await.map_err(Fallback::after_write)?;
        if kind != "SisBatch" && att.encoding.is_none() && att.content_type.as_deref().is_some_and(|s| s.contains("text")) {
            let shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
            let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
            enqueue_infer_encoding(&mut conn, att.id, shard, now).await?;
        }
    }
    let on_dup_mode = on_dup.unwrap_or("overwrite");
    let att = handle_duplicates(pool, &att, on_dup_mode, None, now).await?;
    Ok(CompleteUploadStep::Ready { att, callback, now })
}

pub async fn complete_upload_finish(
    call: Call,
    att: AttachmentRow,
    now: NaiveDateTime,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();

    let mut includes = Vec::new();
    // `Array(params[:include])`: avatar, then the preview
    let requested: Vec<String> = match call.params.value("include") {
        Some(crate::api::Param::List(items)) => items.iter().filter_map(|p| p.text().map(str::to_string)).collect(),
        Some(p) => p.text().map(str::to_string).into_iter().collect(),
        None => Vec::new(),
    };
    if requested.iter().any(|s| s == "avatar") {
        includes.push("avatar".to_string());
    }
    // an explicit `include[]=preview_url` replaces the implicit `enhanced_preview_url`
    let preview_url = requested.iter().any(|s| s == "preview_url");
    if preview_url {
        includes.push("preview_url".to_string());
    } else if matches!(
        att.context_type.as_deref(),
        Some("User" | "Course" | "Group")
    ) {
        includes.push("enhanced_preview_url".to_string());
    }
    if att.usage_rights_id.is_some() {
        includes.push("usage_rights".to_string());
    }

    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let in_app = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Session));
    let domain_root = call.ctx.domain_root_account.id;
    let need = AttachmentNeed {
        attachments: vec![att.id],
        folders: vec![],
        include_users: includes.iter().any(|s| s == "user"),
        include_canvadoc_id: includes.iter().any(|s| s == "canvadoc_document_id"),
        can_view_hidden: None,
        now: Some(now),
    };
    let arows = AttachmentRows::load(pool, &need, domain_root).await?;
    let mut scope = arows.policy_scope(viewer, domain_root);
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    scope.accounts.push(AccountId(site_admin));
    let facts = load_files(pool, &scope).await?;
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: call.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
    let bp_course = if att.context_type.as_deref() == Some("Course") {
        att.context_id
    } else {
        None
    };
    let enc_key = call.ctx.app.encryption_keys.first().map(String::as_str);
    crate::routes::attachment_json_raises(&arows, att.id, viewer, &includes)?;
    let mut facts = facts;
    let mut retried = false;
    let mut map = loop {
        let r = pflags
            .settle(&env, |features| {
                let p = Policy::new(&facts, features, now);
                attachment_json(
                    &p,
                    &arows,
                    viewer,
                    domain_root,
                    &call.origin,
                    att.id,
                    &AttachmentUrlOpts::default(),
                    &AttachmentOpts {
                        includes: &includes,
                        omit_verifier_in_app: true,
                        in_app,
                        blueprint_course_id: bp_course,
                        encryption_key: enc_key,
                        avatar_api_request: Some(call.ctx.api),
                        ..AttachmentOpts::default()
                    },
                )
            })
            .await
            .map_err(crate::api::raised::db_err)?;
        match r {
            Err(canvas_serializers::ProjectionError::AttachmentLock(_)) if !retried => {
                retried = true;
                let locks = crate::routes::module_gate_locks(&call.ctx, &facts, att.id, viewer).await?;
                facts.files.gated_tag_locks.extend(locks);
            }
            r => break r?,
        }
    };

    // `doc_preview_json(@attachment)` adds `canvadoc_session_url` when unlocked.
    if map.get("locked_for_user") != Some(&Value::Bool(true)) {
        let iwork = pflags
            .settle(&env, |features| {
                let p = Policy::new(&facts, features, now);
                p.feature_enabled(AccountId(domain_root), "docviewer_enable_iwork_files")
            })
            .await
            .map_err(crate::api::raised::db_err)?;
        let url = doc_preview_canvadoc_url(
            &arows,
            &att,
            viewer,
            iwork,
            enc_key,
            call.params.get("access_token"),
        );
        map.insert("canvadoc_session_url".into(), url.map_or(Value::Null, Value::String));
    }
    Ok(call.json(Value::Object(map)))
}

/// `Attachment#canvadoc_url(user, {}, access_token:)` using preloaded [`AttachmentRows`].
pub fn doc_preview_canvadoc_url(
    arows: &AttachmentRows,
    att: &AttachmentRow,
    viewer: Option<i64>,
    iwork_enabled: bool,
    encryption_key: Option<&str>,
    query_access_token: Option<&str>,
) -> Option<String> {
    if arows.canvadocs_enabled != Some(true) {
        return None;
    }
    let for_sub = att
        .folder_id
        .is_some_and(|fid| arows.canvadoc_submission_folders.contains(&fid));
    if !canvas_serializers::attachment::is_canvadocable(
        att.content_type.as_deref(),
        for_sub,
        iwork_enabled,
    ) {
        return None;
    }
    let key = encryption_key?;
    let user_gid = viewer.map(|v| canvas_db::shards::global_id(arows.default_shard_id, v));
    Some(canvas_serializers::attachment::canvadoc_session_url(
        serde_json::Map::new(),
        user_gid,
        att.id,
        key,
        query_access_token,
    ))
}

// ---------------------------------------------------------------------------
// Verifiers (`Attachments::Verification`) & File Download
// ---------------------------------------------------------------------------

/// Attachment#url_ttl applies to both InstFS and S3.
pub async fn url_ttl(pool: &canvas_db::PgPool, att: &AttachmentRow) -> Result<i64, Fallback> {
    let Some(root) = att.root_account_id else { return Ok(86400) };
    let settings = canvas_db::accounts::layout(pool, root).await?.and_then(|a| a.settings);
    let parsed = settings.as_deref().map(crate::api::raised::yaml).transpose()?;
    Ok(parsed.as_ref().and_then(|v| v.get("s3_url_ttl_seconds"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())).unwrap_or(86400))
}

/// Streams a locally stored file matching `AttachmentHelper#render_or_redirect_to_stored_file`.
pub async fn send_local_file(
    pool: &canvas_db::PgPool,
    store: &LocalStore,
    att: &AttachmentRow,
    inline: bool,
    now: NaiveDateTime,
) -> Result<Response, Fallback> {
    send_file_with_rescue(pool, store, att, inline, now, |class, message| {
        Err(Fallback::raised(class, message))
    }).await
}

/// FilesController rescues storage errors locally. LTI uses the ordinary
/// exception handler. Both apply the same storage and signing rules.
pub async fn send_file_with_rescue(
    pool: &canvas_db::PgPool,
    store: &LocalStore,
    att: &AttachmentRow,
    inline: bool,
    now: NaiveDateTime,
    rescue: impl FnOnce(&'static str, String) -> Result<Response, Fallback>,
) -> Result<Response, Fallback> {
    // FileSystemBackend#full_filename returns nil for a blank name.
    let Some((path_id, fname)) = resolve_storage_location(pool, att).await?
        .filter(|(_, name)| !name.trim().is_empty()) else {
        return rescue("TypeError", "no implicit conversion of nil into String".into());
    };
    if let Some(bucket) = &store.bucket {
        let root = if path_id != att.id { fdb::attachment_by_id(pool, path_id).await? } else { None };
        let key = s3::Bucket::key(root.as_ref().unwrap_or(att), &store.path_prefix);
        let display = att.display_name.as_deref().unwrap_or(&fname);
        let url = bucket.get_url(&key, display, inline, now, url_ttl(pool, att).await?);
        let mut res = crate::redirect::found(&url);
        res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        set_cache_header(res.headers_mut(), att, &fname, now);
        return Ok(res);
    }
    let bytes = match store.read(path_id, &fname) {
        Ok(bytes) => bytes,
        Err(error) => {
            let path = store.rails_full_filename(path_id, &fname);
            if error.kind() == std::io::ErrorKind::NotFound {
                return rescue("Errno::ENOENT", format!("No such file or directory @ rb_file_s_size - {path}"));
            }
            return rescue("ActionController::MissingFile", format!("Cannot read file {path}"));
        }
    };

    let ct = match (&att.content_type, &att.encoding) {
        (Some(c), Some(enc)) if !enc.is_empty() => format!("{c}; charset={enc}"),
        (Some(c), _) => c.clone(),
        (None, _) => "application/octet-stream".into(),
    };
    let disp_kind = if inline { "inline" } else { "attachment" };
    let dname = att
        .display_name
        .as_deref()
        .or(att.filename.as_deref())
        .unwrap_or("File");
    let disp = format!("{disp_kind}; {}", disposition_filename(dname));

    let mut resp = Response::new(Body::from(bytes));
    let headers = resp.headers_mut();
    headers.insert(
        header::HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    if let Ok(v) = HeaderValue::from_str(&ct) {
        headers.insert(header::CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&disp) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }

    set_cache_header(headers, att, &fname, now);
    Ok(resp)
}

/// `AttachmentHelper#set_cache_header(attachment, direct = true)`.
pub fn set_cache_header(headers: &mut axum::http::HeaderMap, att: &AttachmentRow, fname: &str, now: NaiveDateTime) {
    let is_text_or_html = att
        .content_type
        .as_deref()
        .is_some_and(|c| c.starts_with("text"))
        || fname.ends_with(".html")
        || fname.ends_with(".htm");
    if !is_text_or_html {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=86400, private"),
        );
        let expires = (now + TimeDelta::days(1))
            .and_utc()
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        if let Ok(v) = HeaderValue::from_str(&expires) {
            headers.insert(header::EXPIRES, v);
        }
    } else {
        headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
}

/// `Attachment#disposition_filename` (`app/models/attachment.rb:1272-1284`).
pub fn disposition_filename(display_name: &str) -> String {
    let mut quoted_ascii = String::with_capacity(display_name.len());
    for ch in display_name.chars() {
        if ch.is_ascii() {
            let b = ch as u8;
            if b <= 0x1f || b == b'"' || b == 0x7f {
                quoted_ascii.push('\\');
            }
            quoted_ascii.push(ch);
        } else {
            quoted_ascii.push('_');
        }
    }
    let mut quoted_unicode = String::from("UTF-8''");
    for b in display_name.as_bytes() {
        if b.is_ascii_alphanumeric() || *b == b'.' {
            quoted_unicode.push(*b as char);
        } else {
            quoted_unicode.push_str(&format!("%{b:02X}"));
        }
    }
    format!("filename=\"{quoted_ascii}\"; filename*={quoted_unicode}")
}

// ---------------------------------------------------------------------------
// Duplicate handling & Filename helpers
// ---------------------------------------------------------------------------

/// `Attachment#handle_duplicates(method, opts)`
pub async fn handle_duplicates(
    pool: &canvas_db::PgPool,
    att: &AttachmentRow,
    method: &str,
    custom_name: Option<&str>,
    now: NaiveDateTime,
) -> Result<AttachmentRow, canvas_db::Error> {
    let Some(folder_id) = att.folder_id else {
        return Ok(att.clone());
    };
    let is_submissions = fdb::folder_by_id(pool, folder_id)
        .await?
        .is_some_and(|f| f.submission_context_code.is_some());
    let effective = if is_submissions { "rename" } else { method };

    match effective {
        "rename" => {
            let existing = fdb::active_display_names_in_folder(pool, folder_id, att.id).await?;
            let base_name = custom_name
                .or(att.display_name.as_deref())
                .unwrap_or("File");
            let unique = make_unique_filename(base_name, &existing, 1);
            if att.display_name.as_deref() != Some(unique.as_str()) {
                fdb::update_attachment_display_name(pool, att.id, &unique).await?;
                let mut updated = att.clone();
                updated.display_name = Some(unique);
                return Ok(updated);
            }
            Ok(att.clone())
        }
        "overwrite" => fdb::overwrite_duplicates(pool, att, now).await,
        _ => Ok(att.clone()),
    }
}

pub use canvas_db::files_store::make_unique_filename;

/// `Attachment.truncate_filename(filename, max_len)`
pub fn truncate_filename(filename: &str, max_len: usize) -> String {
    if filename.chars().count() <= max_len {
        return filename.to_string();
    }
    if let Some(dot) = filename.rfind('.') {
        let ext: String = filename[dot..].chars().take((max_len / 2) + 1).collect();
        let ext_chars = ext.chars().count();
        let base: String = filename[..dot]
            .chars()
            .take(max_len.saturating_sub(ext_chars))
            .collect();
        format!("{base}{ext}")
    } else {
        filename.chars().take(max_len).collect()
    }
}

/// `AttachmentFu::Backends::FileSystemBackend#sanitize_filename`
pub fn sanitize_filename(filename: &str) -> String {
    truncate_filename(filename, 255).replace(['/', ' '], "_")
}

/// `Api::V1::Attachment#infer_filename_from_url`.
pub fn infer_filename_from_url(url: &str) -> Option<String> {
    if url.trim().is_empty() {
        return Some(url.to_string());
    }
    // Reject obvious invalid URI characters that Ruby `URI.parse` rejects.
    if url.bytes().any(|b| {
        b <= 0x20 || matches!(b, b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`')
    }) {
        return None;
    }
    if url.bytes().filter(|&b| b == b'#').count() > 1 {
        return None;
    }
    let without_frag = url.split('#').next().unwrap_or(url);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let path = if let Some((_, rest)) = without_query.split_once("://") {
        match rest.find('/') {
            Some(idx) => &rest[idx..],
            None => "",
        }
    } else {
        without_query
    };
    if path.is_empty() {
        return Some(String::new());
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return Some("/".to_string());
    }
    Some(
        trimmed
            .rsplit('/')
            .next()
            .unwrap_or(trimmed)
            .to_string(),
    )
}

/// `Attachment.clone_url_strand(url)`: returns `Some(host_suffix)` for
/// `["file_download", host_suffix]`, or `None` for plain `"file_download"`.
pub fn clone_url_strand_suffix(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.bytes().any(|b| {
        b <= 0x20 || matches!(b, b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`')
    }) {
        return None;
    }
    if trimmed.bytes().filter(|&b| b == b'#').count() > 1 {
        return None;
    }
    let normalized = if trimmed.contains("://") {
        trimmed.to_string()
    } else if trimmed.starts_with('/') || trimmed.starts_with('#') || trimmed.starts_with('?') {
        return None;
    } else {
        format!("http://{trimmed}")
    };
    let (scheme, rest) = normalized.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(after_open) = host_port.strip_prefix('[') {
        after_open.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
    {
        return None;
    }
    let first_dot = host.rfind('.');
    let second_dot = first_dot.and_then(|idx| host[..idx].rfind('.'));
    let suffix = match second_dot {
        Some(idx) => &host[idx + 1..],
        None => host,
    };
    Some(suffix.to_string())
}

pub fn infer_upload_filename(params: &Params) -> Option<String> {
    params
        .get("name")
        .or_else(|| params.get("filename"))
        .map(str::to_string)
        .or_else(|| params.get("url").and_then(infer_filename_from_url))
}

pub fn infer_upload_content_type(params: &Params, default: &str) -> String {
    if let Some(ct) = params
        .get("content_type")
        .filter(|s| !s.is_empty() && *s != "unknown/unknown")
    {
        return ct.to_string();
    }
    for key in ["name", "filename", "url"] {
        if let Some(f) = params.get(key) {
            let candidate = if key == "url" {
                f.split(['?', '#']).next().unwrap_or(f)
            } else {
                f
            };
            let m = mimetype(candidate);
            if m != "unknown/unknown" {
                return m.to_string();
            }
        }
    }
    default.to_string()
}

/// Extension -> MIME type table matching `gems/canvas_mimetype_fu/lib/canvas_mimetype_fu/mime_types.yml`.
pub fn mimetype(filename: &str) -> &'static str {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let Some(ext) = ext else {
        return "unknown/unknown";
    };
    match ext.as_str() {
        "txt" | "text" | "log" | "md" | "markdown" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "csv" => "text/csv",
        "js" | "mjs" => "application/javascript",
        "json" => "application/json",
        "xml" => "application/xml",
        "rtf" => "application/rtf",
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "zip" => "application/zip",
        "gz" | "gzip" => "application/x-gzip",
        "tar" => "application/x-tar",
        "rar" => "application/x-rar",
        "7z" => "application/x-7z-compressed",
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/vnd.microsoft.icon",
        "tif" | "tiff" => "image/tiff",
        "mp3" => "audio/mpeg",
        "wav" => "audio/x-wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/mp4",
        "mp4" | "m4v" => "video/mp4",
        "mov" | "qt" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "webm" => "video/webm",
        "wmv" => "video/x-ms-wmv",
        "mpg" | "mpeg" => "video/mpeg",
        "3gp" | "3gpp" => "video/3gpp",
        "flv" => "video/x-flv",
        "swf" => "application/x-shockwave-flash",
        "vtt" => "text/vtt",
        "srt" => "application/x-subrip",
        "imscc" => "application/zip",
        "rb" => "application/x-ruby",
        "py" => "text/x-python",
        "java" => "text/x-java",
        "c" => "text/x-csrc",
        "cpp" | "cc" => "text/x-c++src",
        "h" => "text/x-chdr",
        "cs" => "text/x-csharp",
        "sh" => "application/x-shellscript",
        "yml" | "yaml" => "text/yaml",
        _ => "unknown/unknown",
    }
}

pub fn extension_for_mime(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "text/plain" => "txt",
        "text/html" => "html",
        "text/css" => "css",
        "text/csv" => "csv",
        "application/pdf" => "pdf",
        "application/json" => "json",
        "application/xml" => "xml",
        "application/zip" => "zip",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "image/webp" => "webp",
        "audio/mpeg" => "mp3",
        "video/mp4" => "mp4",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Crypto / Policy signing / JWT / UUID / MD5
// ---------------------------------------------------------------------------

/// `CanvasSlug.generate_securish_uuid(40)` — 40 random ASCII alphanumeric chars.
pub fn generate_uuid() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut raw = [0u8; 40];
    getrandom::fill(&mut raw).expect("OS randomness");
    raw.iter()
        .map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char)
        .collect()
}

pub fn generate_uuid_v4_like() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// `Attachment#quota_exemption_key`
pub fn quota_exemption_key(uuid: &str, encryption_key: &str) -> String {
    let full = canvas_core::token::hashed(&format!("{uuid}quota_exempt"), encryption_key);
    full[..10.min(full.len())].to_string()
}

/// `Attachment#verify_quota_exemption_key`
pub fn verify_quota_exemption_key(hmac: &str, uuid: &str, encryption_keys: &[String]) -> bool {
    encryption_keys
        .iter()
        .any(|k| constant_time_eq(hmac.as_bytes(), quota_exemption_key(uuid, k).as_bytes()))
}

/// `Attachments::LocalStorage#sign_policy`: Base64(HMAC-SHA1("local_storage" + key, policy_encoded)).
pub fn sign_local_policy(policy_encoded: &str, encryption_key: &str) -> String {
    let secret = format!("local_storage{encryption_key}");
    let hex = canvas_core::token::hashed(policy_encoded, &secret);
    let raw = hex_to_bytes(&hex).unwrap_or_default();
    B64.encode(raw)
}

/// `Attachment.decode_policy(policy_str, signature_str)` -> `Some(attachment_id)` if valid & unexpired.
pub fn decode_local_policy(
    policy_str: &str,
    signature_str: &str,
    encryption_keys: &[String],
    now: NaiveDateTime,
) -> Option<i64> {
    if policy_str.is_empty() || signature_str.is_empty() {
        return None;
    }
    let sig_clean: String = signature_str.chars().filter(|c| !c.is_whitespace()).collect();
    let valid_sig = encryption_keys.iter().any(|key| {
        let expected = sign_local_policy(policy_str, key);
        constant_time_eq(expected.as_bytes(), sig_clean.as_bytes())
    });
    if !valid_sig {
        return None;
    }
    let decoded = B64.decode(policy_str.trim()).ok()?;
    let val: Value = serde_json::from_slice(&decoded).ok()?;
    let exp_str = val.get("expiration")?.as_str()?;
    let exp = DateTime::parse_from_rfc3339(exp_str).ok()?.naive_utc();
    if exp < now {
        return None;
    }
    val.get("attachment_id")?.as_i64()
}

/// Verifies an HS256 / HS512 JWT (`CanvasSecurity.decode_jwt`) against `keys`.
pub fn decode_jwt(token: &str, keys: &[String], now_ts: i64) -> Option<Value> {
    let mut parts = token.split('.');
    let hdr_b64 = parts.next()?;
    let pay_b64 = parts.next()?;
    let sig_b64 = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let hdr: Value = serde_json::from_slice(&B64URL.decode(hdr_b64).ok()?).ok()?;
    let alg = hdr.get("alg")?.as_str()?;
    let sig = B64URL.decode(sig_b64).ok()?;
    let signing_input = format!("{hdr_b64}.{pay_b64}");

    let verified = keys.iter().any(|key| match alg {
        "HS256" => {
            let Ok(mut m) = Hmac::<Sha256>::new_from_slice(key.as_bytes()) else {
                return false;
            };
            m.update(signing_input.as_bytes());
            constant_time_eq(&m.finalize().into_bytes(), &sig)
        }
        "HS512" => {
            let Ok(mut m) = Hmac::<Sha512>::new_from_slice(key.as_bytes()) else {
                return false;
            };
            m.update(signing_input.as_bytes());
            constant_time_eq(&m.finalize().into_bytes(), &sig)
        }
        _ => false,
    });
    if !verified {
        return None;
    }
    let payload: Value = serde_json::from_slice(&B64URL.decode(pay_b64).ok()?).ok()?;
    if let Some(exp) = payload.get("exp").and_then(|v| v.as_i64()) {
        if exp < now_ts {
            return None;
        }
    }
    Some(payload)
}

/// Incremental RFC 1321 MD5 hasher for streaming uploads.
struct Md5Hasher {
    state: [u32; 4],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Md5Hasher {
    fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(state: &mut [u32; 4], block: &[u8; 64]) {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
            5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
            4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
            0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
            0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
            0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
            0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
            0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
            0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
        ];
        let mut m = [0u32; 16];
        for (i, w) in block.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        }
        let [mut a, mut b, mut c, mut d] = *state;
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
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_len = self.total_len.wrapping_add(input.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(input.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            input = &input[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        for chunk in input.chunks_exact(64) {
            let block: &[u8; 64] = chunk.try_into().unwrap();
            Self::compress(&mut self.state, block);
        }
        let rem = input.chunks_exact(64).remainder();
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    fn finish(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_le_bytes());
        let block = self.buf;
        Self::compress(&mut self.state, &block);
        let mut out = String::with_capacity(32);
        for w in self.state {
            for byte in w.to_le_bytes() {
                out.push_str(&format!("{byte:02x}"));
            }
        }
        out
    }
}

/// Pure RFC 1321 MD5 hex digest (32 lowercase hex chars).
pub fn md5_hex(input: &[u8]) -> String {
    let mut h = Md5Hasher::new();
    h.update(input);
    h.finish()
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

async fn check_folder_right(call: &Call, folder_id: i64, right: &str) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = FilesScope {
        users: viewer.into_iter().map(UserId).collect(),
        accounts: vec![AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)],
        folders: vec![folder_id],
        ..FilesScope::default()
    };
    let facts = load_files(pool, &scope).await?;
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
    let now = call.ctx.clock.now_naive();
    let ok = pflags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            facts
                .files
                .folders
                .get(&folder_id)
                .is_some_and(|f| p.grants(f, viewer.map(UserId), right))
        })
        .await
        .map_err(crate::api::raised::db_err)?;
    Ok(ok)
}

fn unauthorized(call: &Call) -> Response {
    call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    })
}

fn build_files_api_url(
    origin: &str,
    on_duplicate: Option<&str>,
    quota_exemption: Option<&str>,
    success_include: &[String],
) -> String {
    let mut q = BTreeMap::<String, Vec<String>>::new();
    if let Some(od) = on_duplicate {
        q.insert("on_duplicate".into(), vec![od.to_string()]);
    }
    if let Some(qe) = quota_exemption {
        q.insert("quota_exemption".into(), vec![qe.to_string()]);
    }
    if !success_include.is_empty() {
        q.insert("success_include[]".into(), success_include.to_vec());
    }
    if q.is_empty() {
        format!("{origin}/files_api")
    } else {
        let qs = q
            .iter()
            .flat_map(|(k, vs)| {
                vs.iter()
                    .map(move |v| format!("{}={}", pct_encode(k), pct_encode(v)))
            })
            .collect::<Vec<_>>()
            .join("&");
        format!("{origin}/files_api?{qs}")
    }
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

pub fn extract_boundary(ct: &str) -> Option<String> {
    for part in ct.split(';').skip(1) {
        let p = part.trim();
        if let Some(rest) = p
            .strip_prefix("boundary=")
            .or_else(|| p.strip_prefix("BOUNDARY="))
        {
            return Some(rest.trim_matches('"').to_string());
        }
    }
    None
}

fn extract_header_param(header: &str, key: &str) -> Option<String> {
    let target = format!("{key}=");
    for part in header.split(';').skip(1) {
        let p = part.trim();
        if let Some(val) = p.strip_prefix(&target) {
            return Some(val.trim_matches('"').to_string());
        }
    }
    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

trait EmptyResp {
    fn into_response_empty(self) -> Response;
}

impl EmptyResp for StatusCode {
    fn into_response_empty(self) -> Response {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = self;
        r
    }
}

/// Helper to build a [`FileContext`] from raw strings/ids.
pub fn file_context(ct: Option<&str>, cid: Option<i64>) -> FileContext {
    FileContext::parse(ct, cid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn partitioned_path_matches_attachment_fu() {
        assert_eq!(LocalStore::partitioned_segments(1), vec!["0000", "0001"]);
        assert_eq!(LocalStore::partitioned_segments(12345), vec!["0001", "2345"]);
        assert_eq!(
            LocalStore::partitioned_segments(12345678),
            vec!["1234", "5678"]
        );
    }

    #[test]
    fn unique_filename_matches_ruby() {
        let existing = vec!["foo.txt".to_string(), "foo-1.txt".to_string()];
        assert_eq!(make_unique_filename("bar.txt", &existing, 1), "bar.txt");
        assert_eq!(make_unique_filename("foo.txt", &existing, 1), "foo-2.txt");
        let tar = vec!["archive.tar.gz".to_string()];
        assert_eq!(
            make_unique_filename("archive.tar.gz", &tar, 1),
            "archive-1.tar.gz"
        );
    }

    #[test]
    fn multipart_parser_handles_fields_and_file() {
        let body = b"--B\r\nContent-Disposition: form-data; name=\"Policy\"\r\n\r\nabc\r\n--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"hi.txt\"\r\nContent-Type: text/plain\r\n\r\nhello world\r\n--B--\r\n";
        let form = parse_multipart("multipart/form-data; boundary=B", body).unwrap();
        assert_eq!(form.field("Policy"), Some("abc"));
        let f = form.file.unwrap();
        assert_eq!(f.filename.as_deref(), Some("hi.txt"));
        assert_eq!(f.content_type.as_deref(), Some("text/plain"));
        assert_eq!(f.bytes, b"hello world");
    }

    #[test]
    fn policy_sign_and_decode_round_trip() {
        let key = "facdd3a131ddd8988b14f6e4e01039c93cfa0160";
        let now = chrono::Utc::now().naive_utc();
        let exp = (now + TimeDelta::minutes(10))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let p = B64.encode(format!(r#"{{"expiration":"{exp}","attachment_id":42}}"#));
        let sig = sign_local_policy(&p, key);
        assert_eq!(decode_local_policy(&p, &sig, &[key.into()], now), Some(42));
        assert_eq!(decode_local_policy(&p, "bad", &[key.into()], now), None);
    }
}

/// `ActiveSupport::NumberHelper.number_to_human_size` (en, precision 3,
/// insignificant zeros stripped): `Attachment#readable_size`, quota text.
pub fn number_to_human_size(size: i64) -> String {
    match size {
        i64::MIN..=0 => return "0 Bytes".into(),
        1 => return "1 Byte".into(),
        2..=1023 => return format!("{size} Bytes"),
        _ => {}
    }
    const UNITS: [&str; 7] = ["Bytes", "KB", "MB", "GB", "TB", "PB", "EB"];
    let (mut val, mut unit) = (size as f64, 0);
    while val >= 1024.0 && unit + 1 < UNITS.len() {
        val /= 1024.0;
        unit += 1;
    }
    let before = (val.log10().floor() as usize) + 1;
    let decimals = 3usize.saturating_sub(before);
    let mut s = format!("{val:.decimals$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    format!("{s} {}", UNITS[unit])
}

/// Attachment#run_after_attachment_saved schedules delay.infer_encoding
/// on the attachment itself for text without a known encoding.
pub async fn enqueue_infer_encoding(
    conn: &mut canvas_db::PgConnection,
    id: i64,
    shard: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), crate::api::Fallback> {
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, Sender};
    let gid = canvas_core::id::GlobalId(id);
    let (local_id, job_shard) = if gid.shard() == 0 {
        (id, shard)
    } else {
        (gid.local(), gid.shard())
    };
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Attachment", local_id, "infer_encoding").sender(Sender::SelfObject),
    );
    let opts = RubyOptions {
        shard_id: ruby::shard_id_from_default(job_shard),
        ..Default::default()
    };
    ruby::enqueue(conn, &job, &opts, now).await.map_err(crate::api::Fallback::after_write)?;
    Ok(())
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    #[test]
    fn incremental_md5_matches_one_shot() {
        let data: Vec<u8> = (0..1000).map(|i| (i * 31 % 251) as u8).collect();
        let mut h = Md5Hasher::new();
        for chunk in data.chunks(17) {
            h.update(chunk);
        }
        assert_eq!(h.finish(), md5_hex(&data));
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"hello world"), "5eb63bbbe01eeed093cb22bb8f5acdc3");
    }

    #[test]
    fn part_boundary_finds_crlf_and_lf() {
        let delim = b"--abc";
        assert_eq!(find_part_boundary(b"hello\r\n--abc--", delim, false), Some((5, 12)));
        assert_eq!(find_part_boundary(b"hello\n--abc\r\n", delim, false), Some((5, 11)));
        // Incomplete boundary tail waits for more frames when not EOF.
        assert_eq!(find_part_boundary(b"hello\r\n--abc-", delim, false), None);
    }
}

/// `Account#file_namespace`, evaluated in `infer_namespace`'s
/// `shard.activate` on the attachment's shard (the shard of `on`): the local
/// id on the birth (login) shard, else the account's global asset string.
pub async fn current_namespace(pool: &canvas_db::PgPool, account_id: i64, on: i64) -> Result<String, Fallback> {
    if canvas_core::id::GlobalId(on).shard() == 0 {
        return Ok(format!("account_{account_id}"));
    }
    let login = canvas_db::shards::default_shard_id(pool).await?;
    Ok(format!("account_{}", canvas_db::shards::global_id(login, account_id)))
}
