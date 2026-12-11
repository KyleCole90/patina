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
        return super::web_refuse_no_store(&call, wants_json, "folders#index unauthorized HTML");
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
        return super::web_refuse(&call, wants_json, "non-api route unauthenticated");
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
        return super::web_refuse(&call, wants_json, "folders#destroy unauthorized");
    }
    if folder.parent_folder_id.is_none() {
        return Err(Fallback("folders#destroy root folder"));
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
) -> Result<Response, Fallback> {
    let Some(me) = call.ctx.user_id() else {
        return super::web_refuse(&call, wants_json, "non-api route unauthenticated");
    };
    let cid = parse_numeric_id(&raw_cid)?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let fparams = match call.params.value("folder") {
        Some(crate::api::Param::Hash(h)) => h,
        _ => return Err(Fallback("folders#create missing folder param")),
    };
    let ptext = |k: &str| fparams.get(k).and_then(|v| v.text()).filter(|s| !s.is_empty());
    if ptext("source_folder_id").is_some() {
        return Err(Fallback("folders#create source_folder_id"));
    }
    let has_folder_id = ptext("folder_id").is_some();
    let has_parent_id = ptext("parent_folder_id").is_some();
    let has_parent_path = fparams.get("parent_folder_path").and_then(|v| v.text()).is_some();
    if (has_folder_id && (has_parent_path || has_parent_id)) || (has_parent_path && has_parent_id) {
        let mut res = call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            json!({ "message": "Can't set folder path and folder id" }),
        );
        apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }
    if has_folder_id || has_parent_path {
        return Err(Fallback("folders#create folder_id or parent_folder_path"));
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
    let found_parent = match ptext("parent_folder_id") {
        Some(pid_raw) => {
            let pid = parse_numeric_id(pid_raw)?;
            let Some(pf) = fdb::active_folder_in_context(pool, ctx_type, cid, pid).await? else {
                let mut res = call.enc.render(
                    axum::http::StatusCode::NOT_FOUND,
                    json!({ "errors": [{ "message": "The specified resource does not exist." }] }),
                );
                apply_cache_buster(&mut res, xhr);
                return Ok(res);
            };
            Some(pf)
        }
        None => None,
    };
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
        return super::web_refuse(&call, wants_json, "folders#create unauthorized");
    }
    let parent = match found_parent {
        Some(pf) => pf,
        None => fdb::get_or_create_unfiled_folder(pool, ctx_type, cid, root_account_id, now).await?,
    };
    let name = ptext("name").unwrap_or("unnamed folder");
    let dedup = fdb::deduplicate_folder_name(pool, parent.id, name, None).await?;
    let p_full = parent.full_name.as_deref().unwrap_or("");
    let full_name = if p_full.is_empty() { dedup.clone() } else { format!("{p_full}/{dedup}") };
    let pos = fdb::next_folder_position(pool, parent.id).await?;
    let locked_opt = ptext("locked").map(|v| matches!(v, "1" | "true" | "t"));
    let new_id = fdb::insert_web_folder(pool, &dedup, &full_name, ctx_type, cid, parent.id, "visible", locked_opt, None, None, pos, root_account_id, now).await?;
    canvas_db::fuc_tail3_rows::touch_context(pool, ctx_type, cid, now).await?;
    let created = fdb::folder_by_id(pool, new_id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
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

/// `folders#update` when `@folder.update` fails one validation: JSON gets
/// `@folder.errors` (400); HTML's `render :edit` has no template.
fn folder_invalid(call: &Call, wants_json: bool, xhr: bool, attr: &str, message: &str) -> Result<Response, Fallback> {
    if !wants_json {
        return Err(Fallback("folders#update validation error"));
    }
    let mut res = crate::routes::groups_collab::validation_errors(call, &[(attr, message.to_string())]);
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
) -> Result<Response, Fallback> {
    let Some(me) = call.ctx.user_id() else {
        return super::web_refuse(&call, wants_json, "non-api route unauthenticated");
    };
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
        return super::web_refuse(&call, wants_json, "folders#update unauthorized");
    }
    let fparams = match call.params.value("folder") {
        Some(crate::api::Param::Hash(h)) => h,
        _ => return Err(Fallback("folders#update missing folder param")),
    };
    let ptext = |k: &str| fparams.get(k).and_then(|v| v.text());
    let mut new_name = folder.name.clone().unwrap_or_default();
    if let Some(n) = ptext("name") {
        let trimmed = n.trim();
        let moving = ptext("parent_folder_id").is_some_and(|s| !s.is_empty());
        if trimmed.chars().count() > 255 || (moving && folder.parent_folder_id.is_none()) {
            return Err(Fallback("folders#update validation error"));
        }
        if folder.parent_folder_id.is_none() && trimmed != fdb::root_folder_name(&folder.context_type) {
            // `protect_root_folder_name`
            return folder_invalid(&call, wants_json, xhr, "name", "Root folder name cannot be changed");
        }
        new_name = if trimmed.is_empty() { "New Folder".into() } else { trimmed.replace('/', "_") };
    }
    let mut new_parent_id = folder.parent_folder_id;
    if let Some(pid_raw) = ptext("parent_folder_id").filter(|s| !s.is_empty()) {
        let pid = parse_numeric_id(pid_raw)?;
        let Some(pf) = fdb::active_folder_in_context(pool, ctx_type, cid, pid).await? else {
            return Err(in_context_nf(ctx_type, cid));
        };
        if fdb::would_recurse_folder(pool, folder.id, pf.id).await? {
            // `reject_recursive_folder_structures`
            return folder_invalid(&call, wants_json, xhr, "parent_folder_id", "A folder cannot be the parent of itself");
        }
        new_parent_id = Some(pf.id);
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
    fdb::update_web_folder(pool, folder.id, &final_name, &full_name, new_parent_id, &ws, locked, folder.lock_at, folder.unlock_at, folder.position, now).await?;
    if folder.full_name.as_deref() != Some(full_name.as_str()) {
        fdb::update_subfolder_full_names(pool, folder.id, &full_name, now).await?;
    }
    canvas_db::fuc_tail3_rows::touch_context(pool, ctx_type, cid, now).await?;
    let updated = fdb::folder_by_id(pool, folder.id).await?.unwrap_or(folder);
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
