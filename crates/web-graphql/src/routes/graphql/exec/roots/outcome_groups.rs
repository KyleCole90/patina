//! Outcome group updates save attributes before resolving the new parent.
//! A failed move therefore leaves an otherwise valid edit in place.
use super::super::super::{
    ops_inbox_outcomes::{link_can_destroy, map_canvas_pg_locale},
    ops_w12_outcomes::{LoadedCtx, load_ctx, manage, val_errors_json},
};
use super::{
    GqlRequest, Op, Outcome, Sel, Value, helpers, outcomes, preferences::localized, settings,
};
use crate::{
    api::{Fallback, raised::db_err},
    user_content,
};
use canvas_db::{
    graphql_inbox_outcomes as gio,
    outcomes_rubrics_rows::{self as rows, LearningOutcomeGroupRow as Group},
    outcomes_rubrics_writes as writes,
};
use serde_json::{Map, json};
use std::collections::HashSet;

pub(super) fn supported(f: &Sel) -> bool {
    let args = |allowed: &[&str]| {
        f.args
            .iter()
            .all(|(name, _)| allowed.contains(&name.as_str()))
    };
    match f.name.as_str() {
        "parentOutcomeGroup" => f.sub && f.args.is_empty() && f.children.iter().all(supported),
        "outcomes" => {
            f.sub
                && args(&["first", "last", "after", "before", "filter", "searchQuery"])
                && f.children.iter().all(|c| {
                    c.args.is_empty()
                        && match c.name.as_str() {
                            "__typename" => !c.sub,
                            "pageInfo" => {
                                c.sub && c.children.iter().all(|k| !k.sub && k.args.is_empty())
                            }
                            "nodes" => c.sub && c.children.iter().all(super::learning::supported),
                            "edges" => {
                                c.sub
                                    && c.children.iter().all(|key| {
                                        key.args.is_empty()
                                            && match key.name.as_str() {
                                                "node" => {
                                                    key.sub
                                                        && key
                                                            .children
                                                            .iter()
                                                            .all(super::learning::supported)
                                                }
                                                "group" => {
                                                    key.sub && key.children.iter().all(supported)
                                                }
                                                _ => !key.sub,
                                            }
                                    })
                            }
                            _ => false,
                        }
                })
        }
        "outcomesCount" => !f.sub && args(&["searchQuery"]),
        "notImportedOutcomesCount" => !f.sub && args(&["targetGroupId"]),
        "childGroups" => {
            f.sub
                && args(&["first", "last", "after", "before"])
                && f.children.iter().all(|c| {
                    c.args.is_empty()
                        && match c.name.as_str() {
                            "nodes" => c.sub && c.children.iter().all(supported),
                            "edges" => {
                                c.sub
                                    && c.children.iter().all(|e| {
                                        e.args.is_empty()
                                            && if e.name == "node" {
                                                e.sub && e.children.iter().all(supported)
                                            } else {
                                                !e.sub
                                            }
                                    })
                            }
                            "pageInfo" => {
                                c.sub && c.children.iter().all(|e| !e.sub && e.args.is_empty())
                            }
                            "__typename" => !c.sub,
                            _ => false,
                        }
                })
        }
        _ => !f.sub && f.args.is_empty(),
    }
}

fn arg(req: &GqlRequest, op: &Op, field: &Sel, key: &str) -> Option<Value> {
    let (_, raw) = field.args.iter().find(|(k, _)| k == key)?;
    super::argument(req, op, raw)
}

