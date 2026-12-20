//! The part of `routes::pages::json` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/pages/json.rs.

use canvas_core::yaml::Value as YVal;
use canvas_db::pages_store::{BlockEditorRow, WikiPageRow, WikiRow};
use canvas_policy::ids::UserId;
use canvas_policy::wiki_page::WikiPageLockInfo;
use canvas_policy::Policy;
use canvas_serializers::locked_for::{ContextModuleLock, LockInfo, locked_json};
use canvas_serializers::{Rows, View};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{PageContext, iso8601};
use crate::api::Fallback;

#[derive(Clone, Debug)]
pub struct PageJsonOpts {
    pub include_body: bool,
    pub block_editor_flag: bool,
    pub block_content_editor_enabled: bool,
    pub permanent_page_links: bool,
    pub has_brand_overrides: bool,

    /// The caller's resolved `locked_for?` answer (`deep_check_if_needed` evaluates
    /// progressions, which only an async caller can do); `None` asks the policy.
    pub deep_lock: Option<WikiPageLockInfo>,
    /// When `Some`, overrides `safe_api_user_content(page.body)` with pre-rewritten HTML.
    pub rewritten_body: Option<Option<String>>,
    /// Extra `master_course_api_restriction_data` keys merged into `wiki_page_json`.
    pub master_course_data: Option<Map<String, Value>>,
}

/// `api_user_content(wiki_page.body, wiki_page.context, location: wiki_page.asset_string)`.
pub async fn resolve_page_body(
    req: &crate::user_content::Req<'_>,
    ctx_type: &str,
    ctx_id: i64,
    page_id: i64,
    viewer: Option<i64>,
    _has_brand_overrides: bool,
    html: Option<&str>,
) -> Result<Option<String>, Fallback> {
    let Some(s) = html else {
        return Ok(None);
    };
    let location = format!("wiki_page_{page_id}");
    let table = if ctx_type == "Group" { "groups" } else { "courses" };
    let c = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx: Some((table, ctx_id)),
        location: Some(&location),
        viewer,
        is_public: false,
    };
    crate::user_content::rewrite_in(req, s, &c).await.map(Some)
}

