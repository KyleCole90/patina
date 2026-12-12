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
use canvas_serializers::{Need, Rows, View};
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::{PageContext, iso8601};
use crate::api::{Call, Fallback};

/// Port of `process_incoming_html_content(body)` + `CanvasSanitize::SANITIZE`.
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
    let s = crate::user_content::process_incoming(req, s).await?;
    let cleaned = crate::user_content::sanitize(&s)?;
    Ok(Some(cleaned))
}

#[derive(Clone, Debug)]
pub(crate) struct PageJsonOpts {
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
pub(crate) async fn resolve_page_body(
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
pub(crate) fn stored_json(raw: &str) -> Result<Value, Fallback> {
    serde_json::from_str(raw).map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))
}

fn block_editor_viewer_iframe_html(id: i64) -> String {
    format!(
        "    <style>\n      html, body {{\n        margin: 0;\n        padding: 0;\n        width: 100%;\n        height: 100%;\n        overflow: hidden;\n      }}\n      iframe.block_editor_view {{\n        height: 100%;\n      }}\n    </style>\n    <iframe class='block_editor_view' src='/block_editors/{id}' />\n"
    )
}

/// Decoded fields from a `versions.yaml` document for a `WikiPage`.
#[derive(Clone, Debug)]
pub(crate) struct VersionModel {
    pub has_context: bool,
    pub title: Option<String>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub user_id: Option<i64>,
    pub revised_at: Option<NaiveDateTime>,
}

/// SimplyVersioned::Version#model assigns YAML attributes through the
/// Active Record column types. Older versions can predate a column's type.
pub(super) fn decode_version_yaml(
    raw: Option<&str>,
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
) -> Result<VersionModel, Fallback> {
    let raw = raw.ok_or_else(|| Fallback::raised("TypeError", "no implicit conversion of nil into String".into()))?;
    let val = crate::api::raised::yaml(raw)?;
    if !matches!(val, YVal::Hash(_) | YVal::HashWithIndifferentAccess(_) | YVal::Array(_)) {
        let receiver = match &val {
            YVal::Bool(b) => b.to_string(),
            YVal::Nil => "nil".into(),
            other => format!("an instance of {}", super::html::ruby_class(other)),
        };
        return Err(Fallback::raised("NoMethodError", format!("undefined method 'each' for {receiver}")));
    }
    // columns_hash has string keys, so symbol keys don't assign attributes.
    let field = |name: &str| val.as_hash()?.iter().find_map(|(k, v)| {
        matches!(k, YVal::Str(s) if s == name).then_some(v)
    });
    let text = |name| match field(name) {
        None | Some(YVal::Nil) => Ok(None),
        Some(YVal::Bool(b)) => Ok(Some(if *b { "t" } else { "f" }.to_owned())),
        Some(v) => yaml_string(v).map(Some),
    };
    let user_id = match field("user_id") {
        Some(YVal::Int(n)) => Some(*n),
        Some(YVal::Float(n)) => Some(*n as i64),
        Some(YVal::Bool(b)) => Some(i64::from(*b)),
        Some(YVal::Str(s)) if !s.trim().is_empty() => Some(crate::api::paginate::ruby_to_i(s)),
        _ => None,
    };
    let revised_at = match field("revised_at") {
        Some(YVal::Str(s)) => crate::time_parse::try_parse(zone, s, now)?,
        Some(YVal::Date(d)) => chrono::NaiveDate::from_ymd_opt(d.year, d.month.into(), d.day.into())
            .map(|d| zone.beginning_of_day_utc(d)),
        Some(v) => yaml_to_naive_utc(v),
        None => None,
    };
    let has_context = field("context_id").is_some_and(|v| !matches!(v, YVal::Nil))
        && field("context_type").is_some_and(|v| !matches!(v, YVal::Nil));
    Ok(VersionModel { has_context, title: text("title")?, body: text("body")?, url: text("url")?, user_id, revised_at })
}

pub(super) fn yaml_string(v: &YVal) -> Result<String, Fallback> {
    use crate::api::raised;
    match v {
        YVal::Array(_) | YVal::Hash(_) | YVal::HashWithIndifferentAccess(_) => {
            let mut obj = Map::new();
            obj.insert("value".into(), raised::yaml_json_utc(v)?);
            let params = crate::api::Params::default().with_json(obj);
            Ok(params.value("value").expect("inserted value").ruby_to_s())
        }
        YVal::Binary(b) => Ok(String::from_utf8_lossy(b).into_owned()),
        YVal::Time(_) | YVal::DateTime(_) | YVal::Object { .. } | YVal::BigDecimal(_) =>
            Ok(raised::yaml_json_utc(v)?.as_str().unwrap_or_default().to_owned()),
        _ => raised::yaml_key(v),
    }
}

fn yaml_to_naive_utc(v: &YVal) -> Option<NaiveDateTime> {
    let t = match v {
        YVal::Time(t) | YVal::DateTime(t) => *t,
        YVal::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            let (_, utc) = ivars.iter().find(|(k, _)| matches!(k, YVal::Str(s) if s == "utc"))?;
            return yaml_to_naive_utc(utc);
        }
        _ => return None,
    };
    chrono::NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())?
        .and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec)?
        .checked_sub_signed(chrono::Duration::seconds(t.utc_offset.into()))
}

/// `simply_versioned_create_version` for a saved page: its attributes except
/// `SIMPLY_VERSIONED_EXCLUDE_FIELDS`, then its `attachment_associations` as the
/// save left them (`LinkedAttachmentHandler`'s after_save runs first), Psych
/// anchors and times in `Time.zone`. A new record's `created_at` and
/// `updated_at` are one `Time`.
pub(crate) async fn page_version_yaml(
    conn: &mut canvas_db::PgConnection,
    page: &WikiPageRow,
    new_record: bool,
    leading: &[&str],
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<String, Fallback> {
    use canvas_db::assignment_versions::{RowAttrs, attachment_association_rows, yaml_time};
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
        ("todo_date", t(page.todo_date)),
        ("context_id", YVal::Int(page.context_id)),
        ("context_type", YVal::Str(page.context_type.clone())),
        ("root_account_id", i(page.root_account_id)),
        ("publish_at", t(page.publish_at)),
        ("current_lookup_id", i(page.current_lookup_id)),
        ("unlock_at", t(page.unlock_at)),
        ("lock_at", t(page.lock_at)),
        ("only_visible_to_overrides", YVal::Bool(page.only_visible_to_overrides)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let assocs = attachment_association_rows(&mut *conn, "WikiPage", page.id).await?;
    let mut row = RowAttrs::from_parts("wiki_pages", page.id, attrs, Some(assocs));
    if !zone.is_utc() {
        row.in_zone(&zone.iana, |t| zone.utc_to_local(t));
    }
    Ok(if new_record { row.new_record_version_yaml() } else { row.version_yaml(leading) })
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
    // `api_user_content(page.body, location: page.asset_string)`, rewritten by the caller
    body: Option<String>,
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
                .user_display_json(uid, ctx.course().filter(|_| model.has_context).map(|c| c.id), &[])
                .map_err(Fallback::from)?;
            if model.has_context && let PageContext::Group(g) = ctx {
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


