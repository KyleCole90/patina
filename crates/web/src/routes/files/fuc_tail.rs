//! Wave 16 fuc-tail ports for `files`:
//! - `POST /{courses,groups,users,accounts}/:id/files/reorder` (`files#reorder`)

use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::files_reorder_rows as rdb;
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};

use super::{FileContext, FilePerm, parse_numeric_id};
use crate::api::{Call, Fallback};

const ATTACHMENT_RIGHTS: [&str; 10] = [
    "read", "update", "delete", "create", "download", "read_as_admin",
    "attach_to_submission_comment", "manage_assign_to", "add_captions", "delete_captions",
];

/// `files#reorder`: `update_order` on the folder's sub folders and files,
/// then `@folder.subcontent` as JSON. A folder with sub folders makes Rails
/// fail on `Folder#readable_size` after it writes, so it goes to Rails first.
pub(super) async fn reorder(call: Call, ctx_type: &'static str, raw_cid: String, wants_json: bool, xhr: bool) -> Result<Response, Fallback> {
    if !wants_json {
        return Err(Fallback("files#reorder HTML"));
    }
    let Some(login) = &call.ctx.login else {
        return super::web_refuse(&call, true, "files#reorder unauthenticated");
    };
    if !matches!(login.source, crate::Source::Session) {
        return Err(Fallback("files#reorder bearer token"));
    }
    let me = login.user.id;
    let cid = parse_numeric_id(&raw_cid)?;
    let pool = call.ctx.app.db.default_pool();
    let exists = match ctx_type {
        "Course" => fdb::find_course(pool, cid).await?.is_some(),
        "Group" => fdb::find_group(pool, cid).await?.is_some(),
        "User" => fdb::find_user(pool, cid).await?.is_some(),
        "Account" => fdb::find_account(pool, cid).await?.is_some(),
        _ => false,
    };
    if !exists {
        return Err(Fallback("files#reorder context not found"));
    }
    let folder_id = parse_numeric_id(call.params.get("folder_id").unwrap_or(""))?;
    let Some(folder) = fdb::active_folder_in_context(pool, ctx_type, cid, folder_id).await? else {
        return Err(Fallback("files#reorder folder not found"));
    };
    let mut scope = FilesScope { users: vec![UserId(me)], ..FilesScope::default() };
    let fctx = match ctx_type {
        "Course" => { scope.courses.push(CourseId(cid)); FileContext::Course(CourseId(cid)) }
        "Group" => { scope.groups.push(cid); FileContext::Group(cid) }
        "User" => { scope.users.push(UserId(cid)); FileContext::User(UserId(cid)) }
        _ => { scope.accounts.push(AccountId(cid)); FileContext::Account(AccountId(cid)) }
    };
    let mut perm = FilePerm::load(&call, scope).await?;
    if !perm.ask(|p| p.file_context_grants(fctx, Some(UserId(me)), "manage_files_edit")).await? {
        return super::web_refuse(&call, true, "files#reorder unauthorized");
    }
    if rdb::has_active_sub_folders(pool, folder.id).await? {
        return Err(Fallback("files#reorder folder with sub folders"));
    }
    if rdb::has_file_attachments(pool, folder.id).await? {
        let order: Vec<String> = call.params.get("order").unwrap_or("").split(',').map(str::to_string).collect();
        rdb::attachments_update_order(pool, folder.id, &order).await?;
    }

    let ids = rdb::active_file_attachment_ids(pool, folder.id).await?;
    let now = call.ctx.clock.now_naive();
    let mut perm = FilePerm::load(&call, FilesScope { attachments: ids.clone(), users: vec![UserId(me)], ..FilesScope::default() }).await?;
    let rights: Vec<Vec<bool>> = perm
        .ask(|p| {
            ids.iter()
                .map(|id| ATTACHMENT_RIGHTS.iter().map(|r| p.grants(&p.facts.files.attachments[id], Some(UserId(me)), r)).collect())
                .collect()
        })
        .await?;
    let mut out = Vec::with_capacity(ids.len());
    for (id, granted) in ids.iter().zip(rights) {
        let att = fdb::attachment_by_id(pool, *id).await?.ok_or(Fallback("files#reorder attachment row"))?;
        let raw = fdb::attachment_row_json(pool, *id).await?.ok_or(Fallback("files#reorder attachment row"))?;
        let mut val: Value = serde_json::from_str(&raw).map_err(|_| Fallback("attachment json"))?;
        super::w16_b2_more::fix_pg_timestamps(&mut val);
        let obj = val.as_object_mut().ok_or(Fallback("attachment json"))?;
        let currently_locked = att.locked.unwrap_or(false)
            || att.lock_at.is_some_and(|d| d <= now)
            || att.unlock_at.is_some_and(|d| d > now);
        obj.insert("readable_size".into(), json!(crate::file_store::number_to_human_size(att.size.unwrap_or(0))));
        obj.insert("mime_class".into(), json!(canvas_serializers::attachment::mime_class(att.content_type.as_deref())));
        obj.insert("currently_locked".into(), json!(currently_locked));
        let perms: serde_json::Map<String, Value> =
            ATTACHMENT_RIGHTS.iter().zip(granted).map(|(k, v)| ((*k).to_string(), json!(v))).collect();
        obj.insert("permissions".into(), Value::Object(perms));
        out.push(json!({ "attachment": val }));
    }
    let mut res = call.json(Value::Array(out));
    if !xhr {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    Ok(res)
}
