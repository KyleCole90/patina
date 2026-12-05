//! JSON serialization (`wiki_page_json`, `wiki_page_revision_json`),
//! Psych YAML version codec (`simply_versioned`), and conservative
//! user-content HTML checks.

use std::collections::HashMap;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::pages_store::{BlockEditorRow, VersionRow, WikiPageRow, WikiRow};
use canvas_policy::ids::UserId;
use canvas_policy::wiki_page::WikiPageLockInfo;
use canvas_policy::Policy;
use canvas_serializers::locked_for::{ContextModuleLock, LockInfo, locked_json};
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
    // Plain text (no `<`, `>`, `&`, `\r`, `\u{a0}`) is preserved byte-for-byte by Nokogiri::HTML5.fragment
    if !s.contains(['<', '>', '&', '\r', '\u{a0}']) {
        return Ok(Some(s.to_string()));
    }
    if is_identity_html5_fragment(s) {
        return Ok(Some(s.to_string()));
    }
    Err(Fallback("api_user_content html rewrite"))
}

/// True iff `s` is a well-formed static HTML5 fragment using only non-URL, non-media,
/// non-embed tags that `Nokogiri::HTML5.fragment(s).to_html` and `Html::Content.rewrite_outgoing`
/// are guaranteed to return byte-for-byte unchanged.
pub(crate) fn is_identity_html5_fragment(s: &str) -> bool {
    if s.contains('\r') || s.contains('\u{a0}') {
        return false;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<&str> = Vec::new();

    while i < bytes.len() {
        if bytes[i] == b'<' {
            let start = i;
            let Some(rel_end) = s[i + 1..].find('>') else {
                return false;
            };
            let end = i + 1 + rel_end;
            let inside = &s[start + 1..end];
            if inside.is_empty()
                || inside.starts_with('!')
                || inside.starts_with('?')
                || inside.ends_with('/')
                || inside.contains('<')
            {
                return false;
            }
            if let Some(close_name) = inside.strip_prefix('/') {
                if close_name.is_empty()
                    || !close_name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                {
                    return false;
                }
                if stack.pop() != Some(close_name) {
                    return false;
                }
            } else {
                let (tag, attr_str) = match inside.find(' ') {
                    Some(sp) => (&inside[..sp], &inside[sp + 1..]),
                    None => (inside, ""),
                };
                if !is_safe_static_tag(tag) {
                    return false;
                }
                if !attr_str.is_empty() && !is_valid_static_attrs(attr_str) {
                    return false;
                }
                // Check HTML5 auto-close / implicit-tbody nesting rules.
                if let Some(&parent) = stack.last() {
                    if parent == "p" && is_p_closing_tag(tag) {
                        return false;
                    }
                    if parent == "table"
                        && !matches!(tag, "caption" | "thead" | "tbody" | "tfoot")
                    {
                        return false;
                    }
                    if matches!(parent, "thead" | "tbody" | "tfoot") && tag != "tr" {
                        return false;
                    }
                    if parent == "tr" && !matches!(tag, "th" | "td") {
                        return false;
                    }
                    if matches!(parent, "ul" | "ol") && tag != "li" {
                        return false;
                    }
                    if parent == "li" && tag == "li" {
                        return false;
                    }
                }
                if matches!(tag, "thead" | "tbody" | "tfoot" | "caption")
                    && stack.last() != Some(&"table")
                {
                    return false;
                }
                if tag == "tr"
                    && !matches!(stack.last(), Some(&"thead" | &"tbody" | &"tfoot"))
                {
                    return false;
                }
                if matches!(tag, "th" | "td") && stack.last() != Some(&"tr") {
                    return false;
                }
                if !matches!(tag, "br" | "hr") {
                    stack.push(tag);
                }
            }
            i = end + 1;
        } else {
            // Text node segment until next `<`
            let next_lt = s[i..].find('<').map(|d| i + d).unwrap_or(bytes.len());
            let text = &s[i..next_lt];
            if text.contains('>') {
                return false;
            }
            if !valid_text_entities(text) {
                return false;
            }
            // No non-whitespace text directly inside table/thead/tbody/tfoot/tr/ul/ol
            if let Some(&parent) = stack.last() {
                if matches!(parent, "table" | "thead" | "tbody" | "tfoot" | "tr")
                    && !text.bytes().all(|b| b.is_ascii_whitespace())
                {
                    return false;
                }
            }
            i = next_lt;
        }
    }

    stack.is_empty()
}

fn is_safe_static_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "span"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "strong"
            | "em"
            | "b"
            | "i"
            | "u"
            | "s"
            | "sub"
            | "sup"
            | "blockquote"
            | "code"
            | "br"
            | "hr"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "nav"
            | "main"
            | "aside"
            | "figure"
            | "figcaption"
            | "dl"
            | "dt"
            | "dd"
            | "abbr"
            | "cite"
            | "mark"
            | "small"
            | "del"
            | "ins"
            | "time"
            | "table"
            | "caption"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "th"
            | "td"
    )
}

