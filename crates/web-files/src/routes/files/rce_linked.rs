//! `POST /api/v1/rce_linked_file_instfs_ids` (`files#rce_linked_file_instfs_ids`):
//! the inst-fs uuids of the files an RCE body links to, for the files the
//! caller and the named user can both manage.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::{FileContext, FilesScope};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{FilePerm, require_user, unauthorized, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

/// A file URL as `Rails.application.routes.recognize_path` reads it: the
/// attachment id, and the `<context>_id` param when the route has one.
#[derive(Debug, PartialEq)]
struct FileUrl {
    id: String,
    context: Option<(&'static str, String)>,
}

/// Rails plucks any route's `:id`, `:attachment_id` or `:file_id`, even
/// for links that point at another controller. Keep the relative-files
/// glob here since the shared route table only binds ordinary segments.
fn recognize(url: &str) -> Option<FileUrl> {
    let path = url.split(['?', '#']).next()?;
    let path = match path.split_once("://") {
        Some((_, rest)) => &rest[rest.find('/')?..],
        None => path,
    };
    let path = format!("/{}", path.trim_start_matches('/'));
    let (parts, _) = axum::http::Request::builder().uri(path.as_str()).body(()).ok()?.into_parts();
    let params = api::error_report::route_path_parameters(&parts);
    let param = |name: &str| params.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    if let Some(id) = ["id", "attachment_id", "file_id"].into_iter().find_map(param) {
        let context = [("account_id", "Account"), ("course_id", "Course"), ("group_id", "Group"), ("user_id", "User")]
            .into_iter().find_map(|(key, kind)| param(key).map(|v| (kind, v)));
        return Some(FileUrl { id, context });
    }
    let segments: Vec<_> = path.split('/').filter(|s| !s.is_empty()).collect();
    let [kind, cid, "files", id, _, ..] = segments.as_slice() else { return None };
    let context = match *kind {
        "courses" => "Course",
        "groups" => "Group",
        "accounts" => "Account",
        "users" => "User",
        _ => return None,
    };
    Some(FileUrl { id: id.to_string(), context: Some((context, cid.to_string())) })
}

pub(super) async fn rce_linked_file_instfs_ids(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(r) = require_user(&call)? {
            return Ok(r);
        }
        let pool = call.ctx.app.db.default_pool();
        let viewer = viewer_id(&call).map(UserId);
        let target = match call.params.get("user_uuid") {
            Some(u) => fdb::active_user_id_by_uuid(pool, u).await?.map(UserId),
            None => None,
        };
        let mut scope = FilesScope::default();
        scope.users.extend(target);
        let mut perm = FilePerm::load(&call, scope.clone()).await?;
        let can_read = match target {
            Some(t) => perm.ask(|p| p.file_context_grants(FileContext::User(t), viewer, "read_full_profile")).await?,
            None => false,
        };
        if !can_read {
            return Ok(unauthorized(&call));
        }
        let Some(urls) = call.params.value("file_urls").filter(|v| !v.blank() && **v != Param::Bool(false)) else {
            return Ok(errors(&call, StatusCode::BAD_REQUEST, "No valid file URLs given"));
        };
        let size = match urls {
            Param::List(items) => items.len(),
            Param::Hash(h) => h.len(),
            Param::Str(s) => s.chars().count(),
            // Integer#size is its storage size and always within the cap here.
            Param::Num(n) if !n.contains(['.', 'e', 'E']) => return Err(Fallback::no_method_on("filter_map", urls)),
            _ => return Err(Fallback::no_method_on("size", urls)),
        };
        if size > 100 {
            return Ok(errors(
                &call,
                StatusCode::UNPROCESSABLE_ENTITY,
                "Too many file links requested.  A maximum of 100 file links can be processed per request.",
            ));
        }
        let Param::List(items) = urls else { return Err(Fallback::no_method_on("filter_map", urls)) };
        let mut parsed = Vec::new();
        for item in items {
            let url = match item {
                Param::Str(s) => s.as_str(),
                Param::Null => continue,
                Param::List(_) | Param::Hash(_) => return Err(Fallback::no_method_on("encoding", item)),
                _ => return Err(Fallback::no_method_on("include?", item)),
            };
            if let Some(f) = recognize(url) {
                parsed.push((url, f));
            }
        }
        let ids: Vec<i64> = parsed.iter().filter_map(|(_, f)| f.id.parse().ok()).collect();
        let rows = fdb::attachments_by_ids(pool, &ids).await?;
        let found = |id: i64| rows.iter().find(|a| a.id == id);
        let replacement_ids: Vec<i64> = rows.iter().filter_map(|a| a.replacement_attachment_id).collect();
        let replacements = fdb::attachments_by_ids(pool, &replacement_ids).await?;
        let canvadocs_on = fdb::canvadocs_plugin_enabled(pool).await?;
        let sub_folders = if canvadocs_on {
            let fids: Vec<i64> = rows
                .iter()
                .chain(replacements.iter())
                .filter_map(|a| a.folder_id)
                .collect();
            fdb::canvadoc_submission_folder_ids(pool, &fids).await?
        } else {
            std::collections::HashSet::new()
        };
        // context -> [(url, attachment)], in first-seen order
        let mut by_context: Vec<(FileContext, Vec<(&str, &fdb::AttachmentRow)>)> = Vec::new();
        for (url, f) in &parsed {
            // `att_hash_list[file_id]`, keyed by `att.id.to_s`
            let Some(att) = f.id.parse().ok().and_then(found).filter(|a| a.id.to_string() == f.id) else { continue };
            if att.file_state.as_deref() == Some("deleted") && att.replacement_attachment_id.is_none() {
                continue;
            }
            let att = match att.replacement_attachment_id {
                Some(r) => match replacements.iter().find(|a| a.id == r) {
                    Some(a) => a,
                    None => continue,
                },
                None => att,
            };
            if let Some((kind, cid)) = &f.context {
                if att.context_type.as_deref() != Some(*kind)
                    || att.context_id.map(|i| i.to_string()).as_deref() != Some(cid.as_str())
                {
                    continue;
                }
            }
            let ctx = FileContext::parse(att.context_type.as_deref(), att.context_id);
            match by_context.iter_mut().find(|(c, _)| *c == ctx) {
                Some((_, list)) => list.push((url, att)),
                None => by_context.push((ctx, vec![(url, att)])),
            }
        }
        let mut scope = scope;
        for (ctx, _) in &by_context {
            match *ctx {
                FileContext::Course(c) => scope.courses.push(c),
                FileContext::Group(g) => scope.groups.push(g),
                FileContext::User(u) => scope.users.push(u),
                FileContext::Account(a) => scope.accounts.push(a),
                _ => {}
            }
        }
        let mut perm = FilePerm::load(&call, scope).await?;
        let domain_root = AccountId(call.ctx.domain_root_account.id);
        let iwork = if canvadocs_on {
            perm.ask(|p| p.feature_enabled(domain_root, "docviewer_enable_iwork_files")).await?
        } else {
            false
        };
        let mut out = Map::new();
        let with_name = match call.params.value("include_display_name") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => false,
            Some(_) => true,
        };
        for (ctx, list) in &by_context {
            let ctx = *ctx;
            if !matches!(ctx, FileContext::Course(_) | FileContext::Group(_) | FileContext::User(_) | FileContext::Account(_)) {
                continue;
            }
            let ok = perm
                .ask(|p| {
                    p.file_context_grants_any(
                        ctx,
                        viewer,
                        &["manage_files_create", "manage_files_edit", "moderate_user_content", "become_user"],
                    ) && p.file_context_grants_any(ctx, target, &["manage_files_create", "manage_files_edit"])
                })
                .await?;
            if !ok {
                continue;
            }
            for (url, att) in list {
                let canvadocable = canvadocs_on
                    && canvas_serializers::attachment::is_canvadocable(
                        att.content_type.as_deref(),
                        att.folder_id.is_some_and(|fid| sub_folders.contains(&fid)),
                        iwork,
                    );
                let key = if att.media_entry_id.as_deref().is_some_and(|m| !m.trim().is_empty()) || canvadocable {
                    "canvas_instfs_ids"
                } else {
                    "instfs_ids"
                };
                let entry = if with_name {
                    json!({"instfs_uuid": att.instfs_uuid, "display_name": att.display_name})
                } else {
                    json!(att.instfs_uuid)
                };
                let list = out.entry(key).or_insert_with(|| Value::Object(Map::new()));
                if let Value::Object(m) = list {
                    m.insert(url.to_string(), entry);
                }
            }
        }
        if out.is_empty() {
            return Ok(errors(&call, StatusCode::UNPROCESSABLE_ENTITY, "No valid file URLs given"));
        }
        Ok(call.enc.render(StatusCode::OK, Value::Object(out)))
    })
    .await
}

fn errors(call: &Call, status: StatusCode, message: &str) -> Response {
    call.enc.render(status, json!({"errors": [{"message": message}]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(url: &str) -> Option<(String, Option<(&'static str, String)>)> {
        recognize(url).map(|f| (f.id, f.context))
    }

    #[test]
    fn recognizes_file_routes() {
        assert_eq!(ok("/courses/1/files/2?wrap=1"), Some(("2".into(), Some(("Course", "1".into())))));
        assert_eq!(ok("/users/3/files/4/preview"), Some(("4".into(), Some(("User", "3".into())))));
        assert_eq!(ok("/media_attachments_iframe/5?type=video&amp;embedded=true"), Some(("5".into(), None)));
        assert_eq!(ok("http://example.canvas.edu/files/6/download"), Some(("6".into(), None)));
        assert_eq!(ok("/courseles?wrap=1"), None);
        assert_eq!(ok("https://really-bad-url@"), None);
        assert_eq!(ok("/courses/1/assignments/2"), Some(("2".into(), Some(("Course", "1".into())))));
        assert_eq!(ok("/no-such-route/123"), None);
    }
}
