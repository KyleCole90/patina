//! JSON serialization (`wiki_page_json`, `wiki_page_revision_json`),
//! Psych YAML version codec (`simply_versioned`), and conservative
//! user-content HTML checks.

use std::collections::HashMap;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::pages_store::{BlockEditorRow, VersionRow, WikiPageRow, WikiRow};
use canvas_policy::ids::UserId;
use canvas_policy::Policy;
use canvas_serializers::{Need, Rows, Unported, View};
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::{PageContext, iso8601};
use crate::api::{Call, Fallback};

/// Conservative check for `api_user_content(html, ...)`:
/// Returns `Ok(html)` only when Rails' `UserContent::HtmlRewriter` + `Nokogiri::HTML5.fragment`
/// + `Html::Content#rewrite_outgoing` is guaranteed to return the exact same bytes.
/// Otherwise returns `Err(Fallback("api_user_content html rewrite"))`.
pub(crate) fn safe_api_user_content(
    html: Option<&str>,
    has_brand_overrides: bool,
) -> Result<Option<String>, Fallback> {
    let Some(s) = html else {
        return Ok(None);
    };
    if s.chars().all(char::is_whitespace) {
        return Ok(Some(s.to_string()));
    }
    if has_brand_overrides {
        return Err(Fallback("api_user_content brand overrides"));
    }
    let lower = s.to_ascii_lowercase();
    // Anything referencing files, media, canvas placeholders, or links needs Rails rewriting
    if lower.contains("/files")
        || lower.contains("media_attachments_iframe")
        || lower.contains("$canvas")
        || lower.contains("verifier=")
        || lower.contains("instructure_inline_media_comment")
        || lower.contains("equation_image")
        || lower.contains("youtube")
        || lower.contains("youtu.be")
    {
        return Err(Fallback("api_user_content url/media rewrite"));
    }
    // Plain text (no `<`, `>`, `&`) is preserved byte-for-byte by Nokogiri::HTML5.fragment
    if !s.contains(['<', '>', '&']) {
        return Ok(Some(s.to_string()));
    }
    // Simple `<p>plain text</p>` with no nested tags, attributes, or entities
    if let Some(inner) = s.strip_prefix("<p>").and_then(|r| r.strip_suffix("</p>")) {
        if !inner.contains(['<', '>', '&']) {
            return Ok(Some(s.to_string()));
        }
    }
    Err(Fallback("api_user_content html rewrite"))
}

