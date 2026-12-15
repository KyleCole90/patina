//! Api::V1::Assignment#sync_asset_processors. An omitted collection keeps
//! existing processors, an empty list removes them. Leaving a supported
//! submission type always removes the processors and their reports.
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignments_store as store;
use serde_json::{Value, json};

use crate::Source;
use crate::api::{Call, Fallback, Param, find::where_id};

pub(super) struct Plan {
    keep: Vec<i64>,
    create: Vec<Value>,
}

impl Plan {
    pub(super) async fn apply(self, call: &Call, assignment: i64) -> Result<(), Fallback> {
        store::sync_assignment_processors(
            call.ctx.app.db.default_pool(),
            assignment,
            &self.keep,
            &Value::Array(self.create).to_string(),
            call.ctx.clock.now_naive(),
        )
        .await?;
        Ok(())
    }
}

pub(super) async fn plan(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    old: Option<&str>,
    new: Option<&[String]>,
    items: Option<&Param>,
) -> Result<Result<Option<Plan>, Response>, Fallback> {
    let root = canvas_db::feature_flags::ContextRef::Account(course.root_account_id);
    let items = items.filter(|v| !matches!(v, Param::Null));
    if (items.is_none() && (old.is_none() || new.is_none()))
        || !super::context_feature_enabled(call, root, "lti_asset_processor").await?
    {
        return Ok(Ok(None));
    }
    let before = old.unwrap_or_default();
    let after = new
        .map(|s| s.join(","))
        .unwrap_or_else(|| before.to_owned());
    let discussions = (before == "discussion_topic" || after == "discussion_topic")
        && super::context_feature_enabled(call, root, "lti_asset_processor_discussions").await?;
    let capable = |types: &str| {
        types
            .split(',')
            .any(|s| matches!(s, "online_upload" | "online_text_entry"))
            || (discussions && types == "discussion_topic")
    };
    let mut plan = Plan {
        keep: vec![],
        create: vec![],
    };
    if !capable(&after) {
        return Ok(Ok(capable(before).then_some(plan)));
    }
    let Some(items) = items else {
        return Ok(Ok(None));
    };
    let Param::List(items) = items else {
        return Err(Fallback::raised(
            "NoMethodError",
            format!(
                "undefined method 'filter_map' for {}",
                crate::api::raised::receiver(items)
            ),
        ));
    };
    let pool = call.ctx.app.db.default_pool();
    for item in items {
        if let Some(id) = item
            .get("existing_id")
            .and_then(Param::text)
            .and_then(where_id)
        {
            plan.keep.push(id);
        }
        let Some(content) = item
            .get("new_content_item")
            .filter(|v| !matches!(v, Param::Null | Param::Bool(false)))
        else {
            continue;
        };
        if !matches!(
            call.ctx.login.as_ref().map(|l| &l.source),
            Some(Source::Session)
        ) {
            return Ok(Err(call.enc.render(StatusCode::FORBIDDEN, json!({
                "status": "forbidden", "message": "Asset processors can only be created via the LTI Deep Linking flow. "
            }))));
        }
        let Some(id) = content
            .get("context_external_tool_id")
            .and_then(Param::text)
            .and_then(where_id)
        else {
            continue;
        };
        let course_row = canvas_db::modules_rows::find_course(pool, course.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let controls =
            super::context_feature_enabled(call, root, "lti_registrations_next").await?;
        let Some(tool) = crate::routes::lti::tool_finder::course_tag_tool(
            pool,
            &course_row,
            None,
            Some(id),
            controls,
        )
        .await?
        else {
            continue;
        };
        let mut attrs = json!({"context_external_tool_id": tool.id});
        for k in ["url", "title", "text"] {
            if let Some(text) = content.get(k).and_then(Param::text) {
                attrs[k] = json!(text);
            }
        }
        for k in ["custom", "icon", "iframe", "window", "report"] {
            if let Some(v) = content.get(k).filter(|v| !v.blank()) {
                let Some(value) = settings(k, v.to_json()) else {
                    let msg =
                        "The document processing app is invalid. Please contact the tool provider";
                    return Ok(Err(call.enc.render(
                        StatusCode::BAD_REQUEST,
                        json!({"errors":{"asset_processors":[{
                            "attribute": "asset_processors", "message": msg, "type": msg
                        }]}}),
                    )));
                };
                attrs[k] = value;
            }
        }
        plan.create.push(attrs);
    }
    Ok(Ok(Some(plan)))
}

/// Schemas::Lti::AssetProcessor filters unknown keys and validates the
/// remaining fields without coercing strings to integers.
fn settings(kind: &str, mut value: Value) -> Option<Value> {
    let fields = value.as_object_mut()?;
    if kind == "custom" {
        return fields.values().all(Value::is_string).then_some(value);
    }
    fields.retain(|key, _| match key.as_str() {
        "height" | "width" => matches!(kind, "window" | "icon" | "iframe"),
        "windowFeatures" | "targetName" => kind == "window",
        "url" => matches!(kind, "icon" | "report"),
        "custom" => kind == "report",
        _ => false,
    });
    for (k, v) in fields {
        match k.as_str() {
            "height" | "width" => {
                v.as_u64()?;
            }
            "url" => {
                let limit = if kind == "icon" { 2048 } else { 4096 };
                if v.as_str()?.chars().count() > limit {
                    return None;
                }
            }
            "custom" => {
                settings("custom", v.take()).map(|valid| *v = valid)?;
            }
            _ => {
                v.as_str()?;
            }
        }
    }
    Some(value)
}
