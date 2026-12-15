//! The part of `routes::quizzes::question_banks` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes/question_banks.rs.

use std::fmt::Write as _;
use canvas_db::outcomes_rubrics_rows as ordb;
use canvas_db::outcomes_rubrics_rows::LearningOutcomeGroupRow;
use canvas_db::outcomes_rubrics_writes as orw;
use serde_json::{Map, Value, json};
use crate::api::Fallback;
use crate::page::Req;

/// `context.root_outcome_group` (find or create).
// write-safety: Rails' rerun finds the root outcome group
pub async fn find_or_create_root_outcome_group(
    req: &Req,
    ctx_type: &'static str,
    ctx_id: i64,
    ctx_name: &str,
    root_account_id: i64,
) -> Result<LearningOutcomeGroupRow, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    Ok(match ordb::find_root_outcome_group(pool, Some((ctx_type, ctx_id))).await? {
        Some(g) => g,
        // write-safety: Rails' rerun finds the root outcome group
        None => {
            orw::create_outcome_group(pool, Some((ctx_type, ctx_id)), None, ctx_name, None, None, root_account_id, req.ctx.clock.now_naive())
                .await?
        }
    })
}

/// `outcome_group_json(context.root_outcome_group, ...)`.
pub async fn root_outcome_group_json(
    req: &Req,
    ctx_type: &'static str,
    ctx_id: i64,
    ctx_name: &str,
    root_account_id: i64,
    can_edit: bool,
) -> Result<Value, Fallback> {
    let group = find_or_create_root_outcome_group(req, ctx_type, ctx_id, ctx_name, root_account_id).await?;
    Ok(qb_outcome_group_json(&group, can_edit))
}

pub fn qb_outcome_group_json(group: &LearningOutcomeGroupRow, can_edit: bool) -> Value {
    let prefix = match (group.context_type.as_deref(), group.context_id) {
        (Some("Account"), Some(id)) => format!("/api/v1/accounts/{id}"),
        (Some("Course"), Some(id)) => format!("/api/v1/courses/{id}"),
        _ => "/api/v1/global".to_string(),
    };
    let mut h = Map::new();
    h.insert("id".into(), json!(group.id));
    h.insert("title".into(), Value::String(group.title.clone()));
    h.insert(
        "vendor_guid".into(),
        group
            .vendor_guid
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    h.insert(
        "url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}", group.id)),
    );
    h.insert(
        "subgroups_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/subgroups", group.id)),
    );
    h.insert(
        "outcomes_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/outcomes", group.id)),
    );
    h.insert("can_edit".into(), json!(can_edit));
    h.insert(
        "import_url".into(),
        Value::String(format!("{prefix}/outcome_groups/{}/import", group.id)),
    );
    h.insert(
        "context_id".into(),
        group.context_id.map(|v| json!(v)).unwrap_or(Value::Null),
    );
    h.insert(
        "context_type".into(),
        group
            .context_type
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    h.insert(
        "description".into(),
        group
            .description
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    Value::Object(h)
}
