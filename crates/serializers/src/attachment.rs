//! API v1 serializers for `Attachment` (`lib/api/v1/attachment.rb`),
//! `UsageRights` (`lib/api/v1/usage_rights.rb`), and `Folder`
//! (`lib/api/v1/folders.rb`).
//!
//! # Consumer API (shared by `files`, `submissions`, `discussions`, `inbox`, `quizzes`, `migrations`, `users`)
//!
//! Callers batch-load the rows they need once per request with
//! [`AttachmentRows::load`], build a [`canvas_policy::Policy`] using
//! [`canvas_policy::files_facts::load_files`] (or [`AttachmentRows::policy_scope`]),
//! and render JSON objects with [`attachment_json`], [`folder_json`], or
//! [`usage_rights_json`].
//!
//! ```ignore
//! let need = AttachmentNeed {
//!     attachments: vec![att_id],
//!     folders: vec![folder_id],
//!     include_users: includes.iter().any(|s| s == "user"),
//!     can_view_hidden: Some(can_view_hidden),
//!     now,
//! };
//! let arows = AttachmentRows::load(pool, &need, domain_root).await?;
//! let json = attachment_json(&p, &arows, viewer, domain_root, &origin, att_id, &opts)?;
//! ```
//!
//! Any input the port does not model returns `Err(Unported("reason"))` so the
//! route handler can fall back to Rails.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use canvas_db::files_store::{self as fdb, AttachmentRow, FolderRow, UsageRightsRow};
use canvas_policy::Policy;
use canvas_policy::files_facts::{AttachmentLock, FileContext, FilesScope};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, Value};

use crate::{Json, Need, Rows, Unported, View, opt, time};

/// What an `attachment_json` / `folder_json` batch needs loaded from Postgres.
#[derive(Clone, Debug, Default)]
pub struct AttachmentNeed {
    pub attachments: Vec<i64>,
    pub folders: Vec<i64>,
    /// Load `Rows` user display rows for `include[]=user`.
    pub include_users: bool,
    /// Load `canvadocs.document_id` for `include[]=canvadoc_document_id`.
    pub include_canvadoc_id: bool,
    /// When serializing folders, whether `files_count`/`folders_count` include
    /// hidden and locked items. `None` computes per-folder from `folder_can_view_hidden`.
    pub can_view_hidden: Option<bool>,
    /// Request timestamp (UTC) for folder counts and lock explanations.
    pub now: Option<NaiveDateTime>,
}

/// Preloaded rows for `attachment_json` and `folder_json`, loaded in a small
/// fixed number of queries regardless of list length.
#[derive(Default)]
pub struct AttachmentRows {
    pub attachments: HashMap<i64, AttachmentRow>,
    pub folders: HashMap<i64, FolderRow>,
    pub usage_rights: HashMap<i64, UsageRightsRow>,
    /// Attachment IDs with a row in `attachment_upload_statuses`.
    pub failed_uploads: HashSet<i64>,
    /// Attachment ID -> `canvadocs.document_id`.
    pub canvadoc_ids: HashMap<i64, String>,
    /// `Canvadocs.enabled?` (`None` if `AttachmentRows` was not loaded via `load`).
    pub canvadocs_enabled: Option<bool>,
    /// Folder IDs with `for_submissions? || for_student_annotation_documents?`.
    pub canvadoc_submission_folders: HashSet<i64>,
    /// Default shard ID for `user.global_id` in Canvadocs signed `preview_url`.
    pub default_shard_id: i64,
    /// Horizon course file durations, by attachment id.
    pub durations: HashMap<i64, fdb::FileDuration>,
    /// Folder ID -> `(files_count, folders_count)` for visible-only and all-active modes.
    pub folder_counts_visible: HashMap<i64, (i64, i64)>,
    pub folder_counts_all: HashMap<i64, (i64, i64)>,
    /// User/course rows for `include[]=user` (`View::user_display_json`).
    pub user_rows: Rows,
    /// Blueprint status per course ID (for `master_course_status`).
    pub blueprint_courses: HashMap<i64, fdb::BlueprintStatus>,
    /// `master_course_api_restriction_data` per attachment in a blueprint course
    /// (`None`: restrictions the port can't read).
    pub blueprint_data: HashMap<i64, Option<Map<String, Value>>>,
    /// `master_course_restricted_folder_ids`, when the folder list sets it.
    pub locked_folder_ids: Option<HashSet<i64>>,
}

