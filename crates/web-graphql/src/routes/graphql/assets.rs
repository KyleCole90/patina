//! Shared LTI asset fields selected by the assignment, discussion and grading documents.
use std::collections::HashMap;

use canvas_db::graphql_reads::{self, LtiAssetReportRow};
use serde_json::{Map, Value, json};

use super::{GqlRequest, helpers::iso8601};
use crate::api::{Fallback, raised::db_err};
use crate::routes::lti::settings;

fn typename(fields: &mut Map<String, Value>, include: bool, name: &str) {
    if include {
        fields.insert("__typename".into(), Value::String(name.into()));
    }
}

fn display_settings(raw: Option<&str>, window: bool, apollo: bool) -> Value {
    let Some(Value::Object(mut source)) = raw.and_then(|s| serde_json::from_str(s).ok()) else {
        return Value::Null;
    };
    let mut fields = Map::new();
    for key in ["width", "height"] {
        fields.insert(key.into(), source.remove(key).unwrap_or(Value::Null));
    }
    if window {
        for key in ["targetName", "windowFeatures"] {
            fields.insert(key.into(), source.remove(key).unwrap_or(Value::Null));
        }
    }
    typename(
        &mut fields,
        apollo,
        if window {
            "LtiAssetProcessorWindowSettings"
        } else {
            "LtiAssetProcessorIframe"
        },
    );
    Value::Object(fields)
}

/// Both the assignment and external tool are required foreign keys.
/// The label's placement is a literal in the query. Only the fallback
/// icon depends on the submission type (AssetProcessor#placement).
pub(super) async fn processors(
    req: &GqlRequest,
    assignment_ids: &[i64],
    apollo: bool,
    edit: bool,
) -> Result<HashMap<i64, Vec<Value>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let mut by_assignment = HashMap::<i64, Vec<Value>>::new();
    let rows = graphql_reads::lti_asset_processors_for_assignments(pool, assignment_ids)
        .await
        .map_err(db_err)?;
    if rows.is_empty() {
        return Ok(by_assignment);
    }
    let tool_ids: Vec<_> = rows.iter().map(|row| row.cet_id).collect();
    let tools = canvas_db::lti_rows::find_external_tools_by_ids(pool, &tool_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|t| (t.id, t))
        .collect::<HashMap<_, _>>();
    let lang = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    for row in rows {
        let Some(tool) = tools.get(&row.cet_id) else {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'extension_setting' for nil".into(),
            ));
        };
        let config = settings::parse_settings(tool.settings.as_deref())?;
        let placement = if row.discussion {
            "ActivityAssetProcessorContribution"
        } else {
            "ActivityAssetProcessor"
        };
        // ApplicationController.test_cluster? is false, so ContextExternalTool
        // does not apply environments overrides.
        let icon = row
            .icon_url
            .filter(|s| !s.trim().is_empty())
            .map(Value::String)
            .unwrap_or_else(|| {
                settings::extension_setting_prop(tool, &config, placement, "icon_url")
            });
        let mut et = Map::new();
        et.insert("_id".into(), Value::String(tool.id.to_string()));
        et.insert("name".into(), Value::String(tool.name.clone()));
        et.insert(
            "labelFor".into(),
            Value::String(settings::label_for(
                tool,
                &config,
                Some("ActivityAssetProcessor"),
                &lang,
            )),
        );
        typename(&mut et, apollo, "ExternalTool");
        let mut fields = Map::new();
        fields.insert("_id".into(), Value::String(row.id.to_string()));
        fields.insert("title".into(), json!(row.title));
        if edit {
            fields.insert("text".into(), json!(row.text));
            fields.insert("externalTool".into(), Value::Object(et));
            fields.insert("iconOrToolIconUrl".into(), icon);
            fields.insert(
                "iframe".into(),
                display_settings(row.iframe.as_deref(), false, apollo),
            );
            fields.insert(
                "window".into(),
                display_settings(row.window_settings.as_deref(), true, apollo),
            );
        } else {
            fields.insert("iconOrToolIconUrl".into(), icon);
            fields.insert("externalTool".into(), Value::Object(et));
        }
        typename(&mut fields, apollo, "LtiAssetProcessor");
        by_assignment
            .entry(row.assignment_id)
            .or_default()
            .push(Value::Object(fields));
    }
    Ok(by_assignment)
}

pub(super) fn processor_connection(nodes: Option<Vec<Value>>, apollo: bool) -> Value {
    let mut conn = Map::new();
    let mut nodes = nodes.unwrap_or_default();
    nodes.truncate(super::helpers::DEFAULT_MAX_PAGE_SIZE);
    conn.insert("nodes".into(), Value::Array(nodes));
    typename(&mut conn, apollo, "LtiAssetProcessorConnection");
    Value::Object(conn)
}

#[derive(Clone, Copy)]
pub(super) enum View {
    Course,
    Student,
    SpeedGrader,
}

