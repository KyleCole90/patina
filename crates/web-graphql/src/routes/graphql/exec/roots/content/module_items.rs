//! Tag-backed module content and per-viewer module progress.
use super::super::super::super::ops_batch3;
use super::{
    Fallback, GqlRequest, Map, Op, Sel, Value, applies, db_err, helpers, json, modules,
    ops_modules, project, reference, rows, settings,
};

pub(super) async fn content(
    req: &GqlRequest,
    op: &Op,
    tag: &modules::ContentTagRow,
    field: &Sel,
) -> Result<Value, Fallback> {
    let kind = ops_modules::content_type_name(tag.content_type.as_deref(), tag.content_id);
    let tag_backed = matches!(kind, "ExternalUrl" | "ModuleExternalTool" | "SubHeader");
    let id = if tag_backed {
        tag.id
    } else {
        tag.content_id.unwrap_or(tag.id)
    };
    let mut attrs = reference(kind, id);
    if tag_backed {
        attrs["url"] = json!(tag.url);
        attrs["newTab"] = json!(tag.new_tab);
        attrs["createdAt"] = json!(helpers::iso8601(tag.created_at));
        attrs["updatedAt"] = json!(helpers::iso8601(tag.updated_at));
        attrs["title"] = json!(tag.title);
        attrs["type"] = json!("ContentTag");
        attrs["published"] = json!(tag.active());
        attrs["canUnpublish"] = json!(true);
        attrs["canDuplicate"] = json!(false);
        attrs["canManageAssignTo"] = json!(false);
        attrs["graded"] = json!(false);
        attrs["isLockedByMasterCourse"] = json!(false);
    }
    // Filter before looking up even identity fields. An assignment and a
    // tag-backed URL can both expose _id, but only one fragment applies.
    let mut result = Map::new();
    for child in field.children.iter().filter(|c| applies(c, kind)) {
        let value = match child.name.as_str() {
            "modules" => match tag.context_module_id {
                Some(mid) => Value::Array(vec![
                    Box::pin(project(req, op, "Module", mid, child)).await?,
                ]),
                None => json!([null]),
            },
            // The schema declares domain, but ContentTag has no such method.
            "domain" => {
                return Err(Fallback::raised(
                    "RuntimeError",
                    format!(
                        r#"              Failed to implement ModuleExternalTool.domain, tried:

              - `Types::ModuleExternalToolType#domain`, which did not exist
              - `ContentTag#domain`, which did not exist
              - Looking up hash key `:domain` or `"domain"` on `#<ContentTag:0x{id:016x}>`, but it wasn't a Hash

              To implement this field, define one of the methods above (and check for typos), or supply a `fallback_value`.
"#
                    ),
                ));
            }
            name => attrs[name].clone(),
        };
        result.insert(child.key.clone(), value);
    }
    Ok(Value::Object(result))
}