fn uniq(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    ids.into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl AttachmentRows {
    pub async fn load(
        pool: &canvas_db::PgPool,
        need: &AttachmentNeed,
        domain_root: i64,
    ) -> Result<AttachmentRows, canvas_db::Error> {
        let mut out = AttachmentRows::default();
        let att_ids = uniq(need.attachments.iter().copied());
        let folder_ids = uniq(need.folders.iter().copied());

        let attachments = fdb::attachments_by_ids(pool, &att_ids).await?;
        let ur_ids = uniq(attachments.iter().filter_map(|a| a.usage_rights_id));
        let user_ids = uniq(attachments.iter().filter_map(|a| a.user_id));
        let course_ids = uniq(
            attachments
                .iter()
                .filter(|a| a.context_type.as_deref() == Some("Course"))
                .filter_map(|a| a.context_id),
        );

        out.usage_rights = fdb::usage_rights_by_ids(pool, &ur_ids).await?;
        out.failed_uploads = fdb::failed_upload_attachment_ids(pool, &att_ids).await?;
        out.durations = fdb::attachment_durations(pool, &att_ids).await?;
        if need.include_canvadoc_id {
            out.canvadoc_ids = fdb::canvadoc_document_ids(pool, &att_ids).await?;
        }
        if !att_ids.is_empty() {
            let cd_on = fdb::canvadocs_plugin_enabled(pool).await?;
            out.canvadocs_enabled = Some(cd_on);
            if cd_on {
                let att_folder_ids = uniq(attachments.iter().filter_map(|a| a.folder_id));
                out.canvadoc_submission_folders =
                    fdb::canvadoc_submission_folder_ids(pool, &att_folder_ids).await?;
                out.default_shard_id = canvas_db::default_shard_id(pool).await?;
            }
        }
        for cid in &course_ids {
            let status = fdb::course_blueprint_status(pool, *cid).await?;
            if status != fdb::BlueprintStatus::None {
                out.blueprint_courses.insert(*cid, status);
            }
        }
        out.blueprint_data = blueprint_data(pool, &attachments, &out.blueprint_courses).await?;
        for a in attachments {
            out.attachments.insert(a.id, a);
        }

        if !folder_ids.is_empty() {
            let now = need
                .now
                .unwrap_or_else(|| chrono::Utc::now().naive_utc());
            for f in fdb::folders_by_ids(pool, &folder_ids).await? {
                out.folders.insert(f.id, f);
            }
            match need.can_view_hidden {
                Some(true) => {
                    out.folder_counts_all = fdb::folder_counts(pool, &folder_ids, true, now).await?;
                }
                Some(false) => {
                    out.folder_counts_visible =
                        fdb::folder_counts(pool, &folder_ids, false, now).await?;
                }
                None => {
                    out.folder_counts_all = fdb::folder_counts(pool, &folder_ids, true, now).await?;
                    out.folder_counts_visible =
                        fdb::folder_counts(pool, &folder_ids, false, now).await?;
                }
            }
        }

        if need.include_users && !user_ids.is_empty() {
            let u_need = Need {
                users: user_ids,
                ..Need::default()
            };
            out.user_rows = Rows::load(pool, &u_need, domain_root).await?;
        }

        Ok(out)
    }

    /// Builds a [`FilesScope`] covering every attachment, folder, and user loaded here.
    pub fn policy_scope(&self, viewer: Option<i64>, domain_root: i64) -> FilesScope {
        let mut users: BTreeSet<i64> = self
            .attachments
            .values()
            .filter_map(|a| a.user_id)
            .collect();
        if let Some(v) = viewer {
            users.insert(v);
        }
        let mut accounts: BTreeSet<i64> = self
            .attachments
            .values()
            .filter_map(|a| a.root_account_id)
            .collect();
        accounts.insert(domain_root);
        let courses: BTreeSet<i64> = self
            .attachments
            .values()
            .filter(|a| a.context_type.as_deref() == Some("Course"))
            .filter_map(|a| a.context_id)
            .chain(
                self.folders
                    .values()
                    .filter(|f| f.context_type == "Course")
                    .map(|f| f.context_id),
            )
            .collect();
        let groups: BTreeSet<i64> = self
            .attachments
            .values()
            .filter(|a| a.context_type.as_deref() == Some("Group"))
            .filter_map(|a| a.context_id)
            .chain(
                self.folders
                    .values()
                    .filter(|f| f.context_type == "Group")
                    .map(|f| f.context_id),
            )
            .collect();
        FilesScope {
            users: users.into_iter().map(UserId).collect(),
            accounts: accounts.into_iter().map(AccountId).collect(),
            courses: courses.into_iter().map(CourseId).collect(),
            groups: groups.into_iter().collect(),
            folders: self.folders.keys().copied().collect(),
            attachments: self.attachments.keys().copied().collect(),
        }
    }
}

/// URL options passed into `attachment_json(..., url_options, options)`.
#[derive(Clone, Debug, Default)]
pub struct AttachmentUrlOpts<'a> {
    pub verifier: Option<&'a str>,
    pub location: Option<&'a str>,
}

/// Options passed into `attachment_json(..., url_options, options)`.
#[derive(Clone, Debug, Default)]
pub struct AttachmentOpts<'a> {
    pub includes: &'a [String],
    pub only: &'a [String],
    pub skip_permission_checks: bool,
    pub can_view_hidden_files: Option<bool>,
    pub omit_verifier_in_app: bool,
    pub in_app: bool,
    pub thumbnail_url_only: bool,
    pub view: Option<bool>,
    pub access_token: Option<&'a str>,
    pub instfs_id: Option<&'a str>,
    /// Context for `blueprint_course_status` when `can_view_hidden_files` is true.
    pub blueprint_course_id: Option<i64>,
    /// `Canvas::Security.encryption_key` for signing `preview_url` when Canvadocs is enabled.
    pub encryption_key: Option<&'a str>,
    /// `options[:enable_annotations]` passed into `attachment.canvadoc_url`.
    pub enable_annotations: Option<bool>,
    /// `options[:enrollment_type]` passed into `attachment.canvadoc_url`.
    pub enrollment_type: Option<&'a str>,
    /// `options[:anonymous_instructor_annotations]` passed into `attachment.canvadoc_url`.
    pub anonymous_instructor_annotations: Option<bool>,
    /// `options[:submission_id]` passed into `attachment.canvadoc_url`.
    pub submission_id: Option<i64>,
    /// `include[]=avatar` from a controller with `Api::V1::Avatar#avatar_json`:
    /// `api_request?`. `None` leaves that include unported.
    pub avatar_api_request: Option<bool>,
}