async fn children(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    id: i64,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let list = gio::active_child_outcome_groups(pool, id)
        .await
        .map_err(db_err)?;
    let get = |key: &str| arg(req, op, field, key);
    let page = helpers::paginate_connection(
        &list,
        get("first").as_ref().and_then(Value::as_i64),
        get("after").as_ref().and_then(Value::as_str),
        get("last").as_ref().and_then(Value::as_i64),
        get("before").as_ref().and_then(Value::as_str),
        helpers::DEFAULT_MAX_PAGE_SIZE,
    );
    let info = json!({"__typename":"PageInfo","startCursor":page.start_cursor,"endCursor":page.end_cursor,
        "hasPreviousPage":page.has_previous_page,"hasNextPage":page.has_next_page});
    let mut data = Map::new();
    for child in &field.children {
        let value = match child.name.as_str() {
            "pageInfo" => settings::select(child, &info),
            "__typename" => json!("LearningOutcomeGroupConnection"),
            _ => {
                let mut items = Vec::new();
                for (index, row) in &page.edges {
                    let start = errors.len();
                    if child.name == "nodes" {
                        items.push(Box::pin(project(req, op, row, child, errors)).await?);
                    } else {
                        let mut edge = Map::new();
                        for k in &child.children {
                            let val = match k.name.as_str() {
                                "node" => Box::pin(project(req, op, row, k, errors)).await?,
                                "cursor" => json!(helpers::encode_cursor(*index)),
                                _ => json!("LearningOutcomeGroupEdge"),
                            };
                            edge.insert(k.key.clone(), val);
                        }
                        items.push(Value::Object(edge));
                    }
                    connection_errors(&mut errors[start..], field, child, items.len() - 1);
                }
                Value::Array(items)
            }
        };
        data.insert(child.key.clone(), value);
    }
    Ok(Value::Object(data))
}

async fn project(
    req: &GqlRequest,
    op: &Op,
    row: &Group,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let first_error = errors.len();
    let pool = req.call.ctx.app.db.default_pool();
    let mut data = Map::new();
    for child in field
        .children
        .iter()
        .filter(|c| super::applies(c, "LearningOutcomeGroup"))
    {
        let get = |key: &str| arg(req, op, child, key);
        let value = match child.name.as_str() {
            "__typename" => json!("LearningOutcomeGroup"),
            "_id" => json!(row.id.to_string()),
            "id" => json!(helpers::encode_relay_id("LearningOutcomeGroup", row.id)),
            "title" => json!(row.title),
            "description" => json!(row.description),
            "vendorGuid" => json!(row.vendor_guid),
            "contextId" => json!(row.context_id.map(|id| id.to_string())),
            "contextType" => json!(row.context_type),
            "canEdit" => match load_ctx(req, row.context_type.as_deref(), row.context_id).await? {
                LoadedCtx::Found(ctx) => json!(manage(req, &ctx).await?.1),
                LoadedCtx::Missing => json!(false),
            },
            "parentOutcomeGroup" => match row.learning_outcome_group_id {
                Some(id) => Box::pin(resolve(req, op, id, child, errors)).await?,
                None => Value::Null,
            },
            "childGroups" => children(req, op, child, row.id, errors).await?,
            "childGroupsCount" => json!(
                gio::active_child_outcome_groups(pool, row.id)
                    .await
                    .map_err(db_err)?
                    .len()
            ),
            "outcomes" | "outcomesCount" => {
                let ids = gio::recursive_outcome_group_ids(pool, row.id)
                    .await
                    .map_err(db_err)?;
                let search = get("searchQuery");
                let query = search.as_ref().and_then(Value::as_str);
                let tokens = if let Some(q) = query {
                    let root = row
                        .root_account_id
                        .unwrap_or(req.call.ctx.domain_root_account.id);
                    let locale = rows::find_account(pool, root)
                        .await
                        .map_err(db_err)?
                        .and_then(|a| a.default_locale);
                    let configs = gio::supported_pg_ts_configs(pool).await.map_err(db_err)?;
                    let lang = map_canvas_pg_locale(locale.as_deref().unwrap_or("en"))
                        .filter(|lang| configs.iter().any(|s| s == lang));
                    Some(
                        gio::tokenize_outcome_search(pool, lang, q)
                            .await
                            .map_err(db_err)?,
                    )
                } else {
                    None
                };
                let list = gio::search_group_outcomes(pool, &ids, query, tokens.as_deref())
                    .await
                    .map_err(db_err)?;
                if child.name == "outcomesCount" {
                    json!(list.len())
                } else {
                    links(req, op, child, row, list, errors).await?
                }
            }
            "notImportedOutcomesCount" => {
                let target = get("targetGroupId")
                    .and_then(|v| crate::api::find::where_id(&helpers::id_text(&v)));
                if let Some(id) = target
                    && gio::outcome_group_exists(pool, id).await.map_err(db_err)?
                {
                    let ids = gio::recursive_outcome_group_ids(pool, row.id)
                        .await
                        .map_err(db_err)?;
                    let other = gio::recursive_outcome_group_ids(pool, id)
                        .await
                        .map_err(db_err)?;
                    let source = gio::distinct_outcome_ids_in_groups(pool, &ids)
                        .await
                        .map_err(db_err)?;
                    let imported: HashSet<_> = gio::distinct_outcome_ids_in_groups(pool, &other)
                        .await
                        .map_err(db_err)?
                        .into_iter()
                        .collect();
                    json!(source.iter().filter(|key| !imported.contains(*key)).count())
                } else {
                    Value::Null
                }
            }
            _ => Value::Null,
        };
        data.insert(child.key.clone(), value);
    }
    for err in &mut errors[first_error..] {
        if let Some(path) = err["path"].as_array_mut() {
            path.insert(0, json!(field.key));
        }
    }
    Ok(Value::Object(data))
}