fn is_p_closing_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "blockquote"
            | "pre"
            | "hr"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "nav"
            | "main"
            | "aside"
            | "figure"
            | "figcaption"
            | "dl"
            | "dt"
            | "dd"
    )
}

fn valid_text_entities(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &text[i..];
            if rest.starts_with("&amp;") {
                i += 5;
            } else if rest.starts_with("&lt;") || rest.starts_with("&gt;") {
                i += 4;
            } else if rest.starts_with("&nbsp;") {
                i += 6;
            } else {
                return false;
            }
        } else {
            i += 1;
        }
    }
    true
}

fn is_valid_static_attrs(rest: &str) -> bool {
    is_valid_attrs_impl(rest, false)
}

fn is_valid_attrs_impl(mut rest: &str, allow_src: bool) -> bool {
    let mut seen: Vec<&str> = Vec::new();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else {
            return false;
        };
        let name = &rest[..eq];
        if name.is_empty()
            || !name.as_bytes()[0].is_ascii_lowercase()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        {
            return false;
        }
        let disallowed = if allow_src {
            matches!(name, "href" | "srcset" | "data")
        } else {
            matches!(name, "href" | "src" | "srcset" | "data")
        };
        if disallowed || seen.contains(&name) {
            return false;
        }
        seen.push(name);
        let after_eq = &rest[eq + 1..];
        let Some(val_start) = after_eq.strip_prefix('"') else {
            return false;
        };
        let Some(q_end) = val_start.find('"') else {
            return false;
        };
        let val = &val_start[..q_end];
        if !valid_attr_entities(val) {
            return false;
        }
        let after_val = &val_start[q_end + 1..];
        if after_val.is_empty() {
            return true;
        }
        let Some(next) = after_val.strip_prefix(' ') else {
            return false;
        };
        if next.is_empty() || next.starts_with(' ') {
            return false;
        }
        rest = next;
    }
    false
}

fn valid_attr_entities(val: &str) -> bool {
    if val.contains(['<', '>', '\r', '\u{a0}']) {
        return false;
    }
    let bytes = val.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &val[i..];
            if rest.starts_with("&amp;") {
                i += 5;
            } else if rest.starts_with("&quot;") || rest.starts_with("&nbsp;") {
                i += 6;
            } else {
                return false;
            }
        } else {
            i += 1;
        }
    }
    true
}

/// Port of `process_incoming_html_content(body)` + `CanvasSanitize::SANITIZE`.
/// Falls back on `media_attachments_iframe` links, media comments, or when
/// `clean_canvas` returns `Unsupported`.
pub(crate) async fn safe_incoming_html(
    req: &crate::user_content::Req<'_>,
    body: Option<&str>,
) -> Result<Option<String>, Fallback> {
    let Some(s) = body else {
        return Ok(None);
    };
    if s.is_empty() {
        return Ok(Some(String::new()));
    }
    if s.contains('\0') {
        return Err(Fallback("process_incoming_html_content null byte"));
    }
    if s.to_ascii_lowercase().contains("media_attachments_iframe") {
        return Err(Fallback("process_incoming_html_content rewrite"));
    }
    let s = crate::user_content::process_incoming(req, s).await?;
    if !s.contains(['<', '>', '&']) {
        return Ok(Some(s));
    }
    let cleaned = canvas_a11y::sanitize::clean_canvas(&s)
        .map_err(|_| Fallback("CanvasSanitize html sanitization"))?;
    Ok(Some(cleaned))
}

#[derive(Clone, Debug)]
pub(crate) struct PageJsonOpts {
    pub include_body: bool,
    pub block_editor_flag: bool,
    pub block_content_editor_enabled: bool,
    pub permanent_page_links: bool,
    pub has_brand_overrides: bool,
    pub deep_check_if_needed: bool,
    /// When `Some`, overrides `safe_api_user_content(page.body)` with pre-rewritten HTML.
    pub rewritten_body: Option<Option<String>>,
    /// Extra `master_course_api_restriction_data` keys merged into `wiki_page_json`.
    pub master_course_data: Option<Map<String, Value>>,
}