/// Shared implementation of `wiki_page_json` usable by both API (`Call`) and HTML (`Req`/`Shell`).
#[allow(clippy::too_many_arguments)]
pub fn build_wiki_page_json_raw(
    viewer: Option<i64>,
    domain_root: i64,
    origin: &str,
    cdn_origin: Option<&str>,
    ctx: &PageContext,
    wiki: &WikiRow,
    page: &WikiPageRow,
    lookup_slug: Option<&str>,
    block_editor: Option<&BlockEditorRow>,
    policy: &Policy<'_>,
    rows: &Rows,
    opts: PageJsonOpts,
) -> Result<Value, Fallback> {
    let view = View {
        p: policy,
        rows,
        viewer,
        domain_root,
        origin,
    };
    let effective_url = if opts.permanent_page_links {
        lookup_slug.or(page.url.as_deref()).unwrap_or("")
    } else {
        page.url.as_deref().unwrap_or("")
    };
    let is_front_page = page.workflow_state != "deleted"
        && wiki.get_front_page_url().is_some_and(|fu| fu == effective_url);

    // Check locked_for?(current_user, check_policies: true, deep_check_if_needed:)
    let lock_info: Option<LockInfo> = if let Some(wp) = policy.facts.wiki.wiki_pages.get(&page.id) {
        let info = match &opts.deep_lock {
            Some(info) => info.clone(),
            None => policy.wiki_page_lock_info(wp, viewer.map(UserId), true, false),
        };
        match info {
            WikiPageLockInfo::Unlocked => None,
            WikiPageLockInfo::UnlockAt {
                asset_string,
                unlock_at,
            } => Some(LockInfo {
                asset_string,
                unlock_at: Some(unlock_at.into()),
                lock_at: None,
                can_view: None,
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            }),
            WikiPageLockInfo::LockAt {
                asset_string,
                lock_at,
            } => Some(LockInfo {
                asset_string,
                unlock_at: None,
                lock_at: Some(lock_at.into()),
                can_view: None,
                context_module: None,
                manually_locked: None,
                missing_permission: None,
            }),
            WikiPageLockInfo::Module {
                asset_string,
                module,
            } => Some(LockInfo {
                asset_string,
                unlock_at: None,
                lock_at: None,
                can_view: None,
                context_module: Some(ContextModuleLock {
                    id: module.id,
                    name: module.name,
                    context_type: module.context_type,
                    context_id: module.context_id,
                    workflow_state: module.workflow_state,
                    unlock_at: module.unlock_at.map(Into::into),
                }),
                manually_locked: None,
                missing_permission: None,
            }),
            WikiPageLockInfo::NeedsEvaluation => {
                // Only deep checks can yield this. Every HTML caller resolves
                // them in eval_page_lock_deep_for before serialization.
                unreachable!("unresolved deep wiki page lock")
            }
        }
    } else {
        None
    };

    // Key order matches `api_json(wiki_page, ..., only: %w[url title created_at editing_roles])`
    // followed by wiki_page_json assignments.
    let mut h = Map::new();
    h.insert("url".into(), Value::String(effective_url.to_string()));
    h.insert("title".into(), opt_str(page.title.as_deref()));
    h.insert(
        "created_at".into(),
        if page.id == 0 {
            Value::Null
        } else {
            Value::String(iso8601(page.created_at))
        },
    );
    h.insert(
        "editing_roles".into(),
        Value::String(
            page.editing_roles
                .as_deref()
                .unwrap_or("teachers")
                .to_string(),
        ),
    );
    h.insert("page_id".into(), json!(page.id));

    if let Some(uid) = page.user_id {
        if rows.users.contains_key(&uid) {
            let mut ud = view
                .user_display_json(uid, ctx.course().map(|c| c.id), &[])
                .map_err(Fallback::from)?;
            if let Some(cdn) = cdn_origin {
                let default_local = format!("{origin}/images/messages/avatar-50.png");
                if ud.get("avatar_image_url").and_then(Value::as_str) == Some(default_local.as_str())
                {
                    ud.insert(
                        "avatar_image_url".into(),
                        Value::String(format!("{cdn}/images/messages/avatar-50.png")),
                    );
                }
            }
            if let PageContext::Group(g) = ctx {
                ud.insert(
                    "html_url".into(),
                    Value::String(format!("{origin}/groups/{}/users/{uid}", g.id)),
                );
            }
            h.insert("last_edited_by".into(), Value::Object(ud));
        }
    }

    let published = page.workflow_state == "active";
    h.insert("published".into(), json!(published));
    h.insert("hide_from_students".into(), json!(!published));
    h.insert("front_page".into(), json!(is_front_page));
    h.insert(
        "html_url".into(),
        Value::String(if page.id == 0 {
            format!("{}/{}/{}/pages", origin, ctx.path_prefix(), ctx.id())
        } else {
            format!(
                "{}/{}/{}/pages/{}",
                origin,
                ctx.path_prefix(),
                canvas_core::id::GlobalId(ctx.id()).to_param(),
                escape_url_segment(effective_url)
            )
        }),
    );
    h.insert("todo_date".into(), opt_time(page.todo_date));
    h.insert("publish_at".into(), opt_time(page.publish_at));

    if opts.block_content_editor_enabled {
        let is_unedited = block_editor.is_none() && page.body.is_none();
        let editor = if is_unedited {
            Value::Null
        } else if block_editor.is_some() {
            Value::String("block_content_editor".into())
        } else {
            Value::String("rce".into())
        };
        h.insert("editor".into(), editor);
    } else if opts.block_editor_flag {
        let editor = if block_editor.is_some() {
            "block_editor"
        } else {
            "rce"
        };
        h.insert("editor".into(), Value::String(editor.into()));
    }

    h.insert("updated_at".into(), opt_time(page.revised_at));
    locked_json(
        &mut h,
        lock_info.as_ref(),
        "page",
        ctx.course().map(|c| c.id),
        origin,
        policy.now(),
    )
    .map_err(Fallback::from)?;

    if opts.include_body && lock_info.is_none() {
        if opts.block_content_editor_enabled && block_editor.is_some() {
            let be = block_editor.unwrap();
            let blocks: Value =
                stored_json(&be.blocks)?;
            h.insert(
                "block_editor_attributes".into(),
                json!({
                    "id": be.id,
                    "blocks": blocks,
                }),
            );
        } else if opts.block_editor_flag && block_editor.is_some() {
            let be = block_editor.unwrap();
            let blocks: Value =
                stored_json(&be.blocks)?;
            h.insert(
                "block_editor_attributes".into(),
                json!({
                    "id": be.id,
                    "version": be.editor_version,
                    "blocks": blocks,
                }),
            );
            h.insert(
                "body".into(),
                Value::String(block_editor_viewer_iframe_html(be.id)),
            );
        } else {
            let body = match opts.rewritten_body {
                Some(b) => b,
                None => page.body.clone(),
            };
            h.insert("body".into(), opt_str(body.as_deref()));
        }
    }
    if let Some(mc) = opts.master_course_data {
        for (k, v) in mc {
            h.insert(k, v);
        }
    }

    Ok(Value::Object(h))
}