/// `Api::V1::Attachment#attachment_json(attachment, user, url_options, options)`.
#[allow(clippy::too_many_arguments)]
pub fn attachment_json(
    p: &Policy<'_>,
    arows: &AttachmentRows,
    viewer: Option<i64>,
    domain_root: i64,
    origin: &str,
    attachment_id: i64,
    url_opts: &AttachmentUrlOpts<'_>,
    opts: &AttachmentOpts<'_>,
) -> Json {
    let a = arows
        .attachments
        .get(&attachment_id)
        .unwrap_or_else(|| panic!("attachment {attachment_id} not loaded"));
    let pa = p
        .facts
        .files
        .attachments
        .get(&attachment_id)
        .unwrap_or_else(|| panic!("policy attachment {attachment_id} not loaded"));
    let me = viewer.map(UserId);
    let root_account_id = AccountId(a.root_account_id.unwrap_or(domain_root));

    // Bail to Rails on unported features before building JSON.
    if opts.includes.iter().any(|i| i == "avatar") && (opts.avatar_api_request.is_none() || opts.encryption_key.is_none()) {
        return Err(Unported("attachment avatar_json"));
    }
    let mut blueprint = None;
    if let Some(cid) = opts.blueprint_course_id {
        if arows.blueprint_courses.contains_key(&cid) {
            if a.context_type.as_deref() != Some("Course") || a.context_id != Some(cid) {
                return Err(Unported("attachment blueprint course restrictions"));
            }
            blueprint = Some(
                arows
                    .blueprint_data
                    .get(&a.id)
                    .cloned()
                    .flatten()
                    .ok_or(Unported("attachment blueprint course restrictions"))?,
            );
        }
    }

    let mut m = Map::new();
    // 1. attachment.slice("id", "folder_id", "display_name", "filename")
    m.insert("id".into(), a.id.into());
    m.insert("folder_id".into(), opt(a.folder_id));
    m.insert("display_name".into(), opt(a.display_name.clone()));
    m.insert("filename".into(), opt(a.filename.clone()));

    // 2. uuid
    let is_own_user_file =
        a.context_type.as_deref() == Some("User") && a.context_id.is_some() && a.context_id == viewer;
    if is_own_user_file || !p.feature_enabled(root_account_id, "deprecate_uuid_in_files_api") {
        m.insert("uuid".into(), opt(a.uuid.clone()));
    }

    // 3. upload_status
    let upload_status = if arows.failed_uploads.contains(&a.id) {
        "failed"
    } else {
        "success"
    };
    m.insert("upload_status".into(), upload_status.into());
    for (k, v) in blueprint.into_iter().flatten() {
        m.insert(k, v);
    }

    // 4. view
    if let Some(view) = opts.view {
        if view {
            m.insert("view".into(), Value::Bool(true));
        }
    }

    if opts.only.iter().any(|o| o == "names") {
        return Ok(m);
    }

    // 5. hidden / hidden_for_user / locked_for
    let is_hidden = p.attachment_hidden(pa);
    let hidden_for_user = if opts.skip_permission_checks || !is_hidden {
        false
    } else if let Some(v) = opts.can_view_hidden_files {
        // Matches `lib/api/v1/attachment.rb:86-87` verbatim.
        v
    } else {
        !p.can_view_hidden_files(pa.context, me)
    };

    let lock = if opts.skip_permission_checks {
        None
    } else {
        p.attachment_locked_for(pa, me, true)
    };
    if matches!(&lock, Some(AttachmentLock::ContextModule { complex: true, .. })) {
        return Err(Unported("attachment locked by module prerequisites"));
    }
    let downloadable = opts.skip_permission_checks || lock.is_none();

    // 6. url and thumbnail_url
    let file_assoc_flag = p.feature_enabled(root_account_id, "file_association_access");
    let disable_uuid_verifier =
        p.feature_enabled(root_account_id, "disable_adding_uuid_verifier_in_api");

    let (url, thumbnail_url): (Value, Value) = if downloadable {
        let loc = if file_assoc_flag {
            url_opts.location.filter(|s| !s.is_empty())
        } else {
            None
        };
        let mut thumb: Option<String> = if is_thumbnailable(a.content_type.as_deref()) {
            Some(build_thumbnail_url(
                origin,
                a.id,
                a.uuid.as_deref(),
                file_assoc_flag,
                loc,
            ))
        } else {
            None
        };
        let dl_url = if opts.thumbnail_url_only {
            thumb.clone()
        } else {
            let mut q: BTreeMap<&str, String> = BTreeMap::new();
            q.insert("download_frd", "1".into());
            // `file_download_url(attachment, url_options.merge(h))`: a given
            // verifier stays even when the flag keeps the uuid out
            if let Some(v) = url_opts.verifier.filter(|s| !s.is_empty()) {
                q.insert("verifier", v.to_string());
            } else if !disable_uuid_verifier {
                if !(opts.omit_verifier_in_app && opts.in_app) {
                    if let Some(u) = a.uuid.as_deref().filter(|s| !s.is_empty()) {
                        q.insert("verifier", u.to_string());
                    }
                }
            }
            if let Some(l) = loc {
                q.insert("location", l.to_string());
            }
            if let (Some(tok), Some(ifs)) = (
                opts.access_token.filter(|s| !s.is_empty()),
                opts.instfs_id.filter(|s| !s.is_empty()),
            ) {
                q.insert("access_token", tok.to_string());
                q.insert("instfs_id", ifs.to_string());
            }
            Some(format!("{origin}/files/{}/download?{}", a.id, encode_query(&q)))
        };
        if thumb.is_none()
            && a.content_type.as_deref() == Some("image/svg+xml")
            && a.size.unwrap_or(i64::MAX) < 16_384
        {
            thumb = dl_url.clone();
        }
        (opt(dl_url), opt(thumb))
    } else {
        (Value::String(String::new()), Value::String(String::new()))
    };

    m.insert("content-type".into(), opt(a.content_type.clone()));
    m.insert("url".into(), url);
    m.insert("size".into(), opt(a.size));
    m.insert("created_at".into(), time(a.created_at));
    m.insert("updated_at".into(), time(a.updated_at));
    m.insert("unlock_at".into(), time(a.unlock_at));
    m.insert("locked".into(), Value::Bool(a.locked.unwrap_or(false)));
    m.insert(
        "hidden".into(),
        Value::Bool(if opts.skip_permission_checks {
            false
        } else {
            is_hidden
        }),
    );
    m.insert("lock_at".into(), time(a.lock_at));
    m.insert("hidden_for_user".into(), Value::Bool(hidden_for_user));
    m.insert("thumbnail_url".into(), thumbnail_url);
    m.insert("modified_at".into(), time(a.modified_at.or(a.updated_at)));
    m.insert("mime_class".into(), mime_class(a.content_type.as_deref()).into());
    m.insert("media_entry_id".into(), opt(a.media_entry_id.clone()));
    m.insert("category".into(), a.category.clone().into());

    // 7. locked_for_user / lock_info / lock_explanation
    if opts.skip_permission_checks {
        m.insert("locked_for_user".into(), Value::Bool(false));
    } else if let Some(l) = lock {
        m.insert("locked_for_user".into(), Value::Bool(true));
        let (info, explanation) = render_lock_info(a.id, &l, p.now(), origin);
        m.insert("lock_info".into(), info);
        m.insert("lock_explanation".into(), explanation.into());
    } else {
        m.insert("locked_for_user".into(), Value::Bool(false));
    }

    // 8. visibility_level (only when context supports visibility, i.e., Course)
    if pa.supports_visibility() {
        m.insert("visibility_level".into(), a.visibility_level.clone().into());
    }

    if let Some(d) = arows.durations.get(&a.id)
        && p.feature_enabled(AccountId(d.account_id), "horizon_course_setting")
    {
        m.insert("estimated_duration".into(), serde_json::json!({
            "id": d.id, "duration": d.seconds,
            "created_at": time(Some(d.created_at)), "updated_at": time(Some(d.updated_at)),
        }));
    }

    // 9. Optional includes in Ruby's exact order
    if opts.includes.iter().any(|i| i == "user") {
        let user_val = match a.user_id {
            Some(uid) if arows.user_rows.users.contains_key(&uid) => {
                let v = View {
                    p,
                    rows: &arows.user_rows,
                    viewer,
                    domain_root,
                    origin,
                };
                let ctx_course = if a.context_type.as_deref() == Some("Course") {
                    a.context_id
                } else {
                    None
                };
                let mut umap = v.user_display_json(uid, ctx_course, &[])?;
                // `user_display_json` only formats course/profile `html_url`; for Group and
                // Account contexts Ruby uses `group_user_url` / `account_user_url`.
                match (a.context_type.as_deref(), a.context_id) {
                    (Some("Group"), Some(gid)) => {
                        umap.insert(
                            "html_url".into(),
                            format!("{origin}/groups/{gid}/users/{uid}").into(),
                        );
                    }
                    (Some("Account"), Some(aid)) => {
                        umap.insert(
                            "html_url".into(),
                            format!("{origin}/accounts/{aid}/users/{uid}").into(),
                        );
                    }
                    _ => {}
                }
                Value::Object(umap)
            }
            _ => Value::Object(Map::new()),
        };
        m.insert("user".into(), user_val);
    }

    if opts.includes.iter().any(|i| i == "preview_url") {
        let url = canvadoc_preview_url(p, arows, a, viewer, domain_root, opts)?;
        m.insert("preview_url".into(), opt(url));
    }

    if opts.includes.iter().any(|i| i == "canvadoc_document_id") {
        m.insert(
            "canvadoc_document_id".into(),
            opt(arows.canvadoc_ids.get(&a.id).cloned()),
        );
    }

    if opts.includes.iter().any(|i| i == "enhanced_preview_url") {
        let preview_url = build_enhanced_preview_url(
            a,
            downloadable,
            url_opts,
            opts,
        )?;
        m.insert("preview_url".into(), preview_url.into());
    }

    if opts.includes.iter().any(|i| i == "usage_rights") {
        let ur_val = a
            .usage_rights_id
            .and_then(|id| arows.usage_rights.get(&id))
            .map(usage_rights_json)
            .map(Value::Object)
            .unwrap_or(Value::Null);
        m.insert("usage_rights".into(), ur_val);
    }

    if opts.includes.iter().any(|i| i == "context_asset_string") {
        let s = match (a.context_type.as_deref(), a.context_id) {
            (Some(ct), Some(cid)) => Some(asset_string(ct, cid)),
            _ => None,
        };
        m.insert("context_asset_string".into(), opt(s));
    }

    if let (true, Some(api_request), Some(key)) =
        (opts.includes.iter().any(|i| i == "avatar"), opts.avatar_api_request, opts.encryption_key)
    {
        // `avatar_json(user, attachment, type: "attachment")`
        let mut av = attachment_json(
            p,
            arows,
            viewer,
            domain_root,
            origin,
            attachment_id,
            &AttachmentUrlOpts::default(),
            &AttachmentOpts { thumbnail_url_only: true, in_app: opts.in_app, ..AttachmentOpts::default() },
        )?;
        av.insert("type".into(), "attachment".into());
        if !api_request {
            av.insert("pending".into(), Value::Null);
        }
        // `construct_token(user, ...)`: `user.id` on nil raises
        let Some(uid) = viewer else {
            return Err(Unported("attachment avatar_json without a user"));
        };
        let url = match av.get("url") {
            Some(Value::String(u)) => u.clone(),
            _ => String::new(),
        };
        av.insert("token".into(), crate::avatar::construct_token(uid, "attachment", &url, key).into());
        m.insert("avatar".into(), Value::Object(av));
    }

    if opts.includes.iter().any(|i| i == "instfs_uuid") {
        m.insert("instfs_uuid".into(), opt(a.instfs_uuid.clone()));
    }

    Ok(m)
}