/// Conservative check for `process_incoming_html_content(body)` + `CanvasSanitize`.
/// Returns `Ok(body)` only when both are guaranteed to leave `body` byte-for-byte unchanged.
pub(crate) fn safe_incoming_html(
    body: Option<&str>,
    req_host: &str,
) -> Result<Option<String>, Fallback> {
    let Some(s) = body else {
        return Ok(None);
    };
    if s.is_empty() {
        return Ok(Some(String::new()));
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("verifier=")
        || lower.contains("/files")
        || lower.contains("instructure_inline_media_comment")
        || (!req_host.is_empty() && s.contains(req_host))
    {
        return Err(Fallback("process_incoming_html_content rewrite"));
    }
    if !s.contains(['<', '>', '&']) {
        return Ok(Some(s.to_string()));
    }
    if let Some(inner) = s.strip_prefix("<p>").and_then(|r| r.strip_suffix("</p>")) {
        if !inner.contains(['<', '>', '&']) {
            return Ok(Some(s.to_string()));
        }
    }
    Err(Fallback("CanvasSanitize html sanitization"))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PageJsonOpts {
    pub include_body: bool,
    pub block_editor_flag: bool,
    pub block_content_editor_enabled: bool,
    pub permanent_page_links: bool,
    pub has_brand_overrides: bool,
}

/// Builds `wiki_page_json` in Rails' exact key order (`lib/api/v1/wiki_page.rb`).
pub(crate) fn build_wiki_page_json(
    call: &Call,
    ctx: &PageContext,
    wiki: &WikiRow,
    page: &WikiPageRow,
    lookup_slug: Option<&str>,
    block_editor: Option<&BlockEditorRow>,
    policy: &Policy<'_>,
    rows: &Rows,
    opts: PageJsonOpts,
) -> Result<Value, Fallback> {
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    build_wiki_page_json_raw(
        viewer,
        call.ctx.domain_root_account.id,
        &call.origin,
        None,
        ctx,
        wiki,
        page,
        lookup_slug,
        block_editor,
        policy,
        rows,
        opts,
    )
}

/// Shared implementation of `wiki_page_json` usable by both API (`Call`) and HTML (`Req`/`Shell`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_wiki_page_json_raw(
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

    // Check locked_for?(current_user, check_policies: true)
    let is_locked = if let Some(wp) = policy.facts.wiki.wiki_pages.get(&page.id) {
        policy.wiki_page_locked_for(wp, viewer.map(UserId), true)
    } else {
        false
    };
    if is_locked {
        return Err(Fallback("locked wiki page lock_info/explanation"));
    }

    // Key order matches `api_json(wiki_page, ..., only: %w[url title created_at editing_roles])`
    // followed by wiki_page_json assignments.
    let mut h = Map::new();
    h.insert("url".into(), Value::String(effective_url.to_string()));
    h.insert("title".into(), opt_str(page.title.as_deref()));
    h.insert("created_at".into(), Value::String(iso8601(page.created_at)));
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
                .map_err(|Unported(why)| Fallback(why))?;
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
        Value::String(format!(
            "{}/{}/{}/pages/{}",
            origin,
            ctx.path_prefix(),
            ctx.id(),
            escape_url_segment(effective_url)
        )),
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
    h.insert("locked_for_user".into(), json!(false));

    if opts.include_body {
        if opts.block_content_editor_enabled && block_editor.is_some() {
            let be = block_editor.unwrap();
            let blocks: Value =
                serde_json::from_str(&be.blocks).map_err(|_| Fallback("block_editor json"))?;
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
                serde_json::from_str(&be.blocks).map_err(|_| Fallback("block_editor json"))?;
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
            let body = safe_api_user_content(page.body.as_deref(), opts.has_brand_overrides)?;
            h.insert("body".into(), opt_str(body.as_deref()));
        }
    }

    Ok(Value::Object(h))
}

fn block_editor_viewer_iframe_html(id: i64) -> String {
    format!(
        "    <style>\n      html, body {{\n        margin: 0;\n        padding: 0;\n        width: 100%;\n        height: 100%;\n        overflow: hidden;\n      }}\n      iframe.block_editor_view {{\n        height: 100%;\n      }}\n    </style>\n    <iframe class='block_editor_view' src='/block_editors/{id}' />\n"
    )
}

/// Decoded fields from a `versions.yaml` document for a `WikiPage`.
#[derive(Clone, Debug)]
pub(crate) struct VersionModel {
    pub title: Option<String>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub user_id: Option<i64>,
    pub revised_at: Option<NaiveDateTime>,
}

/// Decodes a `SimplyVersioned::Version#yaml` document using `canvas_core::yaml`.
pub(crate) fn decode_version_yaml(raw: &str) -> Result<VersionModel, Fallback> {
    let val = yaml::decode(raw).map_err(|_| Fallback("version yaml decode"))?;
    let title = val.get("title").and_then(yaml_to_opt_string).transpose()?;
    let body = val.get("body").and_then(yaml_to_opt_string).transpose()?;
    let url = val.get("url").and_then(yaml_to_opt_string).transpose()?;
    let user_id = match val.get("user_id") {
        None | Some(YVal::Nil) => None,
        Some(YVal::Int(n)) => Some(*n),
        _ => return Err(Fallback("version yaml user_id")),
    };
    let revised_at = match val.get("revised_at") {
        None | Some(YVal::Nil) => None,
        Some(v) => Some(yaml_to_naive_utc(v)?),
    };
    Ok(VersionModel {
        title,
        body,
        url,
        user_id,
        revised_at,
    })
}

fn yaml_to_opt_string(v: &YVal) -> Option<Result<String, Fallback>> {
    match v {
        YVal::Nil => None,
        YVal::Str(s) => Some(Ok(s.clone())),
        YVal::Int(n) => Some(Ok(n.to_string())),
        _ => Some(Err(Fallback("version yaml non-string field"))),
    }
}

fn yaml_to_naive_utc(v: &YVal) -> Result<NaiveDateTime, Fallback> {
    let t = match v {
        YVal::Time(t) | YVal::DateTime(t) => *t,
        YVal::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            let utc = ivars
                .iter()
                .find(|(k, _)| matches!(k, YVal::Str(s) if s == "utc"))
                .map(|(_, v)| v);
            match utc {
                Some(YVal::Time(t) | YVal::DateTime(t)) => *t,
                _ => return Err(Fallback("version yaml TimeWithZone utc")),
            }
        }
        _ => return Err(Fallback("version yaml timestamp")),
    };
    let date = chrono::NaiveDate::from_ymd_opt(t.year, t.month as u32, t.day as u32)
        .ok_or(Fallback("version yaml date"))?;
    let time = chrono::NaiveTime::from_hms_nano_opt(
        t.hour as u32,
        t.min as u32,
        t.sec as u32,
        t.nsec,
    )
    .ok_or(Fallback("version yaml time"))?;
    let dt = NaiveDateTime::new(date, time);
    if t.utc {
        Ok(dt)
    } else {
        Ok(dt - chrono::Duration::seconds(t.utc_offset as i64))
    }
}

