//! Batch 2 Wave 16 route-coverage ports for non-API `folders` and `files`:
//! - `GET /{courses,groups,users,accounts}/:id/folders` (`folders#index`)
//! - `DELETE /{courses,groups,users,accounts}/:id/folders/:id` (`folders#destroy`)
//! - `GET /{courses,groups,users,accounts}/:id/images` (`files#images`)
//! - `POST /{courses,groups,users,accounts}/:id/files/reorder` (`files#reorder`)

use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{FilePerm, parse_numeric_id};
use crate::api::{Call, Fallback};

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

/// `process_folder_params`: `(params[:folder] || {}).permit(...)`. Only
/// a nested hash has `permit`; Rails raises before `require_context` and
/// `respond_to` (a context-free HTML 500 page).
fn folder_params(call: &Call) -> Result<&indexmap::IndexMap<String, crate::api::Param>, Fallback> {
    use crate::api::Param;
    let raise = |f: Fallback| {
        crate::after_write::note_no_context();
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt { before_format: true, ..Default::default() });
        f
    };
    match call.params.value("folder") {
        Some(Param::Hash(h)) => Ok(h),
        None | Some(Param::Null | Param::Bool(false)) => {
            Err(raise(Fallback::raised("NoMethodError", "undefined method 'permit' for an instance of Hash".into())))
        }
        Some(p) => Err(raise(Fallback::no_method_on("permit", p))),
    }
}

/// `@context` for an error page after `require_context`.
fn in_context(ctx_type: &'static str, cid: i64) -> crate::page::error_pages::ErrorAt {
    crate::page::error_pages::ErrorAt::new(ctx_type, cid, None)
}

/// `RecordNotFound` after `require_context`.
fn in_context_nf(ctx_type: &'static str, cid: i64) -> Fallback {
    Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(ctx_type, cid, None))
}

fn ts_opt(t: Option<chrono::NaiveDateTime>) -> Value {
    t.map(|dt| Value::String(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
        .unwrap_or(Value::Null)
}

fn folder_permissions_json(
    p: &canvas_policy::Policy<'_>,
    folder_id: i64,
    viewer: Option<UserId>,
) -> Value {
    let f = &p.facts.files.folders[&folder_id];
    let mut perms = Map::new();
    for right in [
        "read",
        "read_as_admin",
        "read_contents",
        "read_contents_for_export",
        "create",
        "manage_contents",
        "update",
        "delete",
    ] {
        perms.insert(right.into(), Value::Bool(p.grants(f, viewer, right)));
    }
    Value::Object(perms)
}

fn folder_as_json(f: &fdb::FolderRow, perms: Value) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(f.id));
    m.insert("name".into(), json!(f.name));
    m.insert("full_name".into(), json!(f.full_name));
    m.insert("context_id".into(), json!(f.context_id));
    m.insert("context_type".into(), json!(f.context_type));
    m.insert("parent_folder_id".into(), json!(f.parent_folder_id));
    m.insert("workflow_state".into(), json!(f.workflow_state));
    m.insert("created_at".into(), ts_opt(f.created_at));
    m.insert("updated_at".into(), ts_opt(f.updated_at));
    m.insert("deleted_at".into(), ts_opt(f.deleted_at));
    m.insert("locked".into(), json!(f.locked));
    m.insert("lock_at".into(), ts_opt(f.lock_at));
    m.insert("unlock_at".into(), ts_opt(f.unlock_at));
    m.insert("cloned_item_id".into(), json!(f.cloned_item_id));
    m.insert("position".into(), json!(f.position));
    m.insert("submission_context_code".into(), json!(f.submission_context_code));
    m.insert("unique_type".into(), json!(f.unique_type));
    m.insert("root_account_id".into(), json!(f.root_account_id));
    m.insert("permissions".into(), perms);
    json!({ "folder": m })
}