/// `Api::V1::UsageRights#usage_rights_json`
pub fn usage_rights_json(ur: &UsageRightsRow) -> Map<String, Value> {
    let mut m = Map::new();
    // Exact `only: %w[legal_copyright use_justification license]` order, then methods: license_name.
    m.insert("legal_copyright".into(), opt(ur.legal_copyright.clone()));
    m.insert("use_justification".into(), ur.use_justification.clone().into());
    m.insert("license".into(), ur.license.clone().into());
    m.insert("license_name".into(), license_name(&ur.license).into());
    m
}

/// `ContentLicenses::LICENSES` (`lib/content_licenses.rb`).
pub const CONTENT_LICENSES: &[(&str, &str, &str)] = &[
    ("private", "Private (Copyrighted)", "http://en.wikipedia.org/wiki/Copyright"),
    ("public_domain", "Public Domain", "http://en.wikipedia.org/wiki/Public_domain"),
    ("cc_by", "CC Attribution", "http://creativecommons.org/licenses/by/4.0"),
    ("cc_by_sa", "CC Attribution Share Alike", "http://creativecommons.org/licenses/by-sa/4.0"),
    ("cc_by_nc", "CC Attribution Non-Commercial", "http://creativecommons.org/licenses/by-nc/4.0"),
    ("cc_by_nc_sa", "CC Attribution Non-Commercial Share Alike", "http://creativecommons.org/licenses/by-nc-sa/4.0"),
    ("cc_by_nd", "CC Attribution No Derivatives", "http://creativecommons.org/licenses/by-nd/4.0"),
    ("cc_by_nc_nd", "CC Attribution Non-Commercial No Derivatives", "http://creativecommons.org/licenses/by-nc-nd/4.0/"),
];

pub fn license_name(license: &str) -> &'static str {
    CONTENT_LICENSES
        .iter()
        .find(|(id, _, _)| *id == license)
        .map_or("Private (Copyrighted)", |(_, name, _)| *name)
}