/// Encodes a `WikiPageRow` into `SimplyVersioned::Version#yaml` format
/// (matching `attributes.except("workflow_state", "editing_roles", "notify_of_update")`).
pub(crate) fn encode_version_yaml(page: &WikiPageRow) -> String {
    let s = |o: &Option<String>| match o {
        Some(v) => YVal::Str(v.clone()),
        None => YVal::Nil,
    };
    let i = |o: Option<i64>| match o {
        Some(v) => YVal::Int(v),
        None => YVal::Nil,
    };
    let b = |o: Option<bool>| match o {
        Some(v) => YVal::Bool(v),
        None => YVal::Nil,
    };
    let tz = |o: Option<NaiveDateTime>| match o {
        Some(dt) => naive_to_time_with_zone(dt),
        None => YVal::Nil,
    };
    let pairs = vec![
        (YVal::Str("id".into()), YVal::Int(page.id)),
        (YVal::Str("wiki_id".into()), YVal::Int(page.wiki_id)),
        (YVal::Str("title".into()), s(&page.title)),
        (YVal::Str("body".into()), s(&page.body)),
        (YVal::Str("user_id".into()), i(page.user_id)),
        (YVal::Str("created_at".into()), naive_to_time_with_zone(page.created_at)),
        (YVal::Str("updated_at".into()), naive_to_time_with_zone(page.updated_at)),
        (YVal::Str("url".into()), s(&page.url)),
        (YVal::Str("protected_editing".into()), b(page.protected_editing)),
        (YVal::Str("revised_at".into()), tz(page.revised_at)),
        (YVal::Str("could_be_locked".into()), b(page.could_be_locked)),
        (YVal::Str("cloned_item_id".into()), i(page.cloned_item_id)),
        (YVal::Str("migration_id".into()), s(&page.migration_id)),
        (YVal::Str("assignment_id".into()), i(page.assignment_id)),
        (YVal::Str("old_assignment_id".into()), i(page.old_assignment_id)),
        (YVal::Str("todo_date".into()), tz(page.todo_date)),
        (YVal::Str("context_id".into()), YVal::Int(page.context_id)),
        (YVal::Str("context_type".into()), YVal::Str(page.context_type.clone())),
        (YVal::Str("root_account_id".into()), i(page.root_account_id)),
        (YVal::Str("publish_at".into()), tz(page.publish_at)),
        (YVal::Str("current_lookup_id".into()), i(page.current_lookup_id)),
        (YVal::Str("unlock_at".into()), tz(page.unlock_at)),
        (YVal::Str("lock_at".into()), tz(page.lock_at)),
        (
            YVal::Str("only_visible_to_overrides".into()),
            YVal::Bool(page.only_visible_to_overrides),
        ),
        (YVal::Str("attachment_associations".into()), YVal::Array(vec![])),
    ];
    yaml::encode(&YVal::Hash(pairs))
}

