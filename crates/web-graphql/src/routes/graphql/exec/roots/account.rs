//! AccountType fields after the account membership check.
use super::{Fallback, GqlRequest, Op, Sel, Value, course, db_err, outcome_groups};
use crate::routes::accounts::Perm;
use canvas_db::{accounts_rows as accounts, graphql_grading, graphql_rows};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

fn connection_kind(name: &str) -> Option<&'static str> {
    Some(match name {
        "coursesConnection" => "Course",
        "usersConnection" => "User",
        "subAccountsConnection" | "parentAccountsConnection" => "Account",
        "rubricsConnection" => "Rubric",
        "customGradeStatusesConnection" => "CustomGradeStatus",
        "standardGradeStatusesConnection" => "StandardGradeStatus",
        "institutionalTagCategoriesConnection" => "InstitutionalTagCategory",
        "institutionalTagsConnection" => "InstitutionalTag",
        _ => return None,
    })
}

pub(super) fn supported(field: &Sel) -> bool {
    match field.name.as_str() {
        "sisId" => !field.sub && field.args.is_empty(),
        "rootOutcomeGroup" => {
            field.sub
                && field.args.is_empty()
                && field.children.iter().all(outcome_groups::supported)
        }
        name => connection_kind(name).is_some_and(|kind| {
            field
                .args
                .iter()
                .all(|(k, _)| matches!(k.as_str(), "first" | "after" | "last" | "before"))
                && course::connection_supported(kind, field)
                && field.children.iter().all(|c| match c.name.as_str() {
                    "nodes" => identity(c),
                    "edges" => c.children.iter().all(|e| e.name != "node" || identity(e)),
                    _ => true,
                })
        }),
    }
}

fn identity(field: &Sel) -> bool {
    field
        .children
        .iter()
        .all(|c| matches!(c.name.as_str(), "__typename" | "id" | "_id"))
}

pub(super) async fn resolve(
    req: &GqlRequest,
    op: &Op,
    row: &accounts::AccountRow,
    parent: &Sel,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let id = row.id;
    let root = row.resolved_root_account_id();
    if field.name == "rootOutcomeGroup" {
        let group = super::super::super::ops_inbox_outcomes::find_or_create_root_outcome_group(
            req,
            Some(("Account", id)),
            row.name.as_deref().unwrap_or("ROOT"),
            root,
        )
        .await?;
        return outcome_groups::resolve(req, op, group.id, field, errors).await;
    }
    let me = UserId(req.user_id);
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![me],
            accounts: vec![AccountId(id), AccountId(root)],
            ..Default::default()
        },
    )
    .await?;
    if field.name == "sisId" {
        if row.is_root()
            || !perm
                .ask(|p| {
                    ["read_sis", "manage_sis"]
                        .iter()
                        .any(|r| p.grants(p.account(AccountId(root)), Some(me), r))
                })
                .await?
        {
            return Ok(Value::Null);
        }
        return Ok(json!(row.sis_source_id));
    }
    let kind = connection_kind(&field.name).ok_or(Fallback::NOT_FOUND)?;
    let ids = match kind {
        "Account" if field.name == "parentAccountsConnection" => accounts::account_chain(pool, id)
            .await
            .map_err(db_err)?
            .into_iter()
            .filter(|a| a.id != id)
            .map(|a| a.id)
            .collect(),
        "Account" => accounts::sub_accounts_direct(pool, id, false)
            .await
            .map_err(db_err)?,
        "Course" => {
            if !perm
                .ask(|p| p.grants(p.account(AccountId(id)), Some(me), "read_course_list"))
                .await?
            {
                return Ok(Value::Null);
            }
            graphql_rows::associated_course_ids(pool, id, row.is_root())
                .await
                .map_err(db_err)?
        }
        "User" => {
            if !perm
                .ask(|p| {
                    ["read_roster", "manage_students"]
                        .iter()
                        .any(|r| p.grants(p.account(AccountId(id)), Some(me), r))
                })
                .await?
            {
                return Ok(Value::Null);
            }
            canvas_db::groups_collab_store::list_account_user_ids(pool, id, &[])
                .await
                .map_err(db_err)?
        }
        "CustomGradeStatus" | "StandardGradeStatus" => {
            let Some(site) = perm.env.site_admin_id else {
                return Ok(Value::Null);
            };
            if !perm
                .feature_enabled_account(site, "custom_gradebook_statuses")
                .await?
                || !perm
                    .ask(|p| p.grants(p.account(AccountId(root)), Some(me), "manage"))
                    .await?
            {
                return Ok(Value::Null);
            }
            if kind == "CustomGradeStatus" {
                graphql_grading::account_custom_grade_statuses(pool, id)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(|r| r.id)
                    .collect()
            } else {
                graphql_grading::account_standard_grade_statuses(pool, id)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(|r| r.id)
                    .collect()
            }
        }
        "Rubric" => canvas_db::graphql_inbox_outcomes::bookmarked_rubrics_for_context(
            pool, "Account", id, None,
        )
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|r| r.id)
        .collect(),
        "InstitutionalTag" | "InstitutionalTagCategory" => {
            if !row.is_root() {
                return Ok(Value::Null);
            }
            let message = if !perm
                .feature_enabled_account(root, "institutional_tags")
                .await?
            {
                Some("feature flag is disabled")
            } else if !perm
                .ask(|p| {
                    p.grants(
                        p.account(AccountId(root)),
                        Some(me),
                        "manage_institutional_tags_view",
                    )
                })
                .await?
            {
                Some("not authorized")
            } else {
                None
            };
            if let Some(message) = message {
                errors.push(json!({"message":message,"locations":[{"line":field.pos.line,"column":field.pos.column}],"path":[parent.key,field.key]}));
                return Ok(Value::Null);
            }
            graphql_rows::tags::active_ids(pool, root, kind == "InstitutionalTagCategory")
                .await
                .map_err(db_err)?
        }
        _ => unreachable!(),
    };
    course::connection(
        req,
        op,
        kind,
        ids.into_iter().map(|id| (id, Value::Null)).collect(),
        field,
    )
    .await
}