/// `MasterCourses::Restrictor` data (`setup_master_course_restrictions` +
/// `master_course_api_restriction_data`) for attachments in blueprint courses.
async fn blueprint_data(
    pool: &canvas_db::PgPool,
    attachments: &[fdb::AttachmentRow],
    courses: &HashMap<i64, fdb::BlueprintStatus>,
) -> Result<HashMap<i64, Option<Map<String, Value>>>, canvas_db::Error> {
    let mut out = HashMap::new();
    for (&cid, status) in courses {
        let atts: Vec<&fdb::AttachmentRow> = attachments
            .iter()
            .filter(|a| a.context_type.as_deref() == Some("Course") && a.context_id == Some(cid))
            .collect();
        match status {
            fdb::BlueprintStatus::Master => {
                let Some(tid) = fdb::full_master_template_id(pool, cid).await? else {
                    atts.iter().for_each(|a| {
                        out.insert(a.id, Some(Map::new()));
                    });
                    continue;
                };
                // `template.migration_id_for(obj)` on the default shard
                let mid = |id: i64| format!("mastercourse_default_{tid}_{}", crate::avatar::md5_hex(format!("attachment_{id}").as_bytes()));
                let mids: Vec<String> = atts.iter().map(|a| mid(a.id)).collect();
                let tags = fdb::master_content_tag_restrictions(pool, Some(tid), &mids).await?;
                for a in &atts {
                    let rows: Vec<_> = tags.iter().filter(|(m, _)| *m == mid(a.id)).collect();
                    let restrictions = match rows.as_slice() {
                        [] => Some(Vec::new()),
                        [(_, r)] => parse_restrictions(r.as_deref()),
                        _ => None,
                    };
                    out.insert(a.id, restrictions.map(|r| {
                        let mut m = Map::new();
                        m.insert("is_master_course_master_content".into(), Value::Bool(true));
                        let restricted = r.iter().any(|(_, v)| *v);
                        m.insert("restricted_by_master_course".into(), Value::Bool(restricted));
                        if restricted {
                            m.insert("master_course_restrictions".into(), restrictions_json(&r));
                        }
                        m
                    }));
                }
            }
            fdb::BlueprintStatus::Child => {
                let child: Vec<&&fdb::AttachmentRow> = atts
                    .iter()
                    .filter(|a| a.migration_id.as_deref().is_some_and(|m| m.starts_with("mastercourse_")))
                    .collect();
                let mids: Vec<String> = child.iter().filter_map(|a| a.migration_id.clone()).collect();
                let tags = fdb::master_content_tag_restrictions(pool, None, &mids).await?;
                for a in &atts {
                    let Some(mid) = a.migration_id.as_deref().filter(|m| m.starts_with("mastercourse_")) else {
                        out.insert(a.id, Some(Map::new()));
                        continue;
                    };
                    let rows: Vec<_> = tags.iter().filter(|(m, _)| m == mid).collect();
                    let restrictions = match rows.as_slice() {
                        [] => Some(Vec::new()),
                        [(_, r)] => parse_restrictions(r.as_deref()),
                        _ => None,
                    };
                    out.insert(a.id, restrictions.map(|r| {
                        let mut m = Map::new();
                        m.insert("is_master_course_child_content".into(), Value::Bool(true));
                        // `editing_restricted?(:any)` over Attachment's restricted columns
                        let restricted = r.iter().any(|(k, v)| *v && matches!(k.as_str(), "all" | "content" | "settings" | "state"));
                        m.insert("restricted_by_master_course".into(), Value::Bool(restricted));
                        if restricted {
                            m.insert("master_course_restrictions".into(), restrictions_json(&r));
                        }
                        m
                    }));
                }
            }
            fdb::BlueprintStatus::None => {}
        }
    }
    Ok(out)
}

