//! The part of `routes::migrations::migration_issues` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/migrations/migration_issues.rs.

use canvas_db::migrations_rows::{self as db, ContentMigrationRow, MigrationIssueRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{Perm, iso8601};
use crate::api::Call;

/// The caller has authorized the global import. Reuse both serializers
/// with the requesting user's site permissions, including error details.
pub async fn migration_with_issues(
    call: &Call,
    migration: &ContentMigrationRow,
) -> Result<Value, crate::api::Fallback> {
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let site = AccountId(perm.site_admin);
    let read_errors = perm
        .ask(|p| p.grants(p.account(site), me, "view_error_reports"))
        .await?;
    let mut items = super::content_migrations::serialize_content_migrations(
        call,
        &mut perm,
        std::slice::from_ref(migration),
        None,
        &[],
    )
    .await?;
    let mut item = items.pop().ok_or(crate::api::Fallback::NOT_FOUND)?;
    let pool = call.ctx.app.db.default_pool();
    let (issues, _) = db::list_migration_issues(pool, migration.id, i64::MAX, 0).await?;
    item["migration_issues"] = Value::Array(
        issues
            .iter()
            .map(|issue| migration_issue_json(call, issue, migration, read_errors))
            .collect(),
    );
    Ok(item)
}

pub fn migration_issue_json(
    call: &Call,
    issue: &MigrationIssueRow,
    migration: &ContentMigrationRow,
    can_read_errors: bool,
) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(issue.id));
    obj.insert("description".into(), json!(issue.description));
    obj.insert("workflow_state".into(), json!(issue.workflow_state));
    obj.insert("fix_issue_html_url".into(), json!(issue.fix_issue_html_url));
    obj.insert("issue_type".into(), json!(issue.issue_type));
    obj.insert("created_at".into(), json!(iso8601(issue.created_at)));
    obj.insert("updated_at".into(), json!(iso8601(issue.updated_at)));
    obj.insert(
        "content_migration_url".into(),
        json!(format!(
            "{}/api/v1/courses/{}/content_migrations/{}",
            call.origin, migration.context_id, issue.content_migration_id
        )),
    );
    if can_read_errors {
        obj.insert("error_message".into(), json!(issue.error_message));
        if let Some(er_id) = issue.error_report_id {
            obj.insert(
                "error_report_html_url".into(),
                json!(format!("{}/error_reports/{er_id}", call.origin)),
            );
        }
    }
    Value::Object(obj)
}
