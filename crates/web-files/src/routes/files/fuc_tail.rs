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
/// fail on `Folder#readable_size` after it writes: the 500 Rails renders.
pub(super) async fn reorder(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    wants_json: bool,
    xhr: bool,
    parts: axum::http::request::Parts,
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    let Some(login) = &call.ctx.login else {
        return super::web_refuse(&call, wants_json, Default::default());
    };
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
        return Err(Fallback::NOT_FOUND);
    }
    let folder_id = parse_numeric_id(call.params.get("folder_id").unwrap_or(""))?;
    let Some(folder) = fdb::active_folder_in_context(pool, ctx_type, cid, folder_id).await? else {
        // `@context.folders.active.find` raises RecordNotFound
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx: Some((ctx_type, cid)),
            tab: Some("files"),
            ..Default::default()
        }));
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
        return super::web_refuse(&call, wants_json, crate::page::error_pages::ErrorAt::new(ctx_type, cid, None));
    }
    let sub_folders = rdb::has_active_sub_folders(pool, folder.id).await?;
    if sub_folders {
        let order: Vec<String> = call.params.get("folder_order").unwrap_or("").split(',').map(str::to_string).collect();
        canvas_db::fuc_tail3_rows::folders_update_order(pool, folder.id, &order).await?;
    }
    if rdb::has_file_attachments(pool, folder.id).await? {
        let order: Vec<String> = call.params.get("order").unwrap_or("").split(',').map(str::to_string).collect();
        rdb::attachments_update_order(pool, folder.id, &order).await?;
    }
    if sub_folders {
        // `@folder.subcontent` starts with the sub folders, and
        // `as_json(methods: :readable_size)` raises on the first one
        return reorder_raise(call, ctx_type, cid, &raw_cid, xhr, parts, facts).await;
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
        let Some(att) = fdb::attachment_by_id(pool, *id).await? else { continue };
        let Some(raw) = fdb::attachment_row_json(pool, *id).await? else { continue };
        let mut val: Value = serde_json::from_str(&raw).expect("row_to_json is JSON");
        super::w16_b2_more::fix_pg_timestamps(&mut val);
        let obj = val.as_object_mut().expect("row_to_json is an object");
        let currently_locked = att.locked.unwrap_or(false)
            || att.lock_at.is_some_and(|d| d <= now.into())
            || att.unlock_at.is_some_and(|d| d > now.into());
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

/// `rescue_action_in_public` for the `NoMethodError` `files#reorder` raises
/// rendering a sub folder: its ErrorReport and the 500 (JSON for an XHR,
/// else the error page in the context's layout).
async fn reorder_raise(
    call: Call,
    ctx_type: &'static str,
    cid: i64,
    raw_cid: &str,
    xhr: bool,
    parts: axum::http::request::Parts,
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    use crate::page::{CourseShell, GroupShell, Page, Req, Shell};
    let params = call.params;
    let mut req = Req::from_parts(call.ctx, &parts);
    req.params = params;
    let shell = Shell::load(&req).await?;
    let key = match ctx_type {
        "Course" => "course_id",
        "Group" => "group_id",
        "User" => "user_id",
        _ => "account_id",
    };
    let act = crate::rescue::Action {
        controller: "files",
        action: "reorder",
        path_params: &[(key, raw_cid)],
        format_json: false,
        context: Some((ctx_type, cid)),
    };
    let raised = crate::rescue::Raised {
        class: "NoMethodError",
        message: "undefined method 'readable_size' for an instance of Folder",
    };
    let p = if xhr {
        Page::default()
    } else {
        let mut p = match ctx_type {
            "Course" => CourseShell::load(&req, &shell, cid, &[]).await?.page(Page::default()),
            "Group" => GroupShell::load(&req, &shell, cid, &[]).await?.page(Page::default()),
            "User" if cid != shell.user.id => {
                // another user's `@context`: `current_context` when the viewer
                // may read them, and their time zone
                let pool = req.ctx.app.db.default_pool();
                let user = canvas_db::users::profile(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
                let mut p = Page { context_asset: Some(format!("user_{cid}")), context_in_env: true, ..Page::default() };
                if super::show_html::viewer_reads_user(&req.ctx, shell.user.id, cid).await? {
                    p.user_current_context = Some(serde_json::json!({
                        "id": cid.to_string(),
                        "name": user.name,
                        "type": "User",
                        "url": format!("{}/users/{cid}", shell.base_url),
                    }));
                }
                if let Some(z) = user.time_zone.as_deref().and_then(crate::time_parse::known_zone) {
                    crate::page::layout::preflight_zone(&z.iana)?;
                    p.env.insert("CONTEXT_TIMEZONE".into(), serde_json::json!(z.iana));
                }
                p
            }
            _ => {
                let at = crate::page::error_pages::ErrorAt { ctx: Some((ctx_type, cid)), ..Default::default() };
                let layout = crate::page::error_pages::context_layout(&req, &shell, &parts.headers, at).await?;
                layout.map_or_else(Page::default, |f| f(Page::default()))
            }
        };
        p.crumbs.clear();
        p.crumb_ids.clear();
        p.context_crumbs = 0;
        // `before_action { c.active_tab = "files" }`
        p.active_tab = Some("files".into());
        // a JSON request reached the action with a nil `@js_env`
        p.js_env_from_view = !req.html_format;
        req.html_format = true;
        p
    };
    crate::rescue::server_error(&req, &shell, &facts, &act, &raised, p).await
}
