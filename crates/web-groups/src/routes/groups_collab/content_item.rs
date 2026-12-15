//! Collaboration deep links, including launches of tools upgraded from LTI 1.1.
use crate::api::{Call, Fallback};
use crate::routes::lti::{self, tool_finder};
use canvas_db::{PgPool, groups_collab_store as gdb, lti_gates_rows as links, lti_rows as db};
use serde_json::Value;

pub(super) async fn visibility(pool: &PgPool, item: &Value) -> Result<(Vec<i64>, Vec<i64>), Fallback> {
    let visibility = item.get("ext_canvas_visibility").filter(|v| !v.is_null())
        .unwrap_or(&item["https://canvas.instructure.com/lti/collaboration"]);
    let ids = |key: &str| visibility[key].as_array().into_iter().flatten()
        .filter_map(|v| v.as_str().map(str::to_owned)).collect::<Vec<_>>();
    Ok(gdb::content_item_visibility(pool, &ids("users"), &ids("groups")).await?)
}

pub(super) async fn tool(
    pool: &PgPool, ty: &str, id: i64, controls: bool, url: &str, preferred: Option<i64>,
) -> Result<Option<db::ExternalToolRow>, Fallback> {
    let mut contexts = Vec::new();
    let (course, account) = if ty == "Group" {
        let g = gdb::find_group(pool, id).await?.ok_or_else(|| Fallback::nil_method("context"))?;
        contexts.push(("Group", id));
        ((g.context_type == "Course").then_some(g.context_id), g.account_id)
    } else {
        let c = db::find_course(pool, id).await?.ok_or_else(|| Fallback::nil_method("account"))?;
        (Some(id), c.account_id)
    };
    if let Some(cid) = course { contexts.push(("Course", cid)); }
    let accounts: Vec<_> = db::account_chain(pool, account).await?.into_iter().map(|a| a.id).collect();
    contexts.extend(accounts.iter().map(|a| ("Account", *a)));
    let mut wheres = vec![db::ToolWhere::Active];
    if controls {
        let paths = lti::lti_apps::context_control_paths(&accounts, course);
        wheres.push(db::ToolWhere::AvailableOr11(db::context_control_available_deployment_ids(pool, &paths).await?));
    }
    let mut query = db::MatchingTools { contexts: &contexts, prefer_1_1: false, preferred_tool_id: preferred,
        original_client_id: None, wheres };
    let Some(pid) = preferred else { return tool_finder::find_matching_in(pool, &query, url).await };
    query.original_client_id = db::find_external_tool(pool, pid).await?.and_then(|t| t.developer_key_id);
    let preferred = query.load(pool, false).await?.into_iter().find(|t| t.id == pid &&
        (url.trim().is_empty() || lti::settings::tool_matches_host(t, url)));
    query.wheres.push(db::ToolWhere::Version("1.3"));
    let matched = tool_finder::find_matching_in(pool, &query, url).await?;
    Ok(match preferred {
        Some(p) if matched.is_none() || p.lti_version == "1.3" => Some(p),
        _ => matched,
    })
}

pub(super) async fn link(
    call: &Call, ty: &str, id: i64, root: i64, tool_id: i64, url: Option<&str>, item: Option<&Value>, lookup: Option<&str>,
) -> Result<String, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let custom = item.and_then(lti::deep_linking_response::resources::custom);
    if let Some(uuid) = lookup {
        let row = db::find_resource_link_by_lookup_uuid(pool, ty, id, uuid).await?.ok_or_else(|| Fallback::nil_method("update!"))?;
        links::update_link(pool, row.id, url.map(Some), None, custom.as_deref().map(Some), now).await?;
        return Ok(uuid.to_owned());
    }
    let legacy = if item.is_none() { Some(lti::Env::new(call).await?.opaque_id_for_context(ty, id).await?) } else { None };
    let new = links::NewLink { tool_id, root_account_id: root, url, title: None, custom: custom.as_deref() };
    let mut conn = pool.acquire().await?;
    let link_id = links::insert_context_link_in(&mut conn, ty, id, &new, None, legacy.as_deref(), now).await?;
    drop(conn);
    Ok(links::links_by_ids(pool, &[link_id]).await?.pop().ok_or(Fallback::AFTER_WRITE)?.lookup_uuid)
}

pub(super) async fn callback(call: &Call, item: Option<&Value>, success: bool) -> Result<(), Fallback> {
    use canvas_core::yaml::RubyValue;
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
    let Some(url) = item.and_then(|v| v["confirmUrl"].as_str()) else { return Ok(()) };
    let pool = call.ctx.app.db.default_pool();
    let method = if success { "post" } else { "delete" };
    let job = PerformableMethod::on_module("CanvasHttp", method).arg(RubyValue::Str(url.to_owned()));
    let opts = RubyOptions { priority: canvas_jobs::queue::priority::LOW, max_attempts: 3,
        shard_id: canvas_db::users_rows::default_shard_id(pool).await?, ..Default::default() };
    let mut conn = pool.acquire().await?;
    ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, call.ctx.clock.now_naive()).await.map_err(Fallback::after_write)?;
    Ok(())
}
