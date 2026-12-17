//! `AbstractAssignment#update_line_items` for an assignment update: the
//! primary line item follows title, points and dates, and a 1.3 tool's
//! primary resource link takes the tag's custom params, url and title.
//! Planned before any write, applied after the assignment saves.

use canvas_db::PgPool;
use canvas_db::lti13_resource_links as rows;
use chrono::NaiveDateTime;
use serde_json::Value;

use crate::api::{Fallback, Param};

/// The assignment's new values a line item copies.
pub struct LineItemFields<'a> {
    pub label: &'a str,
    pub score_maximum: f64,
    pub start: Option<crate::time_parse::WideTime>,
    pub end: Option<crate::time_parse::WideTime>,
}

pub struct Update {
    pub line_item: Option<rows::LineItem>,
    pub line_item_meta: Option<(i64, Option<String>, Option<String>)>,
    pub link: Option<LinkUpdate>,
}

pub enum PlanError {
    InvalidCustomParams,
    Fb(Fallback),
}

impl From<Fallback> for PlanError {
    fn from(f: Fallback) -> Self {
        PlanError::Fb(f)
    }
}

impl From<canvas_db::Error> for PlanError {
    fn from(e: canvas_db::Error) -> Self {
        PlanError::Fb(e.into())
    }
}

pub struct LinkUpdate {
    pub id: i64,
    pub custom: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
}

/// `custom_params.presence&.to_unsafe_h || {}` through
/// `Lti::DeepLinkingUtil.validate_custom_params`, when
/// `custom_params_valid?`; `None` when Rails answers 400.
pub fn custom_json(v: &Param) -> Option<Value> {
    match v {
        Param::Null => Some(Value::Object(Default::default())),
        Param::Str(s) if s.trim().is_empty() => Some(Value::Object(Default::default())),
        Param::Hash(m) => {
            let ok = m.values().all(|v| matches!(v, Param::Str(_) | Param::Num(_) | Param::Bool(_) | Param::Null));
            ok.then(|| v.to_json())
        }
        _ => None,
    }
}

pub async fn plan_update(
    pool: &PgPool,
    asg_id: i64,
    attrs: Option<&Param>,
    tool_1_3: bool,
    changed: Option<LineItemFields<'_>>,
) -> Result<Option<Update>, PlanError> {
    let mut line_item = None;
    let mut line_item_meta = None;
    if let Some(f) = changed {
        // `line_items.find(&:assignment_line_item?)`: the first by created_at
        if let Some(mut li) = rows::assignment_line_item(pool, asg_id).await? {
            let mut res_id: Option<String> = None;
            let mut tag: Option<String> = None;
            if let Some(Param::Hash(h)) = attrs.and_then(|a| a.get("line_item")) {
                res_id = h
                    .get("resourceId")
                    .or_else(|| h.get("resource_id"))
                    .and_then(Param::text)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                tag = h
                    .get("tag")
                    .and_then(Param::text)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            let next = rows::LineItem {
                label: f.label.to_string(),
                score_maximum: f.score_maximum,
                start_date_time: f.start,
                end_date_time: f.end,
                ..li.clone()
            };
            if next != li {
                li = next;
                line_item = Some(li.clone());
            }
            if res_id.is_some() || tag.is_some() {
                line_item_meta = Some((li.id, res_id, tag));
            }
        }
    }
    let link = if tool_1_3 && rows::assignment_has_links(pool, asg_id).await? {
        plan_link(pool, asg_id, attrs).await?
    } else {
        None
    };
    Ok((line_item.is_some() || line_item_meta.is_some() || link.is_some()).then_some(Update {
        line_item,
        line_item_meta,
        link,
    }))
}

pub async fn plan_link(pool: &PgPool, asg_id: i64, attrs: Option<&Param>) -> Result<Option<LinkUpdate>, PlanError> {
    let Some(Param::Hash(attrs)) = attrs else { return Ok(None) };
    // `.presence`
    let present = |k: &str| attrs.get(k).and_then(Param::text).filter(|s| !s.trim().is_empty()).map(str::to_string);
    let custom = match attrs.get("custom_params") {
        None => None,
        Some(v) => Some(custom_json(v).ok_or(PlanError::InvalidCustomParams)?),
    };
    let (url, title) = (present("url"), present("title"));
    if custom.is_none() && url.is_none() && title.is_none() {
        return Ok(None);
    }
    let Some(link) = rows::primary_link(pool, asg_id).await? else {
        // `primary_resource_link` is nil: Rails raises NoMethodError
        let method = if custom.is_some() { "custom" } else { "update!" };
        return Err(PlanError::Fb(Fallback::nil_method(method)));
    };
    // `custom` is assigned only when it differs; AR saves only changed columns
    let stored: Option<Value> = link.custom.as_deref().and_then(|t| serde_json::from_str(t).ok());
    let custom = custom.filter(|c| stored.as_ref() != Some(c)).map(|c| c.to_string());
    let url = url.filter(|u| link.url.as_deref() != Some(u.as_str()));
    let title = title.filter(|t| link.title.as_deref() != Some(t.as_str()));
    if custom.is_none() && url.is_none() && title.is_none() {
        return Ok(None);
    }
    Ok(Some(LinkUpdate { id: link.id, custom, url, title }))
}

pub async fn apply(pool: &PgPool, u: &Update, now: NaiveDateTime) -> Result<(), Fallback> {
    if let Some(li) = &u.line_item {
        rows::update_line_item(pool, li, now).await?;
    }
    if let Some((id, res_id, tag)) = &u.line_item_meta {
        canvas_db::assignments_store::update_line_item_meta(
            pool,
            *id,
            res_id.as_deref().map(Some),
            tag.as_deref().map(Some),
            now,
        )
        .await?;
    }
    if let Some(l) = &u.link {
        rows::update_link(pool, l.id, l.custom.as_deref(), l.url.as_deref(), l.title.as_deref(), now).await?;
    }
    Ok(())
}
