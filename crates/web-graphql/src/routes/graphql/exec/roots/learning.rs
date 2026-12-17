//! LearningOutcome field resolvers for named roots and Relay nodes.
use super::super::super::ops_w12_outcomes::{LoadedCtx, find_ctx, load_ctx, manage, outcome_json};
use super::{GqlRequest, Op, Sel, Value, helpers, ops_reads, settings};
use crate::api::{Fallback, raised::db_err};
use crate::routes::outcomes_rubrics::common::{ContextObj, OutcomeCriterion};
use canvas_db::{graphql_inbox_outcomes as gio, graphql_reads, outcomes_rubrics_rows as rows};
use serde_json::{Map, json};

pub(super) fn supported(field: &Sel) -> bool {
    let pair = |kind: &str, key: &str| {
        field.args.len() == 2
            && field.args.iter().any(|(k, _)| k == kind)
            && field.args.iter().any(|(k, _)| k == key)
    };
    let simple = || field.children.iter().all(|c| !c.sub && c.args.is_empty());
    match field.name.as_str() {
        "ratings" => field.args.is_empty() && field.sub && simple(),
        "canArchive" => pair("contextType", "contextId") && !field.sub,
        "isImported" => pair("targetContextType", "targetContextId") && !field.sub,
        "friendlyDescription" => pair("contextType", "contextId") && field.sub && simple(),
        "alignments" => {
            pair("contextType", "contextId")
                && field.sub
                && field.children.iter().all(|c| {
                    c.args.is_empty()
                        && (if c.name == "quizItems" {
                            c.sub && c.children.iter().all(|q| !q.sub && q.args.is_empty())
                        } else {
                            !c.sub
                        })
                })
        }
        _ => !field.sub && field.args.is_empty(),
    }
}

async fn nested(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    row: &rows::LearningOutcomeRow,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let imported = field.name == "isImported";
    let arg = |name: &str| {
        let (_, v) = field.args.iter().find(|(k, _)| k == name)?;
        let val = super::argument(req, op, v)?;
        Some(helpers::id_text(&val))
    };
    let kind = arg(if imported {
        "targetContextType"
    } else {
        "contextType"
    })
    .unwrap_or_default();
    let raw = arg(if imported {
        "targetContextId"
    } else {
        "contextId"
    })
    .unwrap_or_default();
    if field.name == "canArchive" {
        return Ok(json!(
            row.context_type.as_deref() == Some(kind.as_str())
                && row.context_id == Some(crate::api::paginate::ruby_to_i(&raw))
        ));
    }
    let id = crate::api::find::where_id(&raw).unwrap_or(crate::api::find::NO_ROW);
    if imported {
        let mut normalized = kind.to_lowercase();
        if let Some(initial) = normalized.get_mut(..1) {
            initial.make_ascii_uppercase();
        }
        return Ok(json!(
            gio::imported_outcome_ids(pool, &normalized, id, &[row.id])
                .await
                .map_err(db_err)?
                .contains(&row.id)
        ));
    }
    if !matches!(kind.as_str(), "Course" | "Account") {
        return Ok(Value::Null);
    }
    let Some(ctx) = find_ctx(req, &kind, id).await? else {
        return Ok(Value::Null);
    };
    let (account, course) = match &ctx {
        ContextObj::Course(c) if c.workflow_state != "deleted" => (c.account_id, Some(c.id)),
        ContextObj::Account(a) if a.workflow_state != "deleted" => (a.id, None),
        _ => return Ok(Value::Null),
    };
    let (perm, can_manage) = manage(req, &ctx).await?;
    let root = ctx.root_account_id(req.call.ctx.domain_root_account.id);
    if !perm
        .account_feature_enabled(root, "improved_outcomes_management")
        .await?
    {
        return Ok(Value::Null);
    }
    if field.name == "alignments" {
        return if can_manage {
            ops_reads::outcome_alignments(req, &kind, id, root, row.id).await
        } else {
            Ok(Value::Null)
        };
    }
    if !perm
        .site_admin_feature_enabled("outcomes_friendly_description")
        .await?
    {
        return Ok(Value::Null);
    }
    let chain = rows::account_chain_ids(pool, account)
        .await
        .map_err(db_err)?;
    let mut by_id = gio::friendly_descriptions_with_id(pool, &chain, course, &[row.id])
        .await
        .map_err(db_err)?;
    let Some((key, _)) = by_id.remove(&row.id) else {
        return Ok(Value::Null);
    };
    let Some(desc) = graphql_reads::friendly_description(pool, key)
        .await
        .map_err(db_err)?
    else {
        return Ok(Value::Null);
    };
    Ok(
        json!({"__typename":"OutcomeFriendlyDescriptionType","_id":desc.id.to_string(),
        "id":helpers::encode_relay_id("OutcomeFriendlyDescriptionType",desc.id),
        "workflowState":desc.workflow_state,"description":desc.description,"contextId":desc.context_id.to_string(),
        "contextType":desc.context_type,"learningOutcomeId":row.id.to_string(),
        "createdAt":helpers::iso8601(desc.created_at),"updatedAt":helpers::iso8601(desc.updated_at)}),
    )
}