/// A serialized `restrictions` Hash of symbol keys to booleans
/// (`---\n:content: true\n`); `None` for any other YAML.
pub fn parse_restrictions(yaml: Option<&str>) -> Option<Vec<(String, bool)>> {
    let Some(y) = yaml.map(str::trim).filter(|y| !y.is_empty()) else {
        return Some(Vec::new());
    };
    if y == "--- {}" {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for line in y.lines() {
        let line = line.trim_end();
        if line == "---" {
            continue;
        }
        let (k, v) = line.strip_prefix(':')?.split_once(": ")?;
        if !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let v = match v {
            "true" => true,
            "false" => false,
            _ => return None,
        };
        out.push((k.to_string(), v));
    }
    Some(out)
}

fn restrictions_json(r: &[(String, bool)]) -> Value {
    Value::Object(r.iter().map(|(k, v)| (k.clone(), Value::Bool(*v))).collect())
}

/// `Api::V1::Folders#folder_json(folder, user, session, opts)`.
pub fn folder_json(
    p: &Policy<'_>,
    arows: &AttachmentRows,
    viewer: Option<i64>,
    origin: &str,
    folder_id: i64,
    can_view_hidden_override: Option<bool>,
) -> Map<String, Value> {
    let f = arows
        .folders
        .get(&folder_id)
        .unwrap_or_else(|| panic!("folder {folder_id} not loaded"));
    let pf = p
        .facts
        .files
        .folders
        .get(&folder_id)
        .unwrap_or_else(|| panic!("policy folder {folder_id} not loaded"));
    let me = viewer.map(UserId);

    let can_view_hidden =
        can_view_hidden_override.unwrap_or_else(|| p.grants(pf, me, "update"));

    let (files_count, folders_count) = if can_view_hidden {
        arows
            .folder_counts_all
            .get(&folder_id)
            .copied()
            .unwrap_or((0, 0))
    } else {
        arows
            .folder_counts_visible
            .get(&folder_id)
            .copied()
            .unwrap_or((0, 0))
    };

    // Exact `only: %w[id name full_name position parent_folder_id context_type context_id
    // unlock_at lock_at created_at updated_at]` order from `lib/api/v1/folders.rb:35`.
    let mut m = Map::new();
    m.insert("id".into(), f.id.into());
    m.insert("name".into(), opt(f.name.clone()));
    m.insert("full_name".into(), opt(f.full_name.clone()));
    m.insert("position".into(), opt(f.position));
    m.insert("parent_folder_id".into(), opt(f.parent_folder_id));
    m.insert("context_type".into(), f.context_type.clone().into());
    m.insert("context_id".into(), f.context_id.into());
    m.insert("unlock_at".into(), time(f.unlock_at));
    m.insert("lock_at".into(), time(f.lock_at));
    m.insert("created_at".into(), time(f.created_at));
    m.insert("updated_at".into(), time(f.updated_at));
    if arows.locked_folder_ids.as_ref().is_some_and(|ids| ids.contains(&f.id)) {
        m.insert("is_master_course_child_content".into(), Value::Bool(true));
        m.insert("restricted_by_master_course".into(), Value::Bool(true));
    }

    m.insert("locked".into(), Value::Bool(f.locked.unwrap_or(false)));
    if p.feature_enabled(p.site_admin(), "files_a11y_rewrite") {
        m.insert(
            "all_url".into(),
            format!("{origin}/api/v1/folders/{}/all", f.id).into(),
        );
    }
    m.insert(
        "folders_url".into(),
        format!("{origin}/api/v1/folders/{}/folders", f.id).into(),
    );
    m.insert(
        "files_url".into(),
        format!("{origin}/api/v1/folders/{}/files", f.id).into(),
    );
    m.insert("files_count".into(), files_count.into());
    m.insert("folders_count".into(), folders_count.into());
    let is_hidden = p.folder_hidden(pf);
    // `Folder#hidden?` returns `self.workflow_state == "hidden" || parent_folder&.hidden?`,
    // which evaluates to `true` when hidden and `nil` (`null`) otherwise.
    m.insert(
        "hidden".into(),
        if is_hidden { Value::Bool(true) } else { Value::Null },
    );
    m.insert(
        "locked_for_user".into(),
        Value::Bool(if can_view_hidden {
            false
        } else {
            pf.currently_locked(p.now())
        }),
    );
    m.insert(
        "hidden_for_user".into(),
        Value::Bool(if can_view_hidden { false } else { is_hidden }),
    );
    m.insert("for_submissions".into(), Value::Bool(pf.for_submissions()));
    m.insert(
        "can_upload".into(),
        Value::Bool(p.grants(pf, me, "manage_contents")),
    );
    m
}

/// `Attachment.mime_class(content_type)` (`app/models/attachment.rb:1346-1423`).
pub fn mime_class(content_type: Option<&str>) -> &'static str {
    let Some(raw) = content_type else {
        return "file";
    };
    let base = raw.split(';').next().unwrap_or("").trim();
    match base {
        "text/html" => "html",
        "text/x-csharp" | "text/xml" | "text/css" | "application/xml" => "code",
        "text" | "text/plain" => "text",
        "application/rtf"
        | "text/rtf"
        | "application/vnd.oasis.opendocument.text"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.apple.pages"
        | "application/x-docx"
        | "application/msword" => "doc",
        "application/pdf" => "pdf",
        "application/vnd.ms-powerpoint"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "applicatoin/vnd.apple.key" => "ppt",
        "application/vnd.ms-excel"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.apple.numbers"
        | "application/vnd.oasis.opendocument.spreadsheet" => "xls",
        "image/jpeg"
        | "image/pjpeg"
        | "image/png"
        | "image/gif"
        | "image/bmp"
        | "image/svg+xml"
        | "image/webp"
        | "image/vnd.microsoft.icon" => "image",
        "application/x-rar"
        | "application/x-rar-compressed"
        | "application/x-zip"
        | "application/x-zip-compressed"
        | "application/zip" => "zip",
        "audio/mpeg"
        | "audio/mp3"
        | "audio/basic"
        | "audio/mid"
        | "audio/3gpp"
        | "audio/x-aiff"
        | "audio/x-m4a"
        | "audio/x-mpegurl"
        | "audio/x-ms-wma"
        | "audio/x-pn-realaudio"
        | "audio/x-wav"
        | "audio/mp4"
        | "audio/wav"
        | "audio/webm"
        | "audio/*"
        | "audio"
        | "video/x-ms-wmv" => "audio",
        "video/mpeg"
        | "video/quicktime"
        | "video/x-la-asf"
        | "video/x-ms-asf"
        | "video/x-ms-wma"
        | "video/x-msvideo"
        | "video/x-sgi-movie"
        | "video/3gpp"
        | "video/mp4"
        | "video/webm"
        | "video/avi"
        | "video/*"
        | "video" => "video",
        "application/x-shockwave-flash" => "flash",
        _ => "file",
    }
}

/// `AttachmentFu.content_types.include?(content_type)` (`gems/attachment_fu/lib/attachment_fu.rb:28-59`).
pub fn is_thumbnailable(content_type: Option<&str>) -> bool {
    matches!(
        content_type,
        Some(
            "image/jpeg"
                | "image/pjpeg"
                | "image/jpg"
                | "image/gif"
                | "image/png"
                | "image/x-png"
                | "image/x-ms-bmp"
                | "image/bmp"
                | "image/x-bmp"
                | "image/webp"
                | "image/x-bitmap"
                | "image/x-xbitmap"
                | "image/x-win-bitmap"
                | "image/x-windows-bmp"
                | "image/ms-bmp"
                | "application/bmp"
                | "application/x-bmp"
                | "application/x-win-bitmap"
                | "application/preview"
                | "image/jp_"
                | "application/jpg"
                | "application/x-jpg"
                | "image/pipeg"
                | "image/vnd.swiftview-jpeg"
                | "application/png"
                | "application/x-png"
                | "image/gi_"
                | "image/x-citrix-pjpeg"
        )
    )
}

fn build_thumbnail_url(
    origin: &str,
    id: i64,
    uuid: Option<&str>,
    file_assoc_flag: bool,
    location: Option<&str>,
) -> String {
    let mut url = if file_assoc_flag {
        format!("{origin}/images/thumbnails/{id}")
    } else {
        format!("{origin}/images/thumbnails/{id}/{}", uuid.unwrap_or(""))
    };
    if let Some(loc) = location {
        let mut q = BTreeMap::new();
        q.insert("location", loc.to_string());
        url.push('?');
        url.push_str(&encode_query(&q));
    }
    url
}

fn build_enhanced_preview_url(
    a: &AttachmentRow,
    downloadable: bool,
    url_opts: &AttachmentUrlOpts<'_>,
    opts: &AttachmentOpts<'_>,
) -> Result<String, Unported> {
    let prefix = match (a.context_type.as_deref(), a.context_id) {
        (Some("Course"), Some(cid)) => format!("/courses/{cid}"),
        (Some("Group"), Some(gid)) => format!("/groups/{gid}"),
        (Some("User"), Some(uid)) => format!("/users/{uid}"),
        (Some("Account"), Some(aid)) => format!("/accounts/{aid}"),
        (Some("AssessmentQuestion"), Some(qid)) => format!("/assessment_questions/{qid}"),
        _ => return Err(Unported("enhanced_preview_url context")),
    };
    let mut q: BTreeMap<&str, String> = BTreeMap::new();
    q.insert("annotate", "0".into());
    if let Some(v) = url_opts.verifier.filter(|s| !s.is_empty()) {
        q.insert("verifier", v.to_string());
    } else if downloadable && !opts.omit_verifier_in_app && !opts.in_app {
        if let Some(u) = a.uuid.as_deref().filter(|s| !s.is_empty()) {
            q.insert("verifier", u.to_string());
        }
    }
    if let Some(loc) = url_opts.location.filter(|s| !s.is_empty()) {
        q.insert("location", loc.to_string());
    }
    if let (Some(tok), Some(ifs)) = (
        opts.access_token.filter(|s| !s.is_empty()),
        opts.instfs_id.filter(|s| !s.is_empty()),
    ) {
        q.insert("access_token", tok.to_string());
        q.insert("instfs_id", ifs.to_string());
    }
    Ok(format!(
        "{prefix}/files/{}/file_preview?{}",
        a.id,
        encode_query(&q)
    ))
}

