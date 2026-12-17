//! Additional Batch 2 `files` web handlers:
//! - `GET /{courses,groups,users,accounts}/:id/images` (`files#images`)
//! - `DELETE /files/:id`, `DELETE /{courses,groups,users,accounts}/:id/files/:id` (`files#destroy`)
//! - `POST /{courses,groups,users,accounts}/:id/files/reorder` (`files#reorder`)

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};

use super::{FilePerm, FileContext, parse_numeric_id};
use crate::api::{Call, Fallback};

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

pub(super) fn fix_pg_timestamps(v: &mut Value) {
    if let Some(obj) = v.as_object_mut() {
        for k in ["uuid", "namespace"] {
            obj.shift_remove(k);
        }
        for val in obj.values_mut() {
            if let Value::String(s) = val {
                let b = s.as_bytes();
                if b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':' {
                    *s = format!("{}Z", &s[..19]);
                }
            }
        }
    }
}

fn esc_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `GET /{courses,groups,users,accounts}/:id/images` (`files#images`).
pub(super) async fn web_files_images(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    xhr: bool,
) -> Result<Response, Fallback> {
    let cid = parse_numeric_id(&raw_cid)?;
    let viewer = call.ctx.login.as_ref().and_then(|l| match l.source {
        crate::Source::Session => Some(l.user.id),
        _ => None,
    });
    let pool = call.ctx.app.db.default_pool();
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let mut scope = FilesScope::default();
    if let Some(u) = viewer {
        scope.users.push(UserId(u));
    }
    let fctx = match ctx_type {
        "Course" => {
            scope.courses.push(CourseId(cid));
            FileContext::Course(CourseId(cid))
        }
        "Group" => {
            scope.groups.push(cid);
            FileContext::Group(cid)
        }
        "User" => {
            scope.users.push(UserId(cid));
            FileContext::User(UserId(cid))
        }
        _ => {
            scope.accounts.push(AccountId(cid));
            FileContext::Account(AccountId(cid))
        }
    };
    let mut perm = FilePerm::load(&call, scope).await?;
    let (can_read, has_granular, faa) = perm
        .ask(|p| {
            let u = viewer.map(UserId);
            (
                p.file_context_grants_any(fctx, u, &["read_files", "manage_files_add", "manage_files_edit", "manage_files_delete"]),
                p.file_context_grants_any(fctx, u, &["manage_files_add", "manage_files_edit", "manage_files_delete"]),
                p.feature_enabled(domain_root, "file_association_access"),
            )
        })
        .await?;
    if !can_read {
        // `authorized_action`'s `render_unauthorized_action`
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(ctx_type, cid, Some("files"))));
    }
    let roots = fdb::root_folders_in_context(pool, ctx_type, cid).await?;
    let can_read_root = if let Some(root) = roots.first() {
        let mut fperm = FilePerm::load(
            &call,
            FilesScope {
                folders: vec![root.id],
                ..FilesScope::default()
            },
        )
        .await?;
        fperm
            .ask(|p| p.grants(&p.facts.files.folders[&root.id], viewer.map(UserId), "read_contents"))
            .await?
    } else {
        false
    };
    let page = call
        .params
        .get("page")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page: i64 = 30;
    let (images, total_pages) = if can_read_root {
        let all = fdb::active_context_images(pool, ctx_type, cid, has_granular).await?;
        let total = all.len() as i64;
        let tp = if total == 0 { 1 } else { (total + per_page - 1) / per_page };
        let start = ((page - 1) * per_page) as usize;
        let slice = if start < all.len() {
            all[start..(start + per_page as usize).min(all.len())].to_vec()
        } else {
            vec![]
        };
        (slice, tp)
    } else {
        (vec![], 1)
    };
    let prefix = match ctx_type {
        "Course" => format!("/courses/{cid}"),
        "Group" => format!("/groups/{cid}"),
        "User" => format!("/users/{cid}"),
        "Account" => format!("/accounts/{cid}"),
        _ => String::new(),
    };
    let mut html = String::new();
    for img in &images {
        let preview_url = format!("{prefix}/files/{}/preview", img.id);
        let thumb_url = if faa {
            format!("{}/images/thumbnails/{}", call.origin, img.id)
        } else {
            format!(
                "{}/images/thumbnails/{}/{}",
                call.origin,
                img.id,
                img.uuid.as_deref().unwrap_or("")
            )
        };
        let dn = esc_html(img.display_name.as_deref().unwrap_or(""));
        html.push_str(&format!(
            "\n<a href=\"#\" style=\"text-align: center \" class=\"img_link\" title=\"Click to embed image\">\n  <div class=\"img_holder\">\n    <img class=\"img\" data-url=\"{preview_url}\" src=\"{thumb_url}\" alt=\"{dn}\" title=\"Click to embed {dn}\">\n  </div>\n  <div class=\"display_name\">{dn}</div>\n</a>"
        ));
    }
    if !html.is_empty() {
        html.push('\n');
    }
    let mut res = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8")),
            (
                header::HeaderName::from_static("x-total-pages"),
                HeaderValue::from_str(&total_pages.to_string()).unwrap_or_else(|_| HeaderValue::from_static("1")),
            ),
        ],
        html,
    )
        .into_response();
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `can_replace_file?` refuses with `@context = @attachment.context`.
fn replace_refusal_at(att: &fdb::AttachmentRow) -> crate::page::error_pages::ErrorAt {
    use crate::page::error_pages::ErrorAt;
    match (att.context_type.as_deref(), att.context_id) {
        (Some("Course"), Some(id)) => ErrorAt::new("Course", id, None),
        (Some("Group"), Some(id)) => ErrorAt::new("Group", id, None),
        (Some("User"), Some(id)) => ErrorAt::new("User", id, None),
        (Some("Account"), Some(id)) => ErrorAt::new("Account", id, None),
        _ => ErrorAt { no_context: true, ..ErrorAt::default() },
    }
}

