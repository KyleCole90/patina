//! JSON serialization (`wiki_page_json`, `wiki_page_revision_json`),
//! Psych YAML version codec (`simply_versioned`), and conservative
//! user-content HTML checks.

pub use canvas_web_core::routes::pages::json::*;
use std::collections::HashMap;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::pages_store::{BlockEditorRow, VersionRow, WikiPageRow, WikiRow};
use canvas_policy::Policy;
use canvas_serializers::{Need, Rows, View};
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::PageContext;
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

/// Decoded fields from a `versions.yaml` document for a `WikiPage`.
#[derive(Clone, Debug)]
pub(crate) struct VersionModel {
    pub has_context: bool,
    pub title: Option<String>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub user_id: Option<i64>,
    pub revised_at: Option<crate::time_parse::WideTime>,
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
        Some(YVal::Str(s)) => crate::time_parse::zone_parse(zone, s, now).ok().flatten(),
        Some(YVal::Date(d)) => chrono::NaiveDate::from_ymd_opt(d.year, d.month.into(), d.day.into())
            .map(|d| zone.beginning_of_day_utc(d).into()),
        Some(v) => yaml_to_naive_utc(v).map(Into::into),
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

/// Encodes a `WikiPageRow` into `SimplyVersioned::Version#yaml` format
/// (matching `attributes.except("workflow_state", "editing_roles", "notify_of_update")`).
pub(crate) fn encode_version_yaml(page: &WikiPageRow) -> String {
    encode_version_yaml_in(page, &crate::routes::calendar::tz::CalTz::utc())
}

/// [`encode_version_yaml`] with its times in `Time.zone`.
pub(crate) fn encode_version_yaml_in(page: &WikiPageRow, zone: &crate::routes::calendar::tz::CalTz) -> String {
    let naive_time = |dt: NaiveDateTime| naive_to_time_with_zone(dt, zone);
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
        Some(dt) => naive_time(dt),
        None => YVal::Nil,
    };
    let pairs = vec![
        (YVal::Str("id".into()), YVal::Int(page.id)),
        (YVal::Str("wiki_id".into()), YVal::Int(page.wiki_id)),
        (YVal::Str("title".into()), s(&page.title)),
        (YVal::Str("body".into()), s(&page.body)),
        (YVal::Str("user_id".into()), i(page.user_id)),
        (YVal::Str("created_at".into()), naive_time(page.created_at)),
        (YVal::Str("updated_at".into()), naive_time(page.updated_at)),
        (YVal::Str("url".into()), s(&page.url)),
        (YVal::Str("protected_editing".into()), b(page.protected_editing)),
        (YVal::Str("revised_at".into()), tz(page.revised_at)),
        (YVal::Str("could_be_locked".into()), b(page.could_be_locked)),
        (YVal::Str("cloned_item_id".into()), i(page.cloned_item_id)),
        (YVal::Str("migration_id".into()), s(&page.migration_id)),
        (YVal::Str("assignment_id".into()), i(page.assignment_id)),
        (YVal::Str("old_assignment_id".into()), i(page.old_assignment_id)),
        (YVal::Str("todo_date".into()), page.todo_date.map_or(YVal::Nil, |dt| naive_to_time_with_zone(dt, zone))),
        (YVal::Str("context_id".into()), YVal::Int(page.context_id)),
        (YVal::Str("context_type".into()), YVal::Str(page.context_type.clone())),
        (YVal::Str("root_account_id".into()), i(page.root_account_id)),
        (YVal::Str("publish_at".into()), page.publish_at.map_or(YVal::Nil, |dt| naive_to_time_with_zone(dt, zone))),
        (YVal::Str("current_lookup_id".into()), i(page.current_lookup_id)),
        (YVal::Str("unlock_at".into()), page.unlock_at.map_or(YVal::Nil, |dt| naive_to_time_with_zone(dt, zone))),
        (YVal::Str("lock_at".into()), page.lock_at.map_or(YVal::Nil, |dt| naive_to_time_with_zone(dt, zone))),
        (
            YVal::Str("only_visible_to_overrides".into()),
            YVal::Bool(page.only_visible_to_overrides),
        ),
        (YVal::Str("attachment_associations".into()), YVal::Array(vec![])),
    ];
    yaml::encode(&YVal::Hash(pairs))
}

fn naive_to_time_with_zone(instant: impl Into<crate::time_parse::WideTime>, zone: &crate::routes::calendar::tz::CalTz) -> YVal {
    let instant = instant.into();
    let dt = instant.representative;
    let time = |dt: NaiveDateTime| yaml::Time {
        year: instant.with_clock(dt).year as i32,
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
    h.insert("updated_at".into(), json!(model.revised_at.map(|t| t.utc_iso())));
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

pub(crate) fn lookup_map(rows: Vec<(i64, String)>) -> HashMap<i64, String> {
    rows.into_iter().collect()
}