/// `GET /{courses,groups,users,accounts}/:id/folders` (`folders#index`).
pub(super) async fn web_folders_index(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    xhr: bool,
    wants_json: bool,
) -> Result<Response, Fallback> {
    let cid = parse_numeric_id(&raw_cid)?;
    let viewer = call.ctx.login.as_ref().and_then(|l| match l.source {
        crate::Source::Session => Some(l.user.id),
        _ => None,
    });
    let pool = call.ctx.app.db.default_pool();
    let root_account_id = match ctx_type {
        "Course" => fdb::find_course(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?.root_account_id,
        "Group" => fdb::find_group(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?.root_account_id,
        "User" => {
            fdb::find_user(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
            call.ctx.domain_root_account.id
        }
        _ => {
            let a = fdb::find_account(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
            match a.root_account_id {
                Some(r) if r % 10_000_000_000_000 != 0 => r,
                _ => a.id,
            }
        }
    };
    let mut scope = FilesScope::default();
    if let Some(uid) = viewer {
        scope.users.push(UserId(uid));
    }
    let fctx = match ctx_type {
        "Course" => { scope.courses.push(CourseId(cid)); super::FileContext::Course(CourseId(cid)) }
        "Group" => { scope.groups.push(cid); super::FileContext::Group(cid) }
        "User" => { scope.users.push(UserId(cid)); super::FileContext::User(UserId(cid)) }
        _ => { scope.accounts.push(AccountId(cid)); super::FileContext::Account(AccountId(cid)) }
    };
    let mut perm = FilePerm::load(&call, scope).await?;
    let can_read = perm
        .ask(|p| p.file_context_grants(fctx, viewer.map(UserId), "read_files"))
        .await?;
    if !can_read {
        return super::web_refuse_no_store(&call, wants_json, in_context(ctx_type, cid));
    }
    let now = call.ctx.clock.now_naive();
    let mut roots = fdb::root_folders_in_context(pool, ctx_type, cid).await?;
    if roots.is_empty() {
        roots.push(fdb::get_or_create_root_folder(pool, ctx_type, cid, root_account_id, now).await?);
    }
    let fids: Vec<i64> = roots.iter().map(|f| f.id).collect();
    let mut fperm = FilePerm::load(
        &call,
        FilesScope {
            folders: fids,
            ..FilesScope::default()
        },
    )
    .await?;
    let mut out = Vec::with_capacity(roots.len());
    for f in &roots {
        let fid = f.id;
        let perms = fperm
            .ask(|p| folder_permissions_json(p, fid, viewer.map(UserId)))
            .await?;
        out.push(folder_as_json(f, perms));
    }
    let mut res = call.json(Value::Array(out));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `DELETE /{courses,groups,users,accounts}/:id/folders/:id` (`folders#destroy`).
pub(super) async fn web_folder_destroy(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    raw_fid: String,
    wants_json: bool,
    xhr: bool,
) -> Result<Response, Fallback> {
    let Some(me) = call.ctx.user_id() else {
        return super::web_refuse(&call, wants_json, Default::default());
    };
    let cid = parse_numeric_id(&raw_cid)?;
    let fid = parse_numeric_id(&raw_fid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(folder) = fdb::folder_by_id(pool, fid).await? else {
        return Err(in_context_nf(ctx_type, cid));
    };
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            folders: vec![folder.id],
            ..FilesScope::default()
        },
    )
    .await?;
    if !perm
        .ask(|p| p.grants(&p.facts.files.folders[&folder.id], Some(UserId(me)), "delete"))
        .await?
    {
        return super::web_refuse(&call, wants_json, in_context(ctx_type, cid));
    }
    let now = call.ctx.clock.now_naive();
    fdb::soft_delete_folder_tree(pool, folder.id, now).await?;
    canvas_db::fuc_tail3_rows::touch_context(pool, ctx_type, cid, now).await?;
    let prefix = match ctx_type {
        "Course" => format!("/courses/{cid}"),
        "Group" => format!("/groups/{cid}"),
        "User" => format!("/users/{cid}"),
        "Account" => format!("/accounts/{cid}"),
        _ => return Err(crate::api::Fallback::AFTER_WRITE),
    };
    let mut res = if wants_json {
    let updated = fdb::folder_by_id(pool, folder.id).await?.unwrap_or(folder);
        let mut m = Map::new();
        m.insert("id".into(), json!(updated.id));
        m.insert("name".into(), json!(updated.name));
        m.insert("full_name".into(), json!(updated.full_name));
        m.insert("context_id".into(), json!(updated.context_id));
        m.insert("context_type".into(), json!(updated.context_type));
        m.insert("parent_folder_id".into(), json!(updated.parent_folder_id));
        m.insert("workflow_state".into(), json!(updated.workflow_state));
        m.insert("created_at".into(), ts_opt(updated.created_at));
        m.insert("updated_at".into(), ts_opt(updated.updated_at));
        m.insert("deleted_at".into(), ts_opt(updated.deleted_at));
        m.insert("locked".into(), json!(updated.locked));
        m.insert("lock_at".into(), ts_opt(updated.lock_at));
        m.insert("unlock_at".into(), ts_opt(updated.unlock_at));
        m.insert("cloned_item_id".into(), json!(updated.cloned_item_id));
        m.insert("position".into(), json!(updated.position));
        m.insert("submission_context_code".into(), json!(updated.submission_context_code));
        m.insert("unique_type".into(), json!(updated.unique_type));
        m.insert("root_account_id".into(), json!(updated.root_account_id));
        call.json(json!({ "folder": m }))
    } else {
        crate::redirect::found(&format!("{}{prefix}/files", call.origin))
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `POST /{courses,groups,users,accounts}/:id/folders` (`folders#create`).
pub(super) async fn web_folder_create(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    wants_json: bool,
    xhr: bool,
    activity: Option<crate::activity::ActivitySlot>,
) -> Result<Response, Fallback> {
    let Some(me) = call.ctx.user_id() else {
        return super::web_refuse(&call, wants_json, Default::default());
    };
    let fparams = folder_params(&call)?;
    // `folder_params[:folder_id]` takes `@context` from the folder and skips
    // `require_context`, so no `@context_enrollment` activity is recorded
    if fparams.get("folder_id").is_some_and(|v| !matches!(v, crate::api::Param::Null))
        && let Some(slot) = &activity
    {
        slot.clear();
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let ptext = |k: &str| fparams.get(k).and_then(|v| v.text()).filter(|s| !s.is_empty());
    // `folder_params[:x]` is truthy for any permitted scalar, even blank
    let given = |k: &str| fparams.get(k).and_then(|v| v.text());
    // `Folder.find(folder_params[:folder_id])` replaces `require_context`
    let from_folder = match given("folder_id") {
        Some(raw) => {
            let folder = match crate::api::find::find_id(raw)? {
                Some(id) => fdb::folder_by_id(pool, id).await?,
                None => None,
            };
            let Some(folder) = folder else {
                return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() }));
            };
            Some(folder)
        }
        None => None,
    };
    let (ctx_type, cid): (&'static str, i64) = match &from_folder {
        Some(f) => match f.context_type.as_str() {
            "Course" => ("Course", f.context_id),
            "Group" => ("Group", f.context_id),
            "User" => ("User", f.context_id),
            // `belongs_to :context, polymorphic: %i[user group account course]`
            _ => ("Account", f.context_id),
        },
        None => (ctx_type, parse_numeric_id(&raw_cid)?),
    };
    let has_folder_id = from_folder.is_some();
    let has_parent_id = given("parent_folder_id").is_some();
    let has_parent_path = given("parent_folder_path").is_some();
    if (has_folder_id && (has_parent_path || has_parent_id)) || (has_parent_path && has_parent_id) {
        let mut res = call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            json!({ "message": "Can't set folder path and folder id" }),
        );
        apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }
    let root_account_id = match ctx_type {
        "Course" => fdb::find_course(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?.root_account_id,
        "Group" => fdb::find_group(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?.root_account_id,
        "User" => {
            fdb::find_user(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
            call.ctx.domain_root_account.id
        }
        _ => {
            let a = fdb::find_account(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
            match a.root_account_id {
                Some(r) if r % 10_000_000_000_000 != 0 => r,
                _ => a.id,
            }
        }
    };
    // `@context.folders.active.find_by(id: parent_folder_id)` answers its
    // 404 before any `authorized_action`
    let found_parent = if let Some(f) = from_folder {
        Some(f)
    } else if let Some(pid_raw) = given("parent_folder_id") {
        // `find_by(id:)` casts like `where`: `"12abc"` is 12
        let pf = match crate::api::find::where_id(pid_raw) {
            Some(pid) => fdb::active_folder_in_context(pool, ctx_type, cid, pid).await?,
            None => None,
        };
        let Some(pf) = pf else {
            let mut res = call.enc.render(
                axum::http::StatusCode::NOT_FOUND,
                json!({ "errors": [{ "message": "The specified resource does not exist." }] }),
            );
            apply_cache_buster(&mut res, xhr);
            return Ok(res);
        };
        Some(pf)
    } else if let Some(path) = given("parent_folder_path") {
        // `Folder.assert_path` after `authorized_action(root, :create)`
        let root = fdb::get_or_create_root_folder(pool, ctx_type, cid, root_account_id, now).await?;
        let mut rperm = FilePerm::load(&call, FilesScope { folders: vec![root.id], ..FilesScope::default() }).await?;
        if !rperm.ask(|p| p.grants(&p.facts.files.folders[&root.id], Some(UserId(me)), "create")).await? {
            return super::web_refuse(&call, wants_json, in_context(ctx_type, cid));
        }
        Some(fdb::assert_folder_path(pool, ctx_type, cid, root_account_id, path, now).await?)
    } else {
        None
    };
    // `return if parent_folder && !authorized_action(parent_folder, :manage_contents)`
    if let Some(pf) = &found_parent {
        let mut pperm = FilePerm::load(&call, FilesScope { folders: vec![pf.id], ..FilesScope::default() }).await?;
        if !pperm.ask(|p| p.grants(&p.facts.files.folders[&pf.id], Some(UserId(me)), "manage_contents")).await? {
            return super::web_refuse(&call, wants_json, in_context(ctx_type, cid));
        }
    }
    let mut scope = FilesScope::default();
    scope.users.push(UserId(me));
    let fctx = match ctx_type {
        "Course" => { scope.courses.push(CourseId(cid)); super::FileContext::Course(CourseId(cid)) }
        "Group" => { scope.groups.push(cid); super::FileContext::Group(cid) }
        "User" => { scope.users.push(UserId(cid)); super::FileContext::User(UserId(cid)) }
        _ => { scope.accounts.push(AccountId(cid)); super::FileContext::Account(AccountId(cid)) }
    };
    let mut perm = FilePerm::load(&call, scope).await?;
    if !perm.ask(|p| p.file_context_grants(fctx, Some(UserId(me)), "manage_files_add")).await? {
        return super::web_refuse(&call, wants_json, in_context(ctx_type, cid));
    }
    let parent = match found_parent.filter(|pf| pf.context_type == ctx_type && pf.context_id == cid) {
        Some(pf) => pf,
        None => fdb::get_or_create_unfiled_folder(pool, ctx_type, cid, root_account_id, now).await?,
    };
    let created = if let Some(folder) = super::clone_source_folder(&call, ptext("source_folder_id"), &parent).await? {
        folder
    } else {
        let name = ptext("name").unwrap_or("unnamed folder");
        let dedup = fdb::deduplicate_folder_name(pool, parent.id, name, None).await?;
        let p_full = parent.full_name.as_deref().unwrap_or("");
        let full_name = if p_full.is_empty() { dedup.clone() } else { format!("{p_full}/{dedup}") };
        let pos = fdb::next_folder_position(pool, parent.id).await?;
        let locked_opt = ptext("locked").map(|v| matches!(v, "1" | "true" | "t"));
        let new_id = fdb::insert_web_folder(pool, &dedup, &full_name, ctx_type, cid, parent.id, "visible", locked_opt, None, None, pos, fdb::folder_root_account_id(ctx_type, root_account_id), now).await?;
        canvas_db::fuc_tail3_rows::touch_context(pool, ctx_type, cid, now).await?;
        fdb::folder_by_id(pool, new_id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?
    };
    let mut fperm = FilePerm::load(&call, FilesScope { folders: vec![created.id], ..FilesScope::default() }).await.map_err(Fallback::after_write)?;
    let perms = fperm.ask(|p| folder_permissions_json(p, created.id, Some(UserId(me)))).await?;
    let prefix = match ctx_type {
        "Course" => format!("/courses/{cid}"),
        "Group" => format!("/groups/{cid}"),
        "User" => format!("/users/{cid}"),
        "Account" => format!("/accounts/{cid}"),
        _ => return Err(crate::api::Fallback::AFTER_WRITE),
    };
    let mut res = if wants_json {
        call.json(folder_as_json(&created, perms))
    } else {
        crate::redirect::found(&format!("{}{prefix}/files", call.origin))
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `folders#update` when `@folder.update` fails validation: JSON gets
/// `@folder.errors` (400); HTML's `render :edit` has no template.
async fn folder_invalid(call: Call, parts: &axum::http::request::Parts, wants_json: bool, xhr: bool, at: crate::page::error_pages::ErrorAt, errors: &[(&str, &str, String)]) -> Result<Response, Fallback> {
    if !wants_json {
        let mut req = crate::page::Req::from_parts(call.ctx, parts);
        return crate::page::error_pages::render_missing_template_at(&mut req, &parts.headers, at).await;
    }
    let entries: Vec<_> = errors.iter().map(|(a, m, t)| (*a, *m, t.as_str())).collect();
    let mut res = call.error(crate::api::ApiError::Json(axum::http::StatusCode::BAD_REQUEST, crate::api::error::record_errors(&entries)));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `PUT/PATCH /{courses,groups,users,accounts}/:id/folders/:id` (`folders#update`).
pub(super) async fn web_folder_update(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    raw_fid: String,
    wants_json: bool,
    xhr: bool,
    parts: axum::http::request::Parts,
) -> Result<Response, Fallback> {
    let Some(me) = call.ctx.user_id() else {
        return super::web_refuse(&call, wants_json, Default::default());
    };
    let fparams = folder_params(&call)?;
    let cid = parse_numeric_id(&raw_cid)?;
    let fid = parse_numeric_id(&raw_fid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(folder) = fdb::folder_by_id(pool, fid)
        .await?
        .filter(|f| f.context_type == ctx_type && f.context_id == cid)
    else {
        return Err(in_context_nf(ctx_type, cid));
    };
    let mut perm = FilePerm::load(&call, FilesScope { folders: vec![folder.id], ..FilesScope::default() }).await?;
    if !perm.ask(|p| p.grants(&p.facts.files.folders[&folder.id], Some(UserId(me)), "update")).await? {
        return super::web_refuse(&call, wants_json, in_context(ctx_type, cid));
    }
    let ptext = |k: &str| fparams.get(k).and_then(|v| v.text());
    // `if (parent_folder_id = folder_params.delete(:parent_folder_id))`: any
    // given value, even blank, is looked up after the restricted-access check
    let mut new_parent_id = folder.parent_folder_id;
    if let Some(pid_param) = fparams.get("parent_folder_id").filter(|v| !matches!(v, crate::api::Param::Null)) {
        let root = match ctx_type {
            "Course" => fdb::find_course(pool, cid).await?.map(|c| c.root_account_id),
            "Group" => fdb::find_group(pool, cid).await?.map(|g| g.root_account_id),
            _ => None,
        };
        if let Some(res) = crate::routes::calendar::check_restricted_file_access(&call, root).await? {
            return Ok(res);
        }
        let pid = match pid_param.text().map(crate::api::find::find_id) {
            Some(Ok(Some(id))) => id,
            _ => return Err(in_context_nf(ctx_type, cid)),
        };
        let Some(pf) = fdb::active_folder_in_context(pool, ctx_type, cid, pid).await? else {
            return Err(in_context_nf(ctx_type, cid));
        };
        let mut pperm = FilePerm::load(&call, FilesScope { folders: vec![pf.id], ..FilesScope::default() }).await?;
        if !pperm.ask(|p| p.grants(&p.facts.files.folders[&pf.id], Some(UserId(me)), "manage_contents")).await? {
            return super::web_refuse(&call, wants_json, in_context(ctx_type, cid));
        }
        new_parent_id = Some(pf.id);
    }
    // `validates :name, length: { maximum: 255 }`, `protect_root_folder_name`
    // and `reject_recursive_folder_structures`, on the assigned name
    let mut errors: Vec<(&str, &str, String)> = Vec::new();
    let mut new_name = folder.name.clone().unwrap_or_default();
    if let Some(n) = ptext("name") {
        if n.chars().count() > 255 {
            errors.push(("name", "is too long (maximum is 255 characters)", "too_long".into()));
        }
        let changed = folder.name.as_deref() != Some(n);
        if changed && new_parent_id.is_none() && n != fdb::root_folder_name(&folder.context_type) {
            errors.push(("name", "Root folder name cannot be changed", "Root folder name cannot be changed".into()));
        }
        let trimmed = n.trim();
        new_name = if trimmed.is_empty() { "New Folder".into() } else { trimmed.replace('/', "_") };
    }
    if new_parent_id != folder.parent_folder_id
        && let Some(pid) = new_parent_id
        && fdb::would_recurse_folder(pool, folder.id, pid).await?
    {
        errors.push(("parent_folder_id", "A folder cannot be the parent of itself", "A folder cannot be the parent of itself".into()));
    }
    if !errors.is_empty() {
        return folder_invalid(call, &parts, wants_json, xhr, crate::page::error_pages::ErrorAt::new(ctx_type, cid, None), &errors).await;
    }
    let mut locked = folder.locked;
    let mut ws = folder.workflow_state.clone();
    if ptext("just_hide") == Some("1") {
        locked = Some(false);
        ws = "hidden".into();
    } else {
        if let Some(v) = ptext("locked") {
            locked = Some(matches!(v, "1" | "true" | "t"));
        }
        if let Some(v) = ptext("hidden") {
            ws = if matches!(v, "1" | "true" | "t") { "hidden".into() } else { "visible".into() };
        }
    }
    let (final_name, full_name) = if let Some(pid) = new_parent_id {
        let dedup = fdb::deduplicate_folder_name(pool, pid, &new_name, Some(folder.id)).await?;
        let p_full = fdb::folder_by_id(pool, pid).await?.and_then(|f| f.full_name).unwrap_or_default();
        (dedup.clone(), format!("{p_full}/{dedup}"))
    } else {
        (new_name.clone(), new_name)
    };
    let now = call.ctx.clock.now_naive();
    // ActiveRecord skips the UPDATE (and `updated_at`) when nothing changed
    let dirty = folder.name.as_deref() != Some(final_name.as_str())
        || folder.full_name.as_deref() != Some(full_name.as_str())
        || folder.parent_folder_id != new_parent_id
        || folder.workflow_state != ws
        || folder.locked != locked;
    if dirty {
        fdb::update_web_folder(pool, folder.id, &final_name, &full_name, new_parent_id, &ws, locked, folder.lock_at, folder.unlock_at, folder.position, now).await?;
    }
    if folder.full_name.as_deref() != Some(full_name.as_str()) {
        fdb::update_subfolder_full_names(pool, folder.id, &full_name, now).await?;
    }
    canvas_db::fuc_tail3_rows::touch_context(pool, ctx_type, cid, now).await?;
    let mut updated = fdb::folder_by_id(pool, folder.id).await?.unwrap_or(folder);
    // `@folder.parent_folder = Folder.root_folders(@context).first; @folder.save`
    // for a folder left without a parent. For the root folder itself,
    // `infer_full_name` saves the parent back as nil, but the JSON shows
    // the root as its own parent.
    if updated.parent_folder_id.is_none() {
        let root_account = updated.root_account_id.unwrap_or(call.ctx.domain_root_account.id);
        let root = fdb::get_or_create_root_folder(pool, ctx_type, cid, root_account, now).await?;
        if root.id != updated.id {
            fdb::set_folder_parent(pool, updated.id, root.id, now).await?;
        }
        updated = fdb::folder_by_id(pool, updated.id).await?.unwrap_or(updated);
        updated.parent_folder_id = Some(root.id);
    }
    let mut fperm = FilePerm::load(&call, FilesScope { folders: vec![updated.id], ..FilesScope::default() }).await.map_err(Fallback::after_write)?;
    let perms = fperm.ask(|p| folder_permissions_json(p, updated.id, Some(UserId(me)))).await?;
    let prefix = match ctx_type {
        "Course" => format!("/courses/{cid}"),
        "Group" => format!("/groups/{cid}"),
        "User" => format!("/users/{cid}"),
        "Account" => format!("/accounts/{cid}"),
        _ => return Err(crate::api::Fallback::AFTER_WRITE),
    };
    let mut res = if wants_json {
        let mut body = folder_as_json(&updated, perms);
        let cur_locked = updated.locked.unwrap_or(false)
            || updated.lock_at.is_some_and(|d| now >= d)
            || updated.unlock_at.is_some_and(|d| now < d);
        if let Some(obj) = body.get_mut("folder").and_then(Value::as_object_mut) {
            obj.insert("currently_locked".into(), json!(cur_locked));
        }
        call.json(body)
    } else {
        crate::redirect::found(&format!("{}{prefix}/files", call.origin))
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}