pub(super) async fn mastery_paths(
    req: &GqlRequest,
    tag: &modules::ContentTagRow,
    aid: i64,
) -> Result<Value, Fallback> {
    let Some(uid) = req.viewer_id() else {
        return Ok(Value::Null);
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(rule) = crate::routes::modules::mastery_paths::rules_data(pool, tag.context_id, uid)
        .await?
        .into_iter()
        .find(|r| r.trigger_assignment_id == Some(aid))
    else {
        return Ok(Value::Null);
    };
    let mut result = json!({"__typename":"ModuleItemMasteryPathInfo", "locked":rule.locked, "assignmentSetCount":rule.sets.len()});
    if let Some(mid) = tag.context_module_id
        && let Some((_, facts, _)) = ops_modules::readable_module(req, mid).await?
        && ops_modules::course_has_any_right(
            req,
            &facts,
            tag.context_id,
            &["participate_as_student"],
        )
        .await?
    {
        result["awaitingChoice"] = json!(rule.awaiting_choice());
        result["chooseUrl"] = json!(format!(
            "/courses/{}/modules/items/{}/choose",
            tag.context_id, tag.id
        ));
        result["stillProcessing"] = json!(rule.still_processing(pool, uid).await?);
    }
    Ok(result)
}

pub(super) async fn statistics(req: &GqlRequest, id: i64) -> Result<Value, Fallback> {
    let mut missing = 0;
    let mut latest = None;
    if let Some(uid) = req.viewer_id()
        && let Some((m, _, _)) = ops_modules::readable_module(req, id).await?
    {
        let observed = ops_modules::observed_module_student(req, m.context_id).await?;
        let pool = req.call.ctx.app.db.default_pool();
        for row in canvas_db::graphql_rows::student_module_submission_stats(
            pool,
            observed.unwrap_or(uid),
            &[id],
            observed.is_some(),
        )
        .await
        .map_err(db_err)?
        {
            latest = latest.max(row.cached_due_date);
            if ops_batch3::mod_stat_is_missing(&row, req.call.ctx.clock.now_naive()) {
                missing += 1;
            }
        }
    }
    Ok(
        json!({"__typename":"ModuleStatistics", "missingAssignmentCount":missing, "latestDueAt":helpers::opt_iso8601(latest)}),
    )
}

pub(super) fn progression<'a>(
    p: &modules::ProgressionRow,
    fields: impl Iterator<Item = &'a Sel>,
) -> Result<Value, Fallback> {
    let mut attrs = reference("ModuleProgression", p.id);
    attrs["collapsed"] = json!(p.collapsed);
    attrs["current"] = json!(p.current);
    attrs["currentPosition"] = json!(p.current_position);
    attrs["workflowState"] = json!(p.workflow_state);
    attrs["createdAt"] = json!(helpers::iso8601(p.created_at));
    attrs["updatedAt"] = json!(helpers::iso8601(p.updated_at));
    attrs["evaluatedAt"] = helpers::opt_iso8601(p.evaluated_at);
    attrs["completedAt"] = helpers::opt_iso8601(p.completed_at);
    for state in ["completed", "locked", "started", "unlocked"] {
        attrs[state] = json!(p.workflow_state == state);
    }
    attrs["contextModule"] = json!(p.context_module_id.map(|id| reference("Module", id)));
    attrs["user"] = json!(p.user_id.map(|id| reference("User", id)));
    for field in fields {
        let (column, raw) = match field.name.as_str() {
            "requirementsMet" => ("requirements_met", &p.requirements_met),
            "incompleteRequirements" => ("incomplete_requirements", &p.incomplete_requirements),
            _ => continue,
        };
        let mut values = ops_batch3::progression_requirements(column, raw.as_deref())?;
        for item in values.as_array_mut().into_iter().flatten() {
            item["__typename"] = json!("Requirement");
        }
        attrs[&field.name] = values;
    }
    Ok(attrs)
}

pub(in super::super) async fn progression_node(
    req: &GqlRequest,
    id: i64,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let Some(row) = rows::module_progression(req.call.ctx.app.db.default_pool(), id)
        .await
        .map_err(db_err)?
    else {
        return Ok(Value::Null);
    };
    let fields = field
        .children
        .iter()
        .filter(|c| applies(c, "ModuleProgression"));
    let attrs = progression(&row, fields.clone())?;
    let mut out = Map::new();
    for child in fields {
        // CourseProgression supplies these two non-null hash keys. A saved
        // ContextModuleProgression node has neither, so the error bubbles.
        if matches!(child.name.as_str(), "module" | "incompleteItemsConnection") {
            errors.push(json!({"message":format!("Cannot return null for non-nullable field ModuleProgression.{}",child.name),
                "locations":[{"line":child.pos.line,"column":child.pos.column}],"path":[field.key,child.key]}));
            return Ok(Value::Null);
        }
        out.insert(
            child.key.clone(),
            settings::select(child, &attrs[&child.name]),
        );
    }
    Ok(Value::Object(out))
}