/// SubmissionLtiAssetReportsLoader#raw_asset_reports. The DB scope
/// has already applied visible_to_owner and latest discussion versions.
/// A visible report on an older attempt still gives an empty connection.
pub(super) fn reports<'a>(
    rows: impl IntoIterator<Item = &'a LtiAssetReportRow>,
    for_student: bool,
    view: View,
    apollo: bool,
) -> Value {
    let latest = matches!(view, View::Course);
    let limit = if latest { 10 } else { 100 };
    let mut any_visible = false;
    let mut nodes = Vec::new();
    let mut more = false;
    for row in rows {
        any_visible = true;
        if for_student && row.processing_progress != "Processed" {
            continue;
        }
        if latest
            && row.discussion_entry_version_id.is_none()
            && row.submission_attempt != row.sub_attempt
        {
            let attached = row.attachment_id.is_some_and(|id| {
                row.sub_attachment_ids
                    .as_deref()
                    .unwrap_or_default()
                    .split(',')
                    .any(|s| s == id.to_string())
            });
            if !attached {
                continue;
            }
        }
        if nodes.len() == limit {
            more = true;
            break;
        }
        nodes.push(asset_report_json(row, view, apollo));
    }
    if for_student && !any_visible {
        return Value::Null;
    }
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    if !latest {
        let mut page = Map::new();
        page.insert("hasNextPage".into(), Value::Bool(more));
        typename(&mut page, apollo, "PageInfo");
        conn.insert("pageInfo".into(), Value::Object(page));
    }
    typename(&mut conn, apollo, "LtiAssetReportConnection");
    Value::Object(conn)
}

const REPORT_PROGRESSES: &[&str] = &[
    "Processed",
    "Processing",
    "Pending",
    "PendingManual",
    "Failed",
    "NotProcessed",
    "NotReady",
];

/// `LtiAssetReportType` for the `LtiAssetReportCommonFields` fragment.
fn asset_report_json(r: &LtiAssetReportRow, view: View, with_typename: bool) -> Value {
    let progress = r.processing_progress.as_str();
    let opt = |v: &Option<String>| v.clone().map(Value::String).unwrap_or(Value::Null);
    let mut asset = Map::new();
    asset.insert(
        "attachmentId".into(),
        r.attachment_id
            .map(|a| Value::String(a.to_string()))
            .unwrap_or(Value::Null),
    );
    asset.insert(
        "submissionAttempt".into(),
        r.submission_attempt
            .map(|a| json!(a))
            .unwrap_or(Value::Null),
    );
    let version = match (r.discussion_entry_version_id, r.dev_created_at) {
        (Some(id), Some(created)) => {
            let intro: String =
                crate::routes::discussions::llm_summary::strip_tags(r.dev_message.as_deref().unwrap_or_default())
                    .chars()
                    .take(301)
                    .collect();
            let mut dm = Map::new();
            dm.insert("_id".into(), Value::String(id.to_string()));
            dm.insert("messageIntro".into(), Value::String(intro));
            dm.insert("createdAt".into(), Value::String(iso8601(created)));
            typename(&mut dm, with_typename, "DiscussionEntryVersion");
            Value::Object(dm)
        }
        _ => Value::Null,
    };
    asset.insert("discussionEntryVersion".into(), version);
    // The common fragment selects __typename before the student fragment
    // merges attachmentName into this same object.
    if with_typename {
        asset.insert("__typename".into(), Value::String("LtiAsset".into()));
    }
    if !matches!(view, View::SpeedGrader) {
        asset.insert("attachmentName".into(), opt(&r.attachment_name));
    }
    let truncated = match r.result.as_deref() {
        Some(res) if !res.trim().is_empty() && res.chars().count() > 16 => Value::String(format!(
            "{}\u{2026}",
            res.chars().take(15).collect::<String>()
        )),
        _ => Value::Null,
    };
    let mut m = Map::new();
    m.insert("_id".into(), Value::String(r.id.to_string()));
    m.insert("comment".into(), opt(&r.comment));
    m.insert("errorCode".into(), opt(&r.error_code));
    m.insert("indicationAlt".into(), opt(&r.indication_alt));
    m.insert("indicationColor".into(), opt(&r.indication_color));
    m.insert(
        "launchUrlPath".into(),
        if progress == "Processed" {
            Value::String(format!(
                "/asset_processors/{}/reports/{}/launch",
                r.lti_asset_processor_id, r.id
            ))
        } else {
            Value::Null
        },
    );
    m.insert("priority".into(), json!(r.priority));
    m.insert(
        "processingProgress".into(),
        Value::String(
            if REPORT_PROGRESSES.contains(&progress) {
                progress
            } else {
                "NotReady"
            }
            .into(),
        ),
    );
    m.insert(
        "processorId".into(),
        Value::String(r.lti_asset_processor_id.to_string()),
    );
    m.insert(
        "resubmitAvailable".into(),
        Value::Bool(
            progress == "PendingManual"
                || (progress == "Failed"
                    && matches!(
                        r.error_code.as_deref(),
                        Some("EULA_NOT_ACCEPTED" | "DOWNLOAD_FAILED")
                    )),
        ),
    );
    m.insert("result".into(), opt(&r.result));
    m.insert("resultTruncated".into(), truncated);
    m.insert("title".into(), opt(&r.title));
    m.insert("asset".into(), Value::Object(asset));
    if with_typename {
        m.insert("__typename".into(), Value::String("LtiAssetReport".into()));
    }
    Value::Object(m)
}