/// `api_user_content(wiki_page.body, wiki_page.context, location: wiki_page.asset_string)`.
pub(crate) async fn resolve_page_body(
    req: &crate::user_content::Req<'_>,
    ctx_type: &str,
    ctx_id: i64,
    page_id: i64,
    viewer: Option<i64>,
    has_brand_overrides: bool,
    html: Option<&str>,
) -> Result<Option<String>, Fallback> {
    if let Ok(res) = safe_api_user_content(html, has_brand_overrides) {
        return Ok(res);
    }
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

/// Async `api_user_content` resolver for wiki page bodies: handles static HTML5 fragments,
/// plain `/files/:id` URLs, and `<iframe ... src="/media_attachments_iframe/:id?..." loading="lazy">`
/// embeds with exact `Addressable::URI` sorted query params + `UrlProxy` origin prefixing.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn resolve_api_user_content(
    pool: &canvas_db::PgPool,
    origin: &str,
    ctx_type: &str,
    ctx_id: i64,
    viewer: Option<i64>,
    is_file_admin: bool,
    no_verifiers: bool,
    disable_verifiers_flag: bool,
    file_assoc_flag: bool,
    has_brand_overrides: bool,
    html: Option<&str>,
) -> Result<Option<String>, Fallback> {
    if let Ok(res) = safe_api_user_content(html, has_brand_overrides) {
        return Ok(res);
    }
    let Some(s) = html else {
        return Ok(None);
    };
    if has_brand_overrides {
        return Err(Fallback("api_user_content brand overrides"));
    }
    if file_assoc_flag {
        return Err(Fallback("api_user_content file_association_access"));
    }
    // Pattern 1: plain single Canvas file URL (no HTML tags/entities/whitespace)
    if !s.contains(['<', '>', '&', ' ', '\t', '\n', '\r']) {
        if let Some(rewritten) = try_rewrite_single_file_url(
            pool,
            ctx_type,
            ctx_id,
            viewer,
            is_file_admin,
            no_verifiers || disable_verifiers_flag,
            s,
        )
        .await?
        {
            return Ok(Some(rewritten));
        }
    }
    // Pattern 2: full HTML5 fragment rewrite (`UserContent::HtmlRewriter` + `UrlProxy`)
    if !s.contains("instructure_inline_media_comment")
        && !s.contains("equation_image")
        && !s.contains("user_content")
        && !s.contains("media_comment_")
        && !s.contains("$CANVAS_")
        && !s.contains("$WIKI_")
        && !s.contains("data-mathml")
        && !s.contains("<script")
        && !s.contains("<style")
        && !s.contains("<svg")
        && !s.contains("<math")
    {
        if let Some(rewritten) = try_rewrite_html_fragment(
            pool,
            origin,
            ctx_type,
            ctx_id,
            viewer,
            is_file_admin,
            no_verifiers || disable_verifiers_flag,
            s,
        )
        .await?
        {
            return Ok(Some(rewritten));
        }
    }
    // Fall back with the original reason from `safe_api_user_content`
    safe_api_user_content(Some(s), has_brand_overrides)
}