fn render_lock_info(
    att_id: i64,
    lock: &AttachmentLock,
    now: NaiveDateTime,
    origin: &str,
) -> (Value, String) {
    let asset = format!("attachment_{att_id}");
    let mut info = Map::new();
    info.insert("asset_string".into(), asset.clone().into());
    match lock {
        AttachmentLock::ManuallyLocked => {
            info.insert("manually_locked".into(), Value::Bool(true));
            (
                Value::Object(info),
                "This file is currently locked.".into(),
            )
        }
        AttachmentLock::UnlockAt(t) => {
            info.insert("unlock_at".into(), time(Some(*t)));
            let dt = format_canvas_datetime(*t, now);
            (
                Value::Object(info),
                format!("This file is locked until {dt}."),
            )
        }
        AttachmentLock::LockAt(t) => {
            info.insert("lock_at".into(), time(Some(*t)));
            let dt = format_canvas_datetime(*t, now);
            (
                Value::Object(info),
                format!("This file was locked {dt}."),
            )
        }
        AttachmentLock::ContextModule {
            id,
            name,
            context_type,
            context_id,
            workflow_state,
            unlock_at,
            ..
        } => {
            let mut cm = Map::new();
            cm.insert("id".into(), (*id).into());
            cm.insert("name".into(), opt(name.clone()));
            cm.insert("context_type".into(), (*context_type).into());
            cm.insert("context_id".into(), (*context_id).into());
            cm.insert("workflow_state".into(), workflow_state.clone().into());
            cm.insert("unlock_at".into(), time(*unlock_at));
            info.insert("context_module".into(), Value::Object(cm));
            let future_unlock = unlock_at.filter(|t| *t > now);
            if let Some(t) = future_unlock {
                info.insert("unlock_at".into(), time(Some(t)));
                let dt = format_canvas_datetime(t, now);
                return (
                    Value::Object(info),
                    format!("This file is locked until {dt}."),
                );
            }
            let mod_name = html_escape(name.as_deref().unwrap_or(""));
            let mut explanation = if workflow_state == "unpublished" {
                "This file is part of an unpublished module and is not available yet.".to_string()
            } else {
                format!(
                    "This file is part of the module <b>{mod_name}</b> and hasn&#39;t been unlocked yet."
                )
            };
            if workflow_state != "unpublished" {
                explanation.push_str(&format!(
                    "<br><div class=\"spinner\"></div><a style='display: none;' class='module_prerequisites_fallback' href='{origin}/courses/{context_id}/modules#module_{id}'>Visit the course modules page for information on how to unlock this content.</a><a x-canvaslms-trusted-url=\"/courses/{context_id}/modules/{id}/prerequisites/{asset}\" style=\"display: none;\" id=\"module_prerequisites_lookup_link\">&nbsp;</a>"
                ));
            }
            (Value::Object(info), explanation)
        }
    }
}

/// `TextHelper#datetime_string(t, :event)` in English UTC.
fn format_canvas_datetime(t: NaiveDateTime, now: NaiveDateTime) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS[(t.month() - 1) as usize];
    let day = t.day();
    let date = if t.year() == now.year() {
        format!("{mon} {day}")
    } else {
        format!("{mon} {day}, {}", t.year())
    };
    let (is_pm, hour12) = t.hour12();
    let ampm = if is_pm { "pm" } else { "am" };
    let time_s = if t.minute() == 0 {
        format!("{hour12}{ampm}")
    } else {
        format!("{hour12}:{:02}{ampm}", t.minute())
    };
    format!("{date} at {time_s}")
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `AssetString`: `"Course"` + `42` -> `"course_42"`.
pub fn asset_string(context_type: &str, context_id: i64) -> String {
    let prefix = match context_type {
        "Course" => "course",
        "Group" => "group",
        "User" => "user",
        "Account" => "account",
        "Assignment" => "assignment",
        "Submission" => "submission",
        other => return format!("{}_{context_id}", other.to_ascii_lowercase()),
    };
    format!("{prefix}_{context_id}")
}

