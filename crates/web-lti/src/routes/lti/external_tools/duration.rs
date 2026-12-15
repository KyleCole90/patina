//! ContextExternalTool accepts nested EstimatedDuration attributes only
//! in a Horizon course. Check ownership before changing either model.
use super::{ContextKind, Env, Fallback, Param, db};

pub(super) enum Change {
    None,
    Remove(i64),
    Save { existing: Option<i64>, replace: bool, seconds: Option<f64> },
}

pub(super) async fn plan(e: &Env<'_>, ctx: &ContextKind, tool: Option<i64>) -> Result<Change, Fallback> {
    let ContextKind::Course(course) = ctx else { return Ok(Change::None) };
    let params = &e.call.params;
    let attr = "estimated_duration_attributes";
    let nested = match params.value("external_tool") {
        Some(Param::Hash(h)) => h.get(attr),
        _ => params.value(attr),
    };
    let Some(value) = nested else { return Ok(Change::None) };
    if !canvas_db::submissions_rows::course_horizon_course(e.pool, course.id).await?
        || !e.account_flag(course.account_id, "horizon_course_setting").await? {
        return Ok(Change::None);
    }
    let Param::Hash(attrs) = value else {
        return Err(Fallback::raised("ArgumentError", format!(
            "Hash expected for `estimated_duration` attributes, got {}", value.ruby_class())));
    };
    let existing = match tool {
        Some(id) => db::tool_duration_id(e.pool, id).await?,
        None => None,
    };
    let id = attrs.get("id").and_then(Param::text).filter(|s| !s.trim().is_empty());
    if let Some(raw) = id {
        if existing.is_none_or(|i| i.to_string() != raw) { return Err(Fallback::NOT_FOUND); }
    }
    if attrs.get("_destroy").and_then(Param::ar_bool).unwrap_or(false) {
        return Ok(match (id, existing) {
            (Some(_), Some(i)) => Change::Remove(i),
            _ => Change::None,
        });
    }
    let mut seconds = None;
    for (key, value) in attrs {
        let raw = value.text().unwrap_or("").trim();
        let minutes = match key.as_str() {
            "id" | "_destroy" => continue,
            "minutes" => raw,
            "duration" => raw.strip_prefix("PT").and_then(|v| v.strip_suffix('M')).unwrap_or_default(),
            _ => return Err(Fallback::raised("ActiveModel::UnknownAttributeError", format!(
                "unknown attribute '{key}' for EstimatedDuration. caused by undefined method '{key}=' for an instance of EstimatedDuration"))),
        };
        seconds = minutes.parse::<f64>().ok().map(|n| n * 60.0).filter(|n| n.is_finite());
    }
    if id.is_some() && !attrs.contains_key("minutes") && !attrs.contains_key("duration") {
        return Ok(Change::None);
    }
    Ok(Change::Save { existing, replace: id.is_none(), seconds })
}

impl Change {
    pub(super) async fn save(self, tx: &mut canvas_db::PgConnection, tool: i64, root: i64, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
        match self {
            Self::None => return Ok(()),
            Self::Remove(id) => canvas_db::pages_store::delete_wiki_page_estimated_duration(tx, id).await,
            Self::Save { existing, replace, seconds } => db::save_tool_duration(tx, existing, replace, tool, root, seconds, now).await,
        }.map_err(Fallback::after_write)
    }
}