fn naive_to_time_with_zone(dt: NaiveDateTime) -> YVal {
    let t = yaml::Time {
        year: dt.year(),
        month: dt.month() as u8,
        day: dt.day() as u8,
        hour: dt.hour() as u8,
        min: dt.minute() as u8,
        sec: dt.second() as u8,
        nsec: dt.nanosecond(),
        utc: true,
        utc_offset: 0,
    };
    YVal::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![
            (YVal::Str("utc".into()), YVal::Time(t)),
            (
                YVal::Str("zone".into()),
                YVal::Object {
                    class: "ActiveSupport::TimeZone".into(),
                    ivars: vec![(YVal::Str("name".into()), YVal::Str("Etc/UTC".into()))],
                },
            ),
            (YVal::Str("time".into()), YVal::Time(t)),
        ],
    }
}

/// `wiki_page_revision_json` matching `lib/api/v1/wiki_page.rb` lines 111-129.
pub(crate) fn build_revision_json(
    call: &Call,
    ctx: &PageContext,
    ver: &VersionRow,
    model: &VersionModel,
    include_content: bool,
    latest_number: Option<i32>,
    policy: &Policy<'_>,
    rows: &Rows,
    has_brand_overrides: bool,
) -> Result<Value, Fallback> {
    let number = ver.number.unwrap_or(0);
    let mut h = Map::new();
    h.insert("revision_id".into(), json!(number));
    h.insert("updated_at".into(), opt_time(model.revised_at));
    if let Some(latest) = latest_number {
        h.insert("latest".into(), json!(number == latest));
    }
    if include_content {
        h.insert("url".into(), opt_str(model.url.as_deref()));
        h.insert("title".into(), opt_str(model.title.as_deref()));
        let body = safe_api_user_content(model.body.as_deref(), has_brand_overrides)?;
        h.insert("body".into(), opt_str(body.as_deref()));
    }
    if let Some(uid) = model.user_id {
        if rows.users.contains_key(&uid) {
            let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
            let view = View {
                p: policy,
                rows,
                viewer,
                domain_root: call.ctx.domain_root_account.id,
                origin: &call.origin,
            };
            let mut ud = view
                .user_display_json(uid, ctx.course().map(|c| c.id), &[])
                .map_err(|Unported(why)| Fallback(why))?;
            if let PageContext::Group(g) = ctx {
                ud.insert(
                    "html_url".into(),
                    Value::String(format!("{}/groups/{}/users/{uid}", call.origin, g.id)),
                );
            }
            h.insert("edited_by".into(), Value::Object(ud));
        }
    }
    Ok(Value::Object(h))
}

/// Loads `canvas_serializers::Rows` for the user IDs needed by `user_display_json`.
pub(crate) async fn load_serializer_rows(
    call: &Call,
    ctx: &PageContext,
    user_ids: Vec<i64>,
) -> Result<Rows, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let need = Need {
        course: ctx.course().map(|c| c.id),
        users: user_ids,
        ..Need::default()
    };
    Ok(Rows::load(pool, &need, call.ctx.domain_root_account.id).await?)
}

/// Checks if the context's account has a custom brand config attached.
pub(crate) async fn has_mobile_brand_overrides(
    call: &Call,
    ctx: &PageContext,
) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    Ok(canvas_db::pages_store::account_has_brand_config(pool, ctx.root_account_id()).await?)
}

pub(crate) fn opt_str(s: Option<&str>) -> Value {
    s.map_or(Value::Null, |v| Value::String(v.to_string()))
}

pub(crate) fn opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(iso8601(dt)))
}

pub(crate) fn lookup_map(rows: Vec<(i64, String)>) -> HashMap<i64, String> {
    rows.into_iter().collect()
}

/// Percent-encodes a URL path segment matching Rails `ActionDispatch::Journey::Router::Utils.escape_segment`.
pub(crate) fn escape_url_segment(seg: &str) -> String {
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
