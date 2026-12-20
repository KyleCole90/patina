//! Object properties shared by Relay, legacy node and named root reads.
//! The caller runs GraphQLNodeLoader's policy before loading attributes.
use super::{GqlRequest, Sel, Value, helpers, ops_reads};
use crate::api::{Fallback, raised::db_err};
use crate::routes::accounts::Perm;
use canvas_db::{files_store, graphql_rows};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

pub(super) fn supported(kind: &str, field: &Sel) -> bool {
    if !field.args.is_empty() {
        return false;
    }
    if field.sub {
        return match (kind, field.name.as_str()) {
            ("ModuleItem", "module") => {
                field.children.iter().all(|c| super::supported("Module", c))
            }
            ("ModuleItem", "next" | "previous") => {
                field.children.iter().all(|c| super::supported("ModuleItem", c))
            }
            ("Assignment", "rubricAssessment") => field
                .children
                .iter()
                .all(|c| !c.sub && matches!(c.name.as_str(), "assessmentsCount" | "__typename")),
            ("Assignment", "course") => field
                .children
                .iter()
                .all(|c| !c.sub && matches!(c.name.as_str(), "_id" | "id" | "__typename" | "name")),
            ("PeerReviewSubAssignment", "parentAssignment") => field
                .children
                .iter()
                .all(|c| !c.sub && super::supported("Assignment", c)),
            ("InstitutionalTag", "category") => field
                .children
                .iter()
                .all(|c| super::supported("InstitutionalTagCategory", c)),
            ("AssignmentGroup", "rules") => field.children.iter().all(|c| {
                if c.name == "neverDrop" {
                    return c.args.is_empty()
                        && c.children.iter().all(|k| {
                            !k.sub
                                && matches!(k.name.as_str(), "__typename" | "_id" | "id" | "name")
                        });
                }
                !c.sub
                    && c.args.is_empty()
                    && matches!(c.name.as_str(), "dropLowest" | "dropHighest" | "__typename")
            }),
            _ => false,
        };
    }
    let name = field.name.as_str();
    match kind {
        "ModuleItem" => matches!(
            name,
            "createdAt"
                | "updatedAt"
                | "url"
                | "indent"
                | "newTab"
                | "published"
                | "title"
                | "position"
                | "moduleItemUrl"
        ),
        "Module" => matches!(
            name,
            "createdAt"
                | "updatedAt"
                | "name"
                | "unlockAt"
                | "position"
                | "requireSequentialProgress"
                | "requirementCount"
                | "published"
        ),
        "Assignment" | "PeerReviewSubAssignment" => matches!(
            name,
            "name"
                | "position"
                | "pointsPossible"
                | "createdAt"
                | "updatedAt"
                | "state"
                | "published"
                | "courseId"
                | "assignmentGroupId"
                | "parentAssignmentId"
                | "htmlUrl"
        ) || (kind == "Assignment"
            && matches!(name, "hasSubmittedSubmissions" | "canUpdateRubricSelfAssessment" | "rubricSelfAssessmentEnabled")),
        "Term" => matches!(name, "name" | "startAt" | "endAt" | "sisId" | "sisTermId"),
        "AssignmentGroup" => matches!(
            name,
            "name" | "position" | "state" | "groupWeight" | "sisId" | "createdAt" | "updatedAt"
        ),
        "Folder" => matches!(
            name,
            "contextId"
                | "contextType"
                | "fullName"
                | "hidden"
                | "lockAt"
                | "locked"
                | "name"
                | "parentFolderId"
                | "position"
                | "unlockAt"
                | "foldersCount"
                | "filesCount"
                | "rootFolder"
                | "currentlyLocked"
                | "canUpload"
                | "createdAt"
                | "updatedAt"
        ),
        "InstitutionalTag" | "InstitutionalTagCategory" => matches!(
            name,
            "name"
                | "description"
                | "workflowState"
                | "createdAt"
                | "updatedAt"
                | "associationsCount"
        ),
        _ => false,
    }
}