/// These columns are PostgreSQL jsonb. Even a decoder limit must be
/// reported locally, as scans and editor changes may already be saved.
pub fn stored_json(raw: &str) -> Result<Value, Fallback> {
    serde_json::from_str(raw).map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))
}

pub fn block_editor_viewer_iframe_html(id: i64) -> String {
    format!(
        "    <style>\n      html, body {{\n        margin: 0;\n        padding: 0;\n        width: 100%;\n        height: 100%;\n        overflow: hidden;\n      }}\n      iframe.block_editor_view {{\n        height: 100%;\n      }}\n    </style>\n    <iframe class='block_editor_view' src='/block_editors/{id}' />\n"
    )
}

/// `simply_versioned_create_version` for a saved page: its attributes except
/// `SIMPLY_VERSIONED_EXCLUDE_FIELDS`, then its `attachment_associations` as the
/// save left them (`LinkedAttachmentHandler`'s after_save runs first), Psych
/// anchors and times in `Time.zone`. A new record's `created_at` and
/// `updated_at` are one `Time`.
pub async fn page_version_yaml(
    conn: &mut canvas_db::PgConnection,
    page: &WikiPageRow,
    new_record: bool,
    leading: &[&str],
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<String, Fallback> {
    let assocs = canvas_db::assignment_versions::attachment_association_rows(conn, "WikiPage", page.id).await?;
    let mut row = page_version_attrs(page, Some(assocs));
    if !zone.is_utc() {
        row.in_zone(&zone.iana, |t| zone.utc_to_local(t));
    }
    Ok(if new_record { row.new_record_version_yaml() } else { row.version_yaml(leading) })
}

/// A direct replacement of a version's model skips the association callback.
pub fn page_version_attrs(
    page: &WikiPageRow,
    associations: Option<Vec<Vec<(String, YVal)>>>,
) -> canvas_db::assignment_versions::RowAttrs {
    use canvas_db::assignment_versions::{RowAttrs, yaml_time};
    let s = |o: &Option<String>| o.clone().map_or(YVal::Nil, YVal::Str);
    let i = |o: Option<i64>| o.map_or(YVal::Nil, YVal::Int);
    let b = |o: Option<bool>| o.map_or(YVal::Nil, YVal::Bool);
    let t = |o: Option<NaiveDateTime>| o.map_or(YVal::Nil, yaml_time);
    let attrs = vec![
        ("id", YVal::Int(page.id)),
        ("wiki_id", YVal::Int(page.wiki_id)),
        ("title", s(&page.title)),
        ("body", s(&page.body)),
        ("user_id", i(page.user_id)),
        ("created_at", yaml_time(page.created_at)),
        ("updated_at", yaml_time(page.updated_at)),
        ("url", s(&page.url)),
        ("protected_editing", b(page.protected_editing)),
        ("revised_at", t(page.revised_at)),
        ("could_be_locked", b(page.could_be_locked)),
        ("cloned_item_id", i(page.cloned_item_id)),
        ("migration_id", s(&page.migration_id)),
        ("assignment_id", i(page.assignment_id)),
        ("old_assignment_id", i(page.old_assignment_id)),
        ("todo_date", page.todo_date.map_or(YVal::Nil, yaml_time)),
        ("context_id", YVal::Int(page.context_id)),
        ("context_type", YVal::Str(page.context_type.clone())),
        ("root_account_id", i(page.root_account_id)),
        ("publish_at", page.publish_at.map_or(YVal::Nil, yaml_time)),
        ("current_lookup_id", i(page.current_lookup_id)),
        ("unlock_at", page.unlock_at.map_or(YVal::Nil, yaml_time)),
        ("lock_at", page.lock_at.map_or(YVal::Nil, yaml_time)),
        ("only_visible_to_overrides", YVal::Bool(page.only_visible_to_overrides)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    RowAttrs::from_parts("wiki_pages", page.id, attrs, associations)
}

pub fn opt_str(s: Option<&str>) -> Value {
    s.map_or(Value::Null, |v| Value::String(v.to_string()))
}

pub fn opt_time(t: Option<impl Into<crate::time_parse::WideTime>>) -> Value {
    canvas_serializers::time(t)
}

/// Percent-encodes a URL path segment matching Rails `ActionDispatch::Journey::Router::Utils.escape_segment`.
pub fn escape_url_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}