pub(super) async fn resolve(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = rows::outcomes_by_ids(pool, &[id])
        .await
        .map_err(db_err)?
        .pop()
    else {
        return Ok(Value::Null);
    };
    let LoadedCtx::Found(ctx) = load_ctx(req, row.context_type.as_deref(), row.context_id).await?
    else {
        return Ok(Value::Null);
    };
    let (perm, can_edit) = manage(req, &ctx).await?;
    let root = ctx.root_account_id(req.call.ctx.domain_root_account.id);
    let scales = !matches!(ctx, ContextObj::Global)
        && perm
            .account_feature_enabled(root, "account_level_mastery_scales")
            .await?;
    let mut base = outcome_json(&row, scales)?;
    base["id"] = json!(helpers::encode_relay_id("LearningOutcome", id));
    base["canEdit"] = json!(can_edit);
    base["createdAt"] = json!(helpers::iso8601(row.created_at));
    base["updatedAt"] = json!(helpers::iso8601(row.updated_at));
    base["contextType"] = json!(row.context_type);
    base["contextId"] = json!(row.context_id.map(|key| key.to_string()));
    base["vendorGuid"] = json!(row.vendor_guid);
    let mut result = Map::new();
    for child in field
        .children
        .iter()
        .filter(|c| super::applies(c, "LearningOutcome"))
    {
        let value = match child.name.as_str() {
            "assessed" => json!(
                rows::assessed_outcome_ids(pool, &[id], None)
                    .await
                    .map_err(db_err)?
                    .contains(&id)
            ),
            "ratings" if !scales => {
                let crit = OutcomeCriterion::from_yaml(row.data.as_deref())?;
                // Outcome ratings are embedded hashes with no database id.
                // A null LegacyID bubbles through the non-null list item.
                if !crit.ratings.is_empty()
                    && let Some(key) = child
                        .children
                        .iter()
                        .find(|c| c.name == "_id" && super::applies(c, "ProficiencyRating"))
                {
                    errors.push(json!({
                        "message":"Cannot return null for non-nullable field ProficiencyRating._id",
                        "locations":[{"line":key.pos.line,"column":key.pos.column}],
                        "path":[field.key,child.key,0,key.key]
                    }));
                    result.insert(child.key.clone(), Value::Null);
                    continue;
                }
                let ratings:Vec<_>=crit.ratings.iter().map(|rating|json!({"__typename":"ProficiencyRating",
                    "description":rating.description,"points":rating.points,"mastery":rating.mastery.unwrap_or(false),"color":rating.color})).collect();
                Value::Array(ratings)
            }
            "alignments" | "friendlyDescription" | "canArchive" | "isImported" => {
                nested(req, op, child, &row).await?
            }
            name => base[name].clone(),
        };
        result.insert(child.key.clone(), settings::select(child, &value));
    }
    Ok(Value::Object(result))
}