pub(super) fn tag(row: graphql_rows::InstitutionalTag, kind: &str) -> Value {
    json!({"__typename":kind, "id":helpers::encode_relay_id(kind,row.id), "_id":row.id.to_string(),
        "name":row.name,"description":row.description,"workflowState":row.workflow_state,
        "createdAt":helpers::iso8601(row.created_at),"updatedAt":helpers::iso8601(row.updated_at),
        "associationsCount":row.associations_count})
}

pub(super) async fn attributes(
    req: &GqlRequest,
    kind: &str,
    id: i64,
    field: &Sel,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let selected = |name: &str| {
        field
            .children
            .iter()
            .any(|c| c.name == name && super::applies(c, kind))
    };
    match kind {
        "ModuleItem" => {
            let Some(tag) = canvas_db::modules_rows::content_tags_by_ids(pool, &[id])
                .await
                .map_err(db_err)?
                .pop()
            else {
                return Ok(Value::Null);
            };
            let mut attrs = json!({
                "title":tag.title, "published":tag.active(), "indent":tag.indent, "newTab":tag.new_tab,
                "position":tag.position, "moduleItemUrl":tag.url,
                "url":format!("{}/courses/{}/modules/items/{id}", req.call.origin,tag.context_id),
                "createdAt":helpers::iso8601(tag.created_at), "updatedAt":helpers::iso8601(tag.updated_at)
            });
            if selected("module")
                && let Some(mid) = tag.context_module_id
            {
                attrs["module"] = module_attributes(req, mid).await?;
            }
            if selected("next") || selected("previous") {
                let (previous, next) = neighbours(req, tag.context_type.as_str(), tag.context_id, id).await?;
                for (name, neighbour) in [("previous", previous), ("next", next)] {
                    let Some(child) = field.children.iter().find(|c| c.name == name && super::applies(c, kind)) else {
                        continue;
                    };
                    attrs[name] = match neighbour {
                        Some(n) => {
                            let mut item = Box::pin(attributes(req, "ModuleItem", n, child)).await?;
                            item["__typename"] = json!("ModuleItem");
                            item["id"] = json!(helpers::encode_relay_id("ModuleItem", n));
                            item["_id"] = json!(n.to_string());
                            item
                        }
                        None => Value::Null,
                    };
                }
            }
            Ok(attrs)
        }
        "Module" => module_attributes(req, id).await,
        "Assignment" | "PeerReviewSubAssignment" => {
            use canvas_db::serializer_assignment_rows;
            let Some(row) = serializer_assignment_rows::assignments(pool, &[id])
                .await
                .map_err(db_err)?
                .pop()
            else {
                return Ok(Value::Null);
            };
            let mut attrs = assignment_attributes(req, kind, &row);
            if selected("hasSubmittedSubmissions") {
                // `AssignmentHasSubmissionsLoader`
                attrs["hasSubmittedSubmissions"] = json!(canvas_db::graphql_reads::assignment_submission_meta(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .first()
                    .is_some_and(|(_, _, has)| *has));
            }
            if selected("rubricSelfAssessmentEnabled") {
                attrs["rubricSelfAssessmentEnabled"] =
                    json!(canvas_db::graphql_w30::rubric_self_assessment_enabled(pool, id).await.map_err(db_err)?);
            }
            if selected("canUpdateRubricSelfAssessment") {
                attrs["canUpdateRubricSelfAssessment"] = json!(can_update_rubric_self_assessment(req, &row).await?);
            }
            if selected("rubricAssessment") {
                attrs["rubricAssessment"] = json!({"__typename": "AssignmentRubricAssessment",
                    "assessmentsCount": canvas_db::graphql_w30::rubric_assessments_count(pool, id).await.map_err(db_err)?});
            }
            if selected("course") {
                // `load_association(:context)`
                attrs["course"] = match graphql_rows::find_course(pool, row.context_id).await.map_err(db_err)? {
                    Some(c) => json!({"__typename": "Course", "_id": c.id.to_string(),
                        "id": helpers::encode_relay_id("Course", c.id), "name": c.name}),
                    None => Value::Null,
                };
            }
            if selected("parentAssignment")
                && let Some(parent) = row.parent_assignment_id
                && let Some(parent) = serializer_assignment_rows::assignments(pool, &[parent])
                    .await
                    .map_err(db_err)?
                    .pop()
            {
                attrs["parentAssignment"] = assignment_attributes(req, "Assignment", &parent);
            }
            Ok(attrs)
        }
        "Term" => {
            let Some(root) = graphql_rows::node_context(pool, kind, id)
                .await
                .map_err(db_err)?
                .and_then(|r| r.id)
            else {
                return Ok(Value::Null);
            };
            let Some(row) = canvas_db::enrollments_store::term_by_id(pool, root, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let sis = if selected("sisId") {
                let me = req.viewer_id().map(UserId);
                let aid = AccountId(root);
                let mut perm = Perm::load(
                    &req.call,
                    &GroupScope {
                        users: me.into_iter().collect(),
                        accounts: vec![aid],
                        ..Default::default()
                    },
                )
                .await?;
                perm.ask(|p| {
                    let account = p.account(aid);
                    p.grants(account, me, "read_sis")
                        || p.grants(account, me, "manage_sis")
                })
                .await?
            } else {
                false
            };
            // Only sisId has a field-level policy. sisTermId delegates directly.
            Ok(
                json!({"name":row.name,"startAt":helpers::opt_iso8601(row.start_at),"endAt":helpers::opt_iso8601(row.end_at),
               "sisTermId":row.sis_source_id,"sisId":sis.then_some(&row.sis_source_id)}),
            )
        }
        "AssignmentGroup" => {
            let Some(row) = canvas_db::serializer_assignment_rows::assignment_groups(pool, &[id])
                .await
                .map_err(db_err)?
                .pop()
            else {
                return Ok(Value::Null);
            };
            let sis = if selected("sisId") && row.context_type == "Course" {
                let (read, manage) =
                    ops_reads::course_rights_pair(req, row.context_id, "read_sis", "manage_sis")
                        .await?;
                read || manage
            } else {
                false
            };
            let rules =
                canvas_serializers::assignment_group::rules_hash(row.rules.as_deref(), false);
            let mut attrs = json!({"name":row.name,"position":row.position,"state":row.workflow_state,"groupWeight":row.group_weight,
                "sisId":sis.then_some(row.sis_source_id),"rules":{"__typename":"AssignmentGroupRules","dropHighest":rules.get("drop_highest"),"dropLowest":rules.get("drop_lowest")}});
            if selected("rules")
                && let Some(ids) = rules.get("never_drop").and_then(Value::as_array)
            {
                let ids = ids.iter().filter_map(Value::as_i64).collect::<Vec<_>>();
                let titles = canvas_db::graphql_grading::assignment_titles_by_ids(pool, &ids)
                    .await
                    .map_err(db_err)?;
                attrs["rules"]["neverDrop"] = Value::Array(ids.into_iter().filter_map(|id| {
                    let (_, name) = titles.iter().find(|(i, _)| *i == id)?;
                    Some(json!({"__typename":"Assignment", "id":helpers::encode_relay_id("Assignment", id), "_id":id.to_string(), "name":name}))
                }).collect());
            }
            if selected("createdAt") || selected("updatedAt") {
                let Some((created, updated)) = graphql_rows::assignment_group_timestamps(pool, id)
                    .await
                    .map_err(db_err)?
                else {
                    return Ok(Value::Null);
                };
                attrs["createdAt"] = json!(helpers::iso8601(created));
                attrs["updatedAt"] = json!(helpers::iso8601(updated));
            }
            Ok(attrs)
        }
        "InstitutionalTag" | "InstitutionalTagCategory" => {
            let Some(row) =
                graphql_rows::institutional_tag(pool, id, kind == "InstitutionalTagCategory")
                    .await
                    .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let category = row.category_id;
            let mut attrs = tag(row, kind);
            if selected("category")
                && let Some(cid) = category
                && let Some(row) = graphql_rows::institutional_tag(pool, cid, true)
                    .await
                    .map_err(db_err)?
            {
                attrs["category"] = tag(row, "InstitutionalTagCategory");
            }
            Ok(attrs)
        }
        "Folder" => folder(req, id).await,
        _ => Ok(Value::Null),
    }
}

pub(super) async fn folder(req: &GqlRequest, id: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = files_store::folder_by_id(pool, id).await.map_err(db_err)? else {
        return Ok(Value::Null);
    };
    let now = req.call.ctx.clock.now_naive();
    // These associations count all nondeleted rows, including hidden children.
    let (files, folders) = files_store::folder_counts(pool, &[id], true, now)
        .await
        .map_err(db_err)?
        .remove(&id)
        .unwrap_or_default();
    let mut perm = crate::routes::files::FilePerm::load(
        &req.call,
        FilesScope {
            folders: vec![id],
            ..Default::default()
        },
    )
    .await?;
    let (hidden, upload) = perm
        .ask(|p| {
            p.facts.files.folders.get(&id).map(|f| {
                // hidden? on a visible root evaluates to nil via parent_folder&.hidden?.
                (
                    p.folder_hidden(f).then_some(true),
                    p.grants(f, req.viewer_id().map(UserId), "manage_contents"),
                )
            })
        })
        .await?
        .unwrap_or_default();
    let locked = row.locked.unwrap_or(false)
        || row.lock_at.is_some_and(|t| t < now.into())
        || row.unlock_at.is_some_and(|t| t > now.into())
        || row.workflow_state == "hidden";
    let full_name = if let Some(name) = row.full_name {
        name
    } else {
        let mut parts = vec![row.name.clone().unwrap_or_default()];
        let mut parent = row.parent_folder_id;
        let mut seen = std::collections::HashSet::new();
        while let Some(pid) = parent
            && seen.insert(pid)
        {
            let Some(p) = files_store::folder_by_id(pool, pid).await.map_err(db_err)? else {
                break;
            };
            parts.push(p.name.unwrap_or_default());
            parent = p.parent_folder_id;
        }
        parts.reverse();
        parts.join("/")
    };
    Ok(
        json!({"contextId":row.context_id.to_string(),"contextType":row.context_type,"fullName":full_name,"name":row.name,"hidden":hidden,
       "lockAt":helpers::opt_iso8601(row.lock_at),"unlockAt":helpers::opt_iso8601(row.unlock_at),"locked":row.locked,
       "parentFolderId":row.parent_folder_id.map(|v|v.to_string()),"position":row.position,"foldersCount":folders,"filesCount":files,
       "rootFolder":row.parent_folder_id.is_none(),"currentlyLocked":locked,"canUpload":upload,
       "createdAt":helpers::opt_iso8601(row.created_at),"updatedAt":helpers::opt_iso8601(row.updated_at)}),
    )
}

async fn module_attributes(req: &GqlRequest, id: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(m) = canvas_db::modules_rows::context_modules_by_ids(pool, &[id])
        .await
        .map_err(db_err)?
        .pop()
    else {
        return Ok(Value::Null);
    };
    Ok(module_fields(&m))
}

pub(super) fn module_fields(m: &canvas_db::modules_rows::ContextModuleRow) -> Value {
    let id = m.id;
    json!({
        "__typename":"Module", "id":helpers::encode_relay_id("Module",id), "_id":id.to_string(),
        "name":m.name, "position":m.position, "published":m.active(),
        "createdAt":helpers::iso8601(m.created_at), "updatedAt":helpers::iso8601(m.updated_at),
        "unlockAt":m.unlock_at.map(helpers::iso8601),
        "requireSequentialProgress":m.require_sequential_progress, "requirementCount":m.requirement_count
    })
}

pub(super) fn assignment_attributes(
    req: &GqlRequest,
    kind: &str,
    a: &canvas_db::serializer_assignment_rows::Assignment,
) -> Value {
    let target = if kind == "PeerReviewSubAssignment" {
        a.parent_assignment_id.unwrap_or(a.id)
    } else {
        a.id
    };
    json!({
        "__typename":kind, "id":helpers::encode_relay_id("Assignment",a.id), "_id":a.id.to_string(),
        "name":a.title, "position":a.position, "pointsPossible":a.points_possible,
        "createdAt":a.created_at.map(helpers::iso8601), "updatedAt":a.updated_at.map(helpers::iso8601),
        "state":a.workflow_state, "published":a.workflow_state=="published", "courseId":a.context_id.to_string(),
        "assignmentGroupId":a.assignment_group_id.map(|id|id.to_string()),
        "parentAssignmentId":a.parent_assignment_id.map(|id|id.to_string()),
        "htmlUrl":format!("{}/courses/{}/assignments/{target}",req.call.origin,a.context_id)
    })
}

/// `ModuleItem.previous` / `next`: the items either side of `id` in
/// `ModuleProgressionVisibleLoader`'s order, the course's
/// `sequential_module_item_ids` that are `module_items_visible_to` the viewer.
async fn neighbours(
    req: &GqlRequest,
    context_type: &str,
    course_id: i64,
    id: i64,
) -> Result<(Option<i64>, Option<i64>), Fallback> {
    let ids = sequence(req, context_type, course_id).await?;
    let Some(ix) = ids.iter().position(|t| *t == id) else {
        return Ok((None, None));
    };
    Ok((ix.checked_sub(1).map(|i| ids[i]), ids.get(ix + 1).copied()))
}

pub(super) async fn sequence(req: &GqlRequest, context_type: &str, course_id: i64) -> Result<Vec<i64>, Fallback> {
    use canvas_db::modules_rows as mdb;
    use canvas_policy::ids::CourseId;
    use crate::routes::modules::{ModPerm, module_items_visible_to};
    let pool = req.call.ctx.app.db.default_pool();
    if context_type != "Course" {
        return Ok(vec![]);
    }
    let Some(course) = mdb::find_course(pool, course_id).await.map_err(db_err)? else {
        return Ok(vec![]);
    };
    let me = req.viewer_id();
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&req.call, scope, None, &[], &[]).await?;
    let visible: std::collections::HashSet<i64> = module_items_visible_to(pool, &mut perm, &course, me)
        .await?
        .into_iter()
        .map(|t| t.id)
        .collect();
    let ids: Vec<i64> = mdb::sequential_module_item_ids(pool, course.id)
        .await
        .map_err(db_err)?
        .into_iter()
        .filter(|t| visible.contains(t))
        .collect();
    Ok(ids)
}

/// `AbstractAssignment#can_update_rubric_self_assessment?`.
async fn can_update_rubric_self_assessment(
    req: &GqlRequest,
    a: &canvas_db::serializer_assignment_rows::Assignment,
) -> Result<bool, Fallback> {
    use canvas_db::assignments_store as store;
    let pool = req.call.ctx.app.db.default_pool();
    let Some((_, assoc, true)) = canvas_db::graphql_w30::grading_rubric_associations(pool, &[a.id])
        .await
        .map_err(db_err)?
        .pop()
    else {
        return Ok(false);
    };
    if store::rubric_association_has_self_assessment(pool, assoc).await.map_err(db_err)? || a.group_category_id.is_some() {
        return Ok(false);
    }
    Ok(match store::assignment_earliest_submission_due_date(pool, a.id).await.map_err(db_err)? {
        None => true,
        Some(due) => req.call.ctx.clock.now_naive() < due,
    })
}