fn encode_query(params: &BTreeMap<&str, String>) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn percent_encode(s: &str) -> String {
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

/// Helper for `FileContext` from raw `(context_type, context_id)`.
pub fn file_context(context_type: Option<&str>, context_id: Option<i64>) -> FileContext {
    FileContext::parse(context_type, context_id)
}

/// `Canvadoc::DEFAULT_MIME_TYPES`.
pub const CANVADOC_MIME_TYPES: &[&str] = &[
    "application/excel",
    "application/msword",
    "application/pdf",
    "application/postscript",
    "application/rtf",
    "application/mspowerpoint",
    "application/vnd.ms-excel",
    "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    "application/vnd.openxmlformats-officedocument.presentationml.template",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    "application/vnd.oasis.opendocument.graphics",
    "application/vnd.oasis.opendocument.formula",
    "application/vnd.oasis.opendocument.presentation",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.text",
    "application/vnd.sun.xml.writer",
    "application/vnd.sun.xml.impress",
    "application/vnd.sun.xml.calc",
    "text/rtf",
    "text/plain",
];

/// `Canvadoc::DEFAULT_SUBMISSION_MIME_TYPES`.
pub const CANVADOC_SUBMISSION_MIME_TYPES: &[&str] = &[
    "application/excel",
    "application/msword",
    "application/pdf",
    "application/postscript",
    "application/rtf",
    "application/mspowerpoint",
    "application/vnd.ms-excel",
    "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    "application/vnd.openxmlformats-officedocument.presentationml.template",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    "application/vnd.oasis.opendocument.graphics",
    "application/vnd.oasis.opendocument.formula",
    "application/vnd.oasis.opendocument.presentation",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.text",
    "application/vnd.sun.xml.writer",
    "application/vnd.sun.xml.impress",
    "application/vnd.sun.xml.calc",
    "image/bmp",
    "image/jpeg",
    "image/jpg",
    "image/png",
    "image/tif",
    "image/tiff",
    "text/rtf",
    "text/plain",
];

/// `Canvadoc::IWORK_MIME_TYPES` (enabled by `docviewer_enable_iwork_files`).
pub const CANVADOC_IWORK_MIME_TYPES: &[&str] = &[
    "application/vnd.apple.pages",
    "application/vnd.apple.keynote",
    "application/vnd.apple.numbers",
    "application/x-iwork-keynote-sffkey",
    "application/x-iwork-pages-sffpages",
    "application/x-iwork-numbers-sffnumbers",
];

/// `Attachment#canvadocable?` (assuming `Canvadocs.enabled?` is true).
pub fn is_canvadocable(
    content_type: Option<&str>,
    for_assignment_or_submissions: bool,
    iwork_enabled: bool,
) -> bool {
    let Some(ct) = content_type else {
        return false;
    };
    // `Attachment#content_type_with_text_match`
    let matched = if ct.starts_with("text/") && ct != "text/html" {
        "text/plain"
    } else {
        ct
    };
    let list = if for_assignment_or_submissions {
        CANVADOC_SUBMISSION_MIME_TYPES
    } else {
        CANVADOC_MIME_TYPES
    };
    list.contains(&matched) || (iwork_enabled && CANVADOC_IWORK_MIME_TYPES.contains(&matched))
}

/// `URI::DEFAULT_PARSER.escape` (RFC 2396 unreserved + reserved characters).
pub fn canvadoc_uri_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,[]".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// ActiveSupport `Hash#to_json` HTML-safe escaping for `<`, `>`, `&`, U+2028, U+2029.
fn as_json_escape(s: String) -> String {
    s.replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// `Attachment#canvadoc_url(user, opts, access_token:)` given `opts` entries in Ruby hash order.
pub fn canvadoc_session_url(
    mut entries: Map<String, Value>,
    user_global_id: Option<i64>,
    attachment_id: i64,
    encryption_key: &str,
    query_access_token: Option<&str>,
) -> String {
    entries.insert("user_id".into(), opt(user_global_id));
    entries.insert("attachment_id".into(), attachment_id.into());
    entries.insert("type".into(), Value::String("canvadoc".into()));
    let blob = as_json_escape(serde_json::to_string(&Value::Object(entries)).unwrap_or_default());
    let hmac = crate::avatar::hmac_sha1_hex(encryption_key.as_bytes(), blob.as_bytes());
    let mut url = format!(
        "/api/v1/canvadoc_session?blob={}&hmac={}",
        canvadoc_uri_escape(&blob),
        canvadoc_uri_escape(&hmac),
    );
    if let Some(tok) = query_access_token {
        url.push_str("&access_token=");
        url.push_str(&canvadoc_uri_escape(tok));
    }
    url
}

fn canvadoc_preview_url(
    p: &Policy<'_>,
    arows: &AttachmentRows,
    a: &AttachmentRow,
    viewer: Option<i64>,
    domain_root: i64,
    opts: &AttachmentOpts<'_>,
) -> Result<Option<String>, Unported> {
    let enabled = arows
        .canvadocs_enabled
        .ok_or(Unported("attachment preview_url (canvadoc)"))?;
    if !enabled {
        return Ok(None);
    }
    let for_sub = a
        .folder_id
        .is_some_and(|fid| arows.canvadoc_submission_folders.contains(&fid));
    let iwork = p.feature_enabled(AccountId(domain_root), "docviewer_enable_iwork_files");
    if !is_canvadocable(a.content_type.as_deref(), for_sub, iwork) {
        return Ok(None);
    }
    let key = opts
        .encryption_key
        .ok_or(Unported("attachment preview_url (canvadoc)"))?;
    let mut entries = Map::new();
    entries.insert("enable_annotations".into(), opt(opts.enable_annotations));
    entries.insert("enrollment_type".into(), opt(opts.enrollment_type));
    entries.insert(
        "anonymous_instructor_annotations".into(),
        opt(opts.anonymous_instructor_annotations),
    );
    entries.insert("submission_id".into(), opt(opts.submission_id));
    entries.insert("access_token".into(), opt(opts.access_token));
    entries.insert("instfs_id".into(), opt(opts.instfs_id));
    let user_gid = viewer.map(|v| arows.default_shard_id * 10_000_000_000_000 + v);
    Ok(Some(canvadoc_session_url(entries, user_gid, a.id, key, None)))
}

#[cfg(test)]
mod canvadoc_tests {
    use super::*;

    #[test]
    fn canvadocable_matches_ruby_rules() {
        assert!(is_canvadocable(Some("application/pdf"), false, false));
        assert!(is_canvadocable(Some("text/csv"), false, false));
        assert!(!is_canvadocable(Some("text/html"), false, false));
        assert!(!is_canvadocable(Some("image/png"), false, false));
        assert!(is_canvadocable(Some("image/png"), true, false));
        assert!(!is_canvadocable(Some("application/vnd.apple.pages"), false, false));
        assert!(is_canvadocable(Some("application/vnd.apple.pages"), false, true));
        assert!(!is_canvadocable(None, true, true));
    }

    #[test]
    fn canvadoc_session_url_formats_blob_and_hmac() {
        let mut entries = Map::new();
        entries.insert("enable_annotations".into(), Value::Null);
        entries.insert("enrollment_type".into(), Value::Null);
        entries.insert("anonymous_instructor_annotations".into(), Value::Null);
        entries.insert("submission_id".into(), Value::Null);
        entries.insert("access_token".into(), Value::Null);
        entries.insert("instfs_id".into(), Value::Null);
        let url = canvadoc_session_url(entries, Some(42), 99, "secret", None);
        let expected_blob = r#"{"enable_annotations":null,"enrollment_type":null,"anonymous_instructor_annotations":null,"submission_id":null,"access_token":null,"instfs_id":null,"user_id":42,"attachment_id":99,"type":"canvadoc"}"#;
        let expected_hmac = crate::avatar::hmac_sha1_hex(b"secret", expected_blob.as_bytes());
        assert_eq!(
            url,
            format!(
                "/api/v1/canvadoc_session?blob={}&hmac={}",
                canvadoc_uri_escape(expected_blob),
                expected_hmac
            )
        );
    }
}
