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
            ("InstitutionalTag", "category") => field
                .children
                .iter()
                .all(|c| super::supported("InstitutionalTagCategory", c)),
            ("AssignmentGroup", "rules") => field.children.iter().all(|c| {
                !c.sub
                    && c.args.is_empty()
                    && matches!(c.name.as_str(), "dropLowest" | "dropHighest" | "__typename")
            }),
            _ => false,
        };
    }
    let name = field.name.as_str();
    match kind {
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
                let me = UserId(req.user_id);
                let aid = AccountId(root);
                let mut perm = Perm::load(
                    &req.call,
                    &GroupScope {
                        users: vec![me],
                        accounts: vec![aid],
                        ..Default::default()
                    },
                )
                .await?;
                perm.ask(|p| {
                    let account = p.account(aid);
                    p.grants(account, Some(me), "read_sis")
                        || p.grants(account, Some(me), "manage_sis")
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

async fn folder(req: &GqlRequest, id: i64) -> Result<Value, Fallback> {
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
                    p.grants(f, Some(UserId(req.user_id)), "manage_contents"),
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