/// `DELETE /files/:id`, `DELETE /{courses,groups,users,accounts}/:id/files/:id` (`files#destroy`).
pub(super) async fn web_file_destroy(
    call: Call,
    ctx_spec: Option<(&'static str, String)>,
    raw_id: String,
    wants_json: bool,
    xhr: bool,
    activity: Option<crate::activity::ActivitySlot>,
) -> Result<Response, Fallback> {
    destroy_in(call, ctx_spec, raw_id, wants_json, xhr, activity, None).await
}

pub(super) async fn destroy_in(
    call: Call,
    ctx_spec: Option<(&'static str, String)>,
    raw_id: String,
    wants_json: bool,
    xhr: bool,
    activity: Option<crate::activity::ActivitySlot>,
    late_context: Option<(axum::http::request::Parts, Option<String>)>,
) -> Result<Response, Fallback> {
    // `destroy` skips `require_context` (no `@context_enrollment` activity)
    // until the HTML answer calls it
    let pending = activity.as_ref().and_then(|slot| slot.take());
    let me = match &call.ctx.login {
        Some(l) => l.user.id,
        None => return super::web_refuse(&call, wants_json, Default::default()),
    };
    let id = parse_numeric_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let nf = |ctx: Option<(&'static str, i64)>| {
        Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx,
            tab: Some("files"),
            ..Default::default()
        })
    };
    let parsed_ctx = match &ctx_spec {
        Some((k, raw_c)) => Some((*k, parse_numeric_id(raw_c)?)),
        None => None,
    };
    let Some(att) = fdb::attachment_by_id(pool, id).await? else {
        return Err(nf(parsed_ctx));
    };
    // `value_to_boolean(params[:replace])`: `@context = @attachment.context`
    if call.params.boolean("replace") {
        return match super::destroy_content_and_replace(&call, &att).await? {
            Some(mut res) => {
                apply_cache_buster(&mut res, xhr);
                Ok(res)
            }
            None => super::web_refuse(&call, wants_json, replace_refusal_at(&att)),
        };
    }
    if !wants_json {
        if let Some((k, cid)) = parsed_ctx {
            let exists = match k {
                "Course" => fdb::find_course(pool, cid).await?.is_some(),
                "Group" => fdb::find_group(pool, cid).await?.is_some(),
                "User" => fdb::find_user(pool, cid).await?.is_some(),
                _ => fdb::find_account(pool, cid).await?.is_some(),
            };
            if !exists {
                return Err(Fallback::NOT_FOUND);
            }
        }
    }
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            attachments: vec![att.id],
            ..FilesScope::default()
        },
    )
    .await?;
    let can_del = perm
        .ask(|p| p.grants(&p.facts.files.attachments[&att.id], Some(UserId(me)), "delete"))
        .await?;
    if !can_del {
        if !fdb::submission_ids_for_attachment(pool, att.id).await?.is_empty() {
            let mut res = call.enc.render(
                StatusCode::FORBIDDEN,
                json!({ "message": "Cannot delete a file that has been submitted as part of an assignment" }),
            );
            apply_cache_buster(&mut res, xhr);
            return Ok(res);
        }
        let mut res = call.enc.render(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "Unauthorized to delete this file" }),
        );
        apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }
    // `return render_unauthorized_action if editing_restricted?(@attachment)`
    if crate::master_courses::is_editing_restricted(
        pool,
        att.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::Attachment,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        // `destroy` skips `require_context`: no `@context`
        let at = crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() };
        return super::web_refuse(&call, wants_json, at);
    }
    let now = call.ctx.clock.now_naive();
    fdb::soft_delete_attachment(pool, att.id, now).await?;
    // `touch_context_if_appropriate`
    if let (Some(ct), Some(cid)) = (att.context_type.as_deref(), att.context_id)
        && ct != "ConversationMessage"
    {
        fdb::touch_context(pool, ct, cid, now).await.map_err(Fallback::after_write)?;
    }
    if canvas_db::master_courses::is_child_content(att.migration_id.as_deref()) {
        canvas_db::master_courses::mark_downstream_raw(
            pool,
            "Attachment",
            att.id,
            &["manually_deleted", "deleted_at", "updated_at", "modified_at"],
            now,
        )
        .await?;
    }
    let mut res = if wants_json {
        let raw = fdb::attachment_row_json(pool, att.id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let mut val: Value = serde_json::from_str(&raw).map_err(crate::api::Fallback::after_write)?;
        fix_pg_timestamps(&mut val);
        if let Some(obj) = val.as_object_mut() {
            let currently_locked = att.locked.unwrap_or(false)
                || att.lock_at.is_some_and(|d| d <= now.into())
                || att.unlock_at.is_some_and(|d| d > now.into());
            obj.insert(
                "mime_class".into(),
                json!(canvas_serializers::attachment::mime_class(att.content_type.as_deref())),
            );
            obj.insert("currently_locked".into(), json!(currently_locked));
        }
        call.json(json!({ "attachment": val }))
    } else if let Some((parts, raw)) = late_context {
        // These routes have no implicit file owner. A missing question or
        // a quiz submission raises RecordNotFound *after* the file is gone.
        let question = match raw {
            Some(raw) => super::ctx_files::question(&call, &raw).await.map_err(Fallback::after_write)?,
            None => None,
        };
        if let Some(id) = question {
            crate::redirect::found(&format!("{}/assessment_questions/{id}/files", call.origin))
        } else {
            let req = crate::page::Req::from_parts(call.ctx, &parts);
            return crate::page::error_pages::not_found_page(&req, &parts.headers, Some("files"))
                .await.map_err(Fallback::after_write);
        }
    } else {
        if let (Some(slot), Some(p)) = (&activity, pending) {
            slot.set(p);
        }
        let (ct, cid) = match ctx_spec {
            Some((k, ref raw_c)) => (
                k,
                parse_numeric_id(raw_c).map_err(crate::api::Fallback::after_write)?,
            ),
            None => (
                att.context_type.as_deref().ok_or(crate::api::Fallback::AFTER_WRITE)?,
                att.context_id.ok_or(crate::api::Fallback::AFTER_WRITE)?,
            ),
        };
        let prefix = match ct {
            "Course" => format!("/courses/{cid}"),
            "Group" => format!("/groups/{cid}"),
            "User" => format!("/users/{cid}"),
            "Account" => format!("/accounts/{cid}"),
            _ => return Err(crate::api::Fallback::AFTER_WRITE),
        };
        crate::redirect::found(&format!("{}{prefix}/files", call.origin))
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `PUT/PATCH /files/:id`, `PUT/PATCH /{courses,groups,users,accounts}/:id/files/:id` (`files#update`).
pub(super) async fn web_file_update(
    call: Call,
    ctx_spec: Option<(&'static str, String)>,
    raw_id: String,
    wants_json: bool,
    xhr: bool,
) -> Result<Response, Fallback> {
    let me = match &call.ctx.login {
        Some(l) => l.user.id,
        None => return super::web_refuse(&call, wants_json, Default::default()),
    };
    let id = parse_numeric_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let nf = |ctx: Option<(&'static str, i64)>| {
        Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx,
            tab: Some("files"),
            ..Default::default()
        })
    };
    let parsed_ctx = match &ctx_spec {
        Some((k, raw_c)) => Some((*k, parse_numeric_id(raw_c)?)),
        None => None,
    };
    let Some(att) = fdb::attachment_by_id(pool, id).await? else {
        return Err(nf(parsed_ctx));
    };
    let (ct, cid) = match parsed_ctx {
        Some((k, cid)) => {
            if att.context_type.as_deref() != Some(k) || att.context_id != Some(cid) {
                return Err(nf(Some((k, cid))));
            }
            (k, cid)
        }
        None => {
            let (Some(ct), Some(cid)) = (att.context_type.as_deref(), att.context_id) else {
                return Err(nf(None));
            };
            (ct, cid)
        }
    };
    let aparams = attachment_hash(&call).map_err(super::files_raise)?;
    let ptext = |k: &str| aparams.and_then(|a| a.get(k)).and_then(|v| v.text());
    let mut new_folder_id = att.folder_id;
    if let Some(fid_raw) = ptext("folder_id").filter(|s| !s.is_empty()) {
        let fid = parse_numeric_id(fid_raw)?;
        if let Some(f) = fdb::active_folder_in_context(pool, ct, cid, fid).await? {
            let mut fperm = FilePerm::load(&call, FilesScope { folders: vec![f.id], ..FilesScope::default() }).await?;
            if !fperm.ask(|p| p.grants(&p.facts.files.folders[&f.id], Some(UserId(me)), "manage_contents")).await? {
                return update_refused(&call, wants_json, ct, cid);
            }
            new_folder_id = Some(f.id);
        }
    }
    let mut perm = FilePerm::load(&call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
    if !perm.ask(|p| p.grants(&p.facts.files.attachments[&att.id], Some(UserId(me)), "update")).await? {
        return update_refused(&call, wants_json, ct, cid);
    }
    // `params[:attachment][:just_hide]`
    if aparams.is_none() {
        return Err(super::files_raise(Fallback::nil_method("[]")));
    }
    // `attachment_params.delete(:uploaded_data) if @context.is_a?(User)`
    // A permitted scalar has neither a path nor the IO interface expected by attachment_fu.
    if ct != "User"
        && let Some(data) = aparams.and_then(|a| a.get("uploaded_data"))
        && data.text().is_some_and(|v| !v.trim().is_empty())
    {
        return Err(super::files_raise(Fallback::no_method_on("rewind", data)));
    }
    // `permit(:lock_at, :unlock_at)`: a given value is cast, blank to nil
    let lock_at = match aparams.and_then(|a| a.get("lock_at")) {
        Some(v) => super::parse_optional_datetime(&call, Some(v.text().unwrap_or(""))).await?,
        None => att.lock_at,
    };
    let unlock_at = match aparams.and_then(|a| a.get("unlock_at")) {
        Some(v) => super::parse_optional_datetime(&call, Some(v.text().unwrap_or(""))).await?,
        None => att.unlock_at,
    };
    let new_dn = ptext("display_name")
        .map(str::to_string)
        .unwrap_or_else(|| att.display_name.clone().unwrap_or_default());
    let mut locked = att.locked.unwrap_or(false);
    let mut file_state = att.file_state.clone().unwrap_or_else(|| "available".into());
    if ptext("just_hide") == Some("1") {
        locked = false;
        file_state = "hidden".into();
    } else {
        if let Some(v) = ptext("locked") {
            locked = matches!(v, "1" | "true" | "t");
        }
        if let Some(v) = ptext("hidden") {
            file_state = if v.is_empty() || v == "0" || v == "false" {
                "available".into()
            } else {
                "hidden".into()
            };
        }
    }
    let now = call.ctx.clock.now_naive();
    let vis = ptext("visibility_level").unwrap_or(att.visibility_level.as_str());
    let _ = fdb::update_attachment_metadata(
        pool,
        att.id,
        new_folder_id,
        &new_dn,
        lock_at,
        unlock_at,
        locked,
        &file_state,
        vis,
        None,
        now,
    )
    .await?;
    // `run_after_attachment_saved` schedules `infer_encoding` for text without
    // an encoding; `touch_context_if_appropriate` touches the context
    if att.encoding.is_none() && att.content_type.as_deref().is_some_and(|c| c.contains("text")) {
        let shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        crate::file_store::enqueue_infer_encoding(&mut conn, att.id, shard, now).await?;
    }
    fdb::touch_context(pool, ct, cid, now).await.map_err(Fallback::after_write)?;
    let mut res = if wants_json {
        let raw = fdb::attachment_row_json(pool, att.id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let mut val: Value = serde_json::from_str(&raw).map_err(crate::api::Fallback::after_write)?;
        fix_pg_timestamps(&mut val);
        let rights = [
            "read", "update", "delete", "create", "download", "read_as_admin",
            "attach_to_submission_comment", "manage_assign_to", "add_captions", "delete_captions",
        ];
        let perms_vec: Vec<(&'static str, bool)> = perm
            .ask(|p| {
                let a = &p.facts.files.attachments[&att.id];
                rights.iter().map(|&r| (r, p.grants(a, Some(UserId(me)), r))).collect()
            })
            .await?;
        let mut perms_map = serde_json::Map::new();
        for (k, v) in perms_vec {
            perms_map.insert(k.into(), json!(v));
        }
        if let Some(obj) = val.as_object_mut() {
            let currently_locked = locked
                || lock_at.is_some_and(|d| d <= now.into())
                || unlock_at.is_some_and(|d| d > now.into());
            let readable = crate::file_store::number_to_human_size(att.size.unwrap_or(0));
            obj.insert("readable_size".into(), json!(readable));
            obj.insert(
                "mime_class".into(),
                json!(canvas_serializers::attachment::mime_class(att.content_type.as_deref())),
            );
            obj.insert("currently_locked".into(), json!(currently_locked));
            obj.insert("permissions".into(), Value::Object(perms_map));
        }
        call.json(json!({ "attachment": val }))
    } else {
        let prefix = match ct {
            "Course" => format!("/courses/{cid}"),
            "Group" => format!("/groups/{cid}"),
            "User" => format!("/users/{cid}"),
            "Account" => format!("/accounts/{cid}"),
            _ => return Err(crate::api::Fallback::AFTER_WRITE),
        };
        crate::redirect::found(&format!("{}{prefix}/files", call.origin))
    };
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `files#update`'s `authorized_action` refusal in the file's context.
fn update_refused(call: &Call, wants_json: bool, ct: &str, cid: i64) -> Result<Response, Fallback> {
    if wants_json {
        return super::web_refuse(call, true, Default::default());
    }
    let kind = match ct {
        "Course" => "Course",
        "Group" => "Group",
        "User" => "User",
        "Account" => "Account",
        _ => return Err(Fallback::UNAUTHORIZED),
    };
    Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(kind, cid, Some("files"))))
}

/// `params.dig(:attachment, ...)`: the `attachment` hash, or nil; a scalar or
/// list raises.
pub(super) fn attachment_hash(call: &Call) -> Result<Option<&indexmap::IndexMap<String, crate::api::Param>>, Fallback> {
    use crate::api::Param;
    match call.params.value("attachment") {
        Some(Param::Hash(h)) => Ok(Some(h)),
        None | Some(Param::Null) => Ok(None),
        Some(Param::List(_)) => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Some(p) => {
            let class = match p {
                Param::Str(_) => "String",
                Param::Num(n) if n.contains(['.', 'e', 'E']) => "Float",
                Param::Num(_) => "Integer",
                Param::Bool(true) => "TrueClass",
                _ => "FalseClass",
            };
            Err(Fallback::raised("TypeError", format!("{class} does not have #dig method")))
        }
    }
}