#[allow(clippy::too_many_arguments)]
async fn try_rewrite_html_fragment(
    pool: &canvas_db::PgPool,
    origin: &str,
    ctx_type: &str,
    ctx_id: i64,
    viewer: Option<i64>,
    is_file_admin: bool,
    skip_verifier: bool,
    s: &str,
) -> Result<Option<String>, Fallback> {
    use canvas_a11y::user_content::{finish_api_user_content, prepare_api_user_content};
    let ctx_table = if ctx_type == "Course" {
        "courses"
    } else {
        "groups"
    };
    let Ok((stage1, file_matches)) = prepare_api_user_content(s, ctx_table, ctx_id) else {
        return Ok(None);
    };
    let mut replacements: HashMap<String, String> = HashMap::new();
    for m in &file_matches {
        if replacements.contains_key(&m.raw_match) {
            continue;
        }
        if let Some(h) = m.host.as_deref() {
            if h != origin {
                return Ok(None);
            }
        }
        let Some(att) = canvas_db::pages_store::find_attachment_for_rewrite(pool, m.obj_id).await?
        else {
            replacements.insert(m.raw_match.clone(), m.raw_match.replace("&amp;", "&"));
            continue;
        };
        if att.file_state == "deleted" {
            return Ok(None);
        }
        let can_access =
            is_file_admin || (att.context_type == "User" && Some(att.context_id) == viewer);
        if !can_access {
            return Ok(None);
        }
        let unescaped_rest = m.rest.replace("&amp;", "&");
        let (tail_path, raw_query) = match unescaped_rest.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (unescaped_rest.as_str(), None),
        };
        let mut qv: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        if let Some(q) = raw_query {
            for (k, v) in form_urlencoded::parse(q.as_bytes()) {
                qv.insert(k.into_owned(), v.into_owned());
            }
        }
        qv.remove("location");
        if !skip_verifier {
            if let Some(uuid) = att.uuid.as_deref() {
                qv.insert("verifier".to_string(), uuid.to_string());
            }
        }
        let host_prefix = m.host.as_deref().unwrap_or("");
        let ctx_prefix = match (m.context_type.as_deref(), m.context_id.as_deref()) {
            (Some(ct), Some(cid)) => format!("/{ct}/{cid}"),
            _ => String::new(),
        };
        let eff_id = if att.id != m.obj_id && tail_path.starts_with('/') {
            att.id
        } else {
            m.obj_id
        };
        let mut rebuilt = format!("{host_prefix}{ctx_prefix}/{}/{eff_id}{tail_path}", m.kind);
        if !qv.is_empty() {
            let mut ser = form_urlencoded::Serializer::new(String::new());
            for (k, v) in &qv {
                ser.append_pair(k, v);
            }
            rebuilt.push('?');
            rebuilt.push_str(&ser.finish());
        }
        replacements.insert(m.raw_match.clone(), rebuilt);
    }
    let Ok(out) = finish_api_user_content(&stage1, ctx_table, ctx_id, origin, &replacements) else {
        return Ok(None);
    };
    Ok(Some(out))
}