pub(super) async fn resolve(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = gio::find_outcome_group_by_id(pool, id)
        .await
        .map_err(db_err)?
    else {
        return Ok(Value::Null);
    };
    project(req, op, &row, field, errors).await
}

pub(super) async fn update(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    input: &Value,
    mut payload: Value,
) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let id = match outcomes::record_input(req, field, input, "LearningOutcomeGroup") {
        Ok(Some(id)) => id,
        Ok(None) => return localized(req, field, "Group not found").await,
        Err(response) => return response,
    };
    let Some(mut row) = rows::find_active_outcome_group_any(pool, id)
        .await
        .map_err(db_err)?
    else {
        return localized(req, field, "Group not found").await;
    };
    let LoadedCtx::Found(ctx) = load_ctx(req, row.context_type.as_deref(), row.context_id).await?
    else {
        return localized(req, field, "Insufficient permissions").await;
    };
    if !manage(req, &ctx).await?.1 {
        return localized(req, field, "Insufficient permissions").await;
    }
    let string = |key: &str, old: Option<&str>| match input.get(key) {
        Some(value) => value.as_str().map(str::to_owned),
        None => old.map(str::to_owned),
    };
    let title = string("title", Some(&row.title)).unwrap_or_default();
    let vendor = string("vendorGuid", row.vendor_guid.as_deref());
    let description = match input.get("description") {
        Some(value) => value.as_str().map(user_content::sanitize).transpose()?,
        None => row.description.clone(),
    };
    let mut errors = Vec::new();
    for (key, value, max) in [
        ("vendorGuid", vendor.as_deref(), 255),
        ("description", description.as_deref(), 65535),
        ("title", Some(title.as_str()), 255),
    ] {
        if let Some(s) = value
            && (key == "vendorGuid" || !s.trim().is_empty())
            && s.chars().count() > max
        {
            errors.push((
                Some(key),
                format!("is too long (maximum is {max} characters)"),
            ));
        }
    }
    if title.trim().is_empty() {
        errors.push((Some("title"), "can't be blank".to_string()));
    }
    let valid = errors.is_empty();
    if !valid {
        payload["errors"] = val_errors_json(&errors);
    } else {
        // Rails rolls the mutation back on an execution error. Validate
        // the destination before saving the attributes or attachments.
        let mut destination = row.learning_outcome_group_id;
        if !input["parentOutcomeGroupId"].is_null() {
            let pid = crate::api::find::where_id(&helpers::id_text(&input["parentOutcomeGroupId"]))
                .unwrap_or(crate::api::find::NO_ROW);
            let Some(parent) = rows::find_active_outcome_group(pool, pid, ctx.context_pair())
                .await
                .map_err(db_err)?
            else {
                return localized(req, field, "Parent group not found in this context").await;
            };
            let mut ancestor = Some(parent);
            let mut seen = HashSet::new();
            while let Some(group) = ancestor {
                if group.id == id {
                    return localized(req, field, "Could not update parent group").await;
                }
                if !seen.insert(group.id) {
                    break;
                }
                let Some(next) = group.learning_outcome_group_id else {
                    break;
                };
                ancestor = rows::find_active_outcome_group(pool, next, ctx.context_pair())
                    .await
                    .map_err(db_err)?;
            }
            destination = Some(pid);
        }
        let uc = user_content::Req::from(&req.call);
        let assoc = if row.description != description {
            let owner = user_content::Owner {
                class: "LearningOutcomeGroup",
                id: Some(id),
                context: ctx.context_pair(),
                root_account_id: row.root_account_id,
                concern: None,
            };
            Some(
                user_content::plan_associations(
                    &uc,
                    description.as_deref(),
                    &owner,
                    Some(req.user_id),
                )
                .await?,
            )
        } else {
            None
        };
        if row.title != title
            || row.description != description
            || row.vendor_guid != vendor
            || row.learning_outcome_group_id != destination
        {
            row = writes::update_outcome_group(
                pool,
                id,
                &title,
                description.as_deref(),
                vendor.as_deref(),
                destination,
                now,
            )
            .await
            .map_err(db_err)?;
            if let Some(plan) = assoc {
                plan.apply(&uc, id).await?;
            }
        }
    }
    if valid {
        let mut params = input.clone();
        params["id"] = json!(id.to_string());
        if !params["parentOutcomeGroupId"].is_null() {
            params["parentOutcomeGroupId"] =
                json!(helpers::id_text(&params["parentOutcomeGroupId"]));
        }
        super::audit::log(
            req,
            "UpdateLearningOutcomeGroup",
            &params,
            &[(
                row.root_account_id.unwrap_or(0),
                format!("learning_outcome_group_{id}"),
            )],
        )
        .await?;
    }
    let mut data = Map::new();
    let mut field_errors = Vec::new();
    for f in &op.root {
        let mut value = if f.name == "__typename" {
            json!("Mutation")
        } else {
            settings::select(f, &payload)
        };
        if valid {
            for item in f
                .children
                .iter()
                .filter(|k| k.name == "learningOutcomeGroup")
            {
                value[&item.key] = project(req, op, &row, item, &mut field_errors).await?;
            }
        }
        data.insert(f.key.clone(), value);
    }
    let mut body = json!({"data":data});
    if !field_errors.is_empty() {
        for error in &mut field_errors {
            if let Some(path) = error["path"].as_array_mut() {
                path.insert(0, json!(field.key));
            }
        }
        body["errors"] = Value::Array(field_errors);
    }
    Ok(req.call.json(body))
}

// ContentTagConnection returns ContentTag records as edges, bypassing
// GraphQL::Pagination::Connection::Edge and its cursor method.
fn cursor_error(id: i64) -> Fallback {
    Fallback::after_write(crate::after_write::RubyError {
        class: "RuntimeError",
        message: format!(
            r#"              Failed to implement BaseEdge.cursor, tried:

              - `Types::ContentTagType#cursor`, which did not exist
              - `ContentTag#cursor`, which did not exist
              - Looking up hash key `:cursor` or `"cursor"` on `#<ContentTag:0x{id:016x}>`, but it wasn't a Hash

              To implement this field, define one of the methods above (and check for typos), or supply a `fallback_value`.
"#
        ),
    })
}

async fn links(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    group: &Group,
    mut list: Vec<gio::SearchOutcomeLinkRow>,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let get = |key: &str| arg(req, op, field, key);
    let filter = get("filter");
    let mut can_edit = false;
    if let LoadedCtx::Found(ctx) =
        load_ctx(req, group.context_type.as_deref(), group.context_id).await?
    {
        let (perm, manage_links) = manage(req, &ctx).await?;
        can_edit = manage_links;
        let root = ctx.root_account_id(req.call.ctx.domain_root_account.id);
        if let Some(choice @ ("WITH_ALIGNMENTS" | "NO_ALIGNMENTS")) =
            filter.as_ref().and_then(Value::as_str)
            && let Some((kind, id)) = ctx.context_pair()
            && perm
                .account_feature_enabled(root, "improved_outcomes_management")
                .await?
        {
            let mut aligned: HashSet<_> =
                canvas_db::graphql_reads::aligned_outcome_ids(pool, kind, id)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect();
            if kind == "Course" {
                let external = super::ops_reads::external_alignments(req, id, root).await?;
                aligned.extend(
                    external
                        .iter()
                        .map(|(key, _)| crate::api::paginate::ruby_to_i(key)),
                );
            }
            list.retain(|r| aligned.contains(&r.outcome_id) == (choice == "WITH_ALIGNMENTS"));
        }
    }
    let page = helpers::paginate_connection(
        &list,
        get("first").as_ref().and_then(Value::as_i64),
        get("after").as_ref().and_then(Value::as_str),
        get("last").as_ref().and_then(Value::as_i64),
        get("before").as_ref().and_then(Value::as_str),
        helpers::DEFAULT_MAX_PAGE_SIZE,
    );
    let info = json!({"__typename":"PageInfo","startCursor":page.start_cursor,"endCursor":page.end_cursor,
        "hasPreviousPage":page.has_previous_page,"hasNextPage":page.has_next_page});
    let ids: Vec<_> = page.edges.iter().map(|(_, r)| r.outcome_id).collect();
    let counts = gio::active_outcome_link_counts(pool, &ids)
        .await
        .map_err(db_err)?;
    let alignments = gio::active_outcome_alignments(pool, &ids)
        .await
        .map_err(db_err)?;
    let mut data = Map::new();
    for child in &field.children {
        let value = match child.name.as_str() {
            "pageInfo" => settings::select(child, &info),
            "__typename" => json!("ContentTagConnection"),
            _ => {
                let mut items = Vec::new();
                for (_, row) in &page.edges {
                    let start = errors.len();
                    if child.name == "nodes" {
                        items.push(
                            super::learning::resolve(req, op, row.outcome_id, child, errors)
                                .await?,
                        );
                    } else {
                        let mut edge = Map::new();
                        for k in &child.children {
                            let val = match k.name.as_str() {
                                "node" => {
                                    super::learning::resolve(req, op, row.outcome_id, k, errors)
                                        .await?
                                }
                                "group" => {
                                    Box::pin(resolve(req, op, row.group_id, k, errors)).await?
                                }
                                "cursor" => return Err(cursor_error(row.tag_id)),
                                "canUnlink" => {
                                    json!(can_edit && link_can_destroy(row, &counts, &alignments))
                                }
                                "_id" => json!(row.tag_id.to_string()),
                                "id" => json!(helpers::encode_relay_id("ContentTag", row.tag_id)),
                                "createdAt" => json!(helpers::iso8601(row.tag_created_at)),
                                "updatedAt" => json!(helpers::iso8601(row.tag_updated_at)),
                                _ => json!("ContentTag"),
                            };
                            edge.insert(k.key.clone(), val);
                        }
                        items.push(Value::Object(edge));
                    }
                    connection_errors(&mut errors[start..], field, child, items.len() - 1);
                }
                Value::Array(items)
            }
        };
        data.insert(child.key.clone(), value);
    }
    Ok(Value::Object(data))
}

fn connection_errors(errors: &mut [Value], field: &Sel, child: &Sel, index: usize) {
    for err in errors {
        if let Some(path) = err["path"].as_array_mut() {
            if child.name == "nodes" {
                path.remove(0);
            }
            path.splice(0..0, [json!(field.key), json!(child.key), json!(index)]);
        }
    }
}