async fn try_rewrite_single_file_url(
    pool: &canvas_db::PgPool,
    ctx_type: &str,
    ctx_id: i64,
    viewer: Option<i64>,
    is_file_admin: bool,
    skip_verifier: bool,
    url: &str,
) -> Result<Option<String>, Fallback> {
    let (path, raw_query) = match url.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (url, None),
    };
    let expected_prefix = format!(
        "/{}/{ctx_id}",
        if ctx_type == "Course" { "courses" } else { "groups" }
    );
    let (prefix, rest) = if let Some(r) = path.strip_prefix(&expected_prefix) {
        (expected_prefix.as_str(), r)
    } else if path.starts_with("/users/") {
        let segs: Vec<&str> = path.split('/').collect();
        if segs.len() >= 5 && segs[3] == "files" {
            let p_end = "/users/".len() + segs[2].len();
            (&path[..p_end], &path[p_end..])
        } else {
            return Ok(None);
        }
    } else if path.starts_with("/media_attachments_iframe/") {
        ("", path)
    } else {
        return Ok(None);
    };

    let (kind, after_kind) = if let Some(r) = rest.strip_prefix("/files/") {
        ("files", r)
    } else if let Some(r) = rest.strip_prefix("/media_attachments_iframe/") {
        ("media_attachments_iframe", r)
    } else {
        return Ok(None);
    };
    let (raw_id, tail) = match after_kind.find('/') {
        Some(idx) => (&after_kind[..idx], &after_kind[idx..]),
        None => (after_kind, ""),
    };
    let Ok(att_id) = raw_id.parse::<i64>() else {
        return Ok(None);
    };
    let Some(att) = canvas_db::pages_store::find_attachment_for_rewrite(pool, att_id).await? else {
        return Ok(None);
    };
    if att.file_state == "deleted" {
        return Ok(None);
    }
    let can_access = is_file_admin
        || (att.context_type == "User" && Some(att.context_id) == viewer);
    if !can_access {
        return Ok(None);
    }

    let mut qv: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    if let Some(q) = raw_query {
        for (k, v) in form_urlencoded::parse(q.as_bytes()) {
            qv.insert(k.into_owned(), v.into_owned());
        }
    }
    qv.remove("location");
    if !skip_verifier {
        if let Some(uuid) = att.uuid.as_deref() {
            qv.insert("verifier".to_string(), uuid.to_string());
        }
    }
    let new_path = format!("{prefix}/{kind}/{}{tail}", att.id);
    if qv.is_empty() {
        Ok(Some(new_path))
    } else {
        let mut ser = form_urlencoded::Serializer::new(String::new());
        for (k, v) in &qv {
            ser.append_pair(k, v);
        }
        Ok(Some(format!("{new_path}?{}", ser.finish())))
    }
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

    // Check locked_for?(current_user, check_policies: true, deep_check_if_needed:)
    let lock_info: Option<LockInfo> = if let Some(wp) = policy.facts.wiki.wiki_pages.get(&page.id) {
        match policy.wiki_page_lock_info(wp, viewer.map(UserId), true, opts.deep_check_if_needed) {
            WikiPageLockInfo::Unlocked => None,
            WikiPageLockInfo::UnlockAt {
                asset_string,
                unlock_at,
            } => Some(LockInfo {
                asset_string,
                unlock_at: Some(unlock_at),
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
                lock_at: Some(lock_at),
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
                    unlock_at: module.unlock_at,
                }),
                manually_locked: None,
                missing_permission: None,
            }),
            WikiPageLockInfo::NeedsEvaluation => {
                return Err(Fallback("wiki_page locked_for deep_check needs eval"));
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
        Value::String(if page.id == 0 {
            format!("{}/{}/{}/pages", origin, ctx.path_prefix(), ctx.id())
        } else {
            format!(
                "{}/{}/{}/pages/{}",
                origin,
                ctx.path_prefix(),
                ctx.id(),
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
    .map_err(|Unported(why)| Fallback(why))?;

    if opts.include_body && lock_info.is_none() {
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
            let body = match opts.rewritten_body {
                Some(b) => b,
                None => safe_api_user_content(page.body.as_deref(), opts.has_brand_overrides)?,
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
    let val = crate::api::raised::yaml(raw)?;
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
    encode_version_yaml_in(page, &crate::routes::calendar::tz::CalTz::utc())
}

/// [`encode_version_yaml`] with its times in `Time.zone`.
pub(crate) fn encode_version_yaml_in(page: &WikiPageRow, zone: &crate::routes::calendar::tz::CalTz) -> String {
    let naive_to_time_with_zone = |dt: NaiveDateTime| naive_to_time_with_zone(dt, zone);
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

fn naive_to_time_with_zone(dt: NaiveDateTime, zone: &crate::routes::calendar::tz::CalTz) -> YVal {
    let time = |dt: NaiveDateTime| yaml::Time {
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
            (YVal::Str("utc".into()), YVal::Time(time(dt))),
            (
                YVal::Str("zone".into()),
                YVal::Object {
                    class: "ActiveSupport::TimeZone".into(),
                    ivars: vec![(YVal::Str("name".into()), YVal::Str(zone.iana.clone()))],
                },
            ),
            (YVal::Str("time".into()), YVal::Time(time(zone.utc_to_local(dt)))),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_html5_accepts_safe_fragments() {
        assert!(is_identity_html5_fragment("<p>Hello <strong>world</strong></p>"));
        assert!(is_identity_html5_fragment("<table><tbody><tr><td>1</td></tr></tbody></table>"));
        assert!(is_identity_html5_fragment("<p id=\"x\" class=\"a b\">A &amp; B&nbsp;C</p>"));
        assert!(is_identity_html5_fragment("<p>line1<br>line2</p>"));
    }

    #[test]
    fn identity_html5_rejects_mutating_fragments() {
        // Implicit tbody insertion
        assert!(!is_identity_html5_fragment("<table><tr><td>1</td></tr></table>"));
        // Auto-closing p inside p
        assert!(!is_identity_html5_fragment("<p>a<p>b</p></p>"));
        // Non-breaking space char gets converted to &nbsp;
        assert!(!is_identity_html5_fragment("<p>a\u{a0}b</p>"));
        // Links/images need URL rewriting
        assert!(!is_identity_html5_fragment("<a href=\"/courses/1/files/2\">f</a>"));
        assert!(!is_identity_html5_fragment("<img src=\"/x.png\">"));
        // Self-closing slash gets normalized
        assert!(!is_identity_html5_fragment("<br/>"));
    }

    #[test]
    fn valid_iframe_attrs_check() {
        let attrs = r#"style="width: 850px; height: 357px; display: inline-block;" title="Video player for lecture.mp4" data-media-type="video" src="/media_attachments_iframe/42?type=video&amp;embedded=true" loading="lazy" allowfullscreen="allowfullscreen" allow="fullscreen" data-media-id="test_media_id""#;
        assert!(is_valid_attrs_impl(attrs, true));
        assert!(!is_valid_attrs_impl(attrs, false));
        assert!(!is_valid_attrs_impl("src=\"/x\" allowfullscreen", true));
    }
}
