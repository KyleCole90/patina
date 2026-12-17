//! ContextExternalTool#migrate_content_to_1_3_if_needed! on client-id installs.
use super::super::{ContextKind, Env, tool_finder};
use crate::api::Fallback;
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{lti_gates_rows as gates, lti_rows as db};
use canvas_jobs::{progress, queue::priority, ruby};

pub(super) struct Upgrade {
    legacy: i64,
    inline: bool,
    batches: usize,
    items: Vec<db::UpgradeCandidate>,
}

pub(super) async fn plan(
    e: &Env<'_>,
    ctx: &ContextKind,
    url: Option<&str>,
) -> Result<Option<Upgrade>, Fallback> {
    let Some(url) = url else { return Ok(None) };
    let course = matches!(ctx, ContextKind::Course(_)).then(|| ctx.id());
    let contexts = match course {
        Some(id) => tool_finder::course_contexts(e.pool, id, ctx.account_id()).await?,
        None => tool_finder::account_contexts(e.pool, ctx.account_id()).await?,
    };
    let controls = e.account_flag(ctx.root_account_id(), "lti_registrations_next").await?;
    // `from_url(url || domain, context, exclude_tool_id: id, prefer_1_1: true)`:
    // the new tool isn't inserted yet, so there's nothing to exclude
    let legacy = match tool_finder::from_url(e.pool, &contexts, controls, true, url).await? {
        Some(tool) if tool.lti_version == "1.1" => tool.id,
        _ => return Ok(None),
    };
    let inline = crate::dynamic_settings::rails_env(e.call.ctx.app.test_mode) != "production";
    let mut plan = Upgrade {
        legacy,
        inline,
        batches: 0,
        items: Vec::new(),
    };
    if inline {
        let candidates = db::upgrade_candidates(
            e.pool,
            legacy,
            course,
            ctx.account_id(),
            ctx.root_account_id(),
        )
        .await?;
        let mut counts = std::collections::HashMap::new();
        for item in candidates {
            *counts
                .entry((item.kind.clone(), item.direct))
                .or_insert(0usize) += 1;
            if !item.direct {
                // The new deployment hasn't been inserted yet, so this
                // already excludes it as fetch_indirect_batch requires.
                let Some(url) = &item.url else { continue };
                let Some(course) = db::find_course(e.pool, item.course_id).await? else {
                    continue;
                };
                if !tool_finder::assignment_tool(e.pool, &course, url, controls)
                    .await?
                    .is_some_and(|t| t.id == legacy)
                {
                    continue;
                }
            }
            if !item.migrated {
                plan.items.push(item);
            }
        }
        plan.batches = counts.values().map(|n| n.div_ceil(1000)).sum();
    }
    Ok(Some(plan))
}

impl Upgrade {
    pub(super) async fn run(self, e: &Env<'_>, id: i64, _root: i64) -> Result<(), Fallback> {
        let now = e.call.ctx.clock.now_naive();
        if !self.inline {
            let job = ruby::RubyJob::PerformableMethod(
                ruby::PerformableMethod::on_record(
                    "ContextExternalTool",
                    id,
                    "migrate_content_to_1_3",
                )
                .args(vec![ruby::RubyValue::Int(self.legacy)]),
            );
            let opts = ruby::RubyOptions {
                priority: priority::LOW,
                shard_id: ruby::shard_id_from_default(e.shard),
                ..Default::default()
            };
            let mut conn = e.pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
            return Ok(());
        }
        let tool = db::find_external_tool(e.pool, id)
            .await?
            .ok_or(Fallback::AFTER_WRITE)?;
        for item in self.items {
            apply_upgrade(e, &tool, &item, now).await?;
        }
        let results = yaml::encode(&Y::Hash(vec![
            (
                Y::Symbol("total_batches".into()),
                Y::Int((self.batches + 1) as i64),
            ),
            (Y::Symbol("tool_id".into()), Y::Int(self.legacy)),
        ]));
        let mut conn = e.pool.acquire().await?;
        let progress = progress::create(
            &mut conn,
            "migrate_content_to_1_3",
            "ContextExternalTool",
            id,
            None,
            now,
        )
        .await?;
        progress::set_results(&mut conn, progress.id, &results, now).await?;
        db::complete_upgrade(&mut conn, progress.id, now).await?;
        Ok(())
    }
}

/// `tool.opaque_identifier_for(tag)`
fn tag_opaque_id(e: &Env<'_>, tag: i64) -> String {
    super::super::crypto::hmac_sha1_hex(
        &format!("content_tag_{}", e.shard * canvas_core::id::IDS_PER_SHARD + tag),
        e.call.ctx.app.encryption_keys.current(),
    )
}

/// `Assignment#migrate_to_1_3_if_needed!`: `update_line_items` creates the
/// primary link and coupled line item only while the assignment has none.
async fn migrate_assignment(
    e: &Env<'_>,
    tool: &db::ExternalToolRow,
    assignment: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let Some(key) = tool.developer_key_id.filter(|_| tool.lti_version == "1.3") else {
        return Ok(());
    };
    if db::assignment_submission_types(e.pool, assignment).await?.as_deref() != Some("external_tool") {
        return Ok(());
    }
    let Some(tag) = db::find_assignment_external_tool_tag(e.pool, assignment)
        .await?
        .filter(|t| t.content_type.as_deref() == Some("ContextExternalTool"))
    else {
        return Ok(());
    };
    let opaque = tag_opaque_id(e, tag.id);
    let client = e.shard * canvas_core::id::IDS_PER_SHARD + key;
    gates::migrate_launch_item(e.pool, assignment, tool.id, client, &opaque, now).await?;
    Ok(())
}

/// `ContentTag#migrate_to_1_3_if_needed!` for a 1.1 module item:
/// `Lti::ResourceLink.create_with` then `update!(associated_asset:, content:)`.
/// `prepare_content_for_migration` rescues the update's RecordInvalid,
/// which leaves the new link behind.
async fn migrate_module_item(
    e: &Env<'_>,
    tool: &db::ExternalToolRow,
    item: &db::UpgradeCandidate,
    root: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use crate::master_courses::{check_child_write_restrictions, mark_downstream_if_child};
    use canvas_db::master_courses::RestrictedModel;
    let Some(tag) = db::module_tag_migration(e.pool, item.id).await? else {
        return Ok(());
    };
    let Some(module) = tag.context_module_id else { return Ok(()) };
    if tag.link_lti_1_1_id.as_deref().is_some_and(|id| !id.is_empty())
        || tag.content_type.as_deref() != Some("ContextExternalTool")
    {
        return Ok(());
    }
    let link = gates::NewLink {
        tool_id: tool.id,
        root_account_id: root,
        url: tag.url.as_deref(),
        title: None,
        custom: None,
    };
    let links = gates::insert_course_links(e.pool, item.course_id, &[link], now).await?;
    let link = *links.first().ok_or(Fallback::AFTER_WRITE)?;
    canvas_db::lti13_launch::set_lti_1_1_id(e.pool, link, &tag_opaque_id(e, item.id), now).await?;
    let url = match tag.url.as_deref() {
        None => None,
        Some(raw) => match crate::ruby_uri::validate_url_with_encoding(e.pool, raw).await? {
            Some(url) => Some(url),
            None => return Ok(()),
        },
    };
    let mut changed = vec!["content_id"];
    if url != tag.url {
        changed.push("url");
    }
    let mid = tag.migration_id.as_deref();
    if check_child_write_restrictions(e.pool, mid, RestrictedModel::ContentTag, &changed)
        .await?
        .is_some()
    {
        return Ok(());
    }
    db::migrate_module_tag(e.pool, item.id, link, tool.id, &tool.name, url.as_deref(), now).await?;
    canvas_db::modules_rows::touch_context_modules(e.pool, &[module], now).await?;
    if let Some(course) = canvas_db::modules_rows::find_course(e.pool, item.course_id).await? {
        let saved = crate::routes::modules::SavedTag {
            id: item.id,
            deleted: false,
            position_changed: false,
        };
        crate::routes::modules::after_tag_saves(e.pool, &course, &[saved], now).await?;
    }
    mark_downstream_if_child(e.pool, "ContentTag", item.id, mid, RestrictedModel::ContentTag, &changed, false, now)
        .await?;
    Ok(())
}

/// `ExternalToolCollaboration#migrate_to_1_3_if_needed!`
async fn migrate_collaboration(
    e: &Env<'_>,
    id: i64,
    root: i64,
    item: &db::UpgradeCandidate,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let opaque = e
        .opaque_id_for_context("Course", item.course_id)
        .await
        .map_err(Fallback::after_write)?;
    let link = gates::NewLink {
        tool_id: id,
        root_account_id: root,
        url: item.url.as_deref(),
        title: None,
        custom: None,
    };
    let links = gates::insert_course_links(e.pool, item.course_id, &[link], now).await?;
    let link = *links.first().ok_or(Fallback::AFTER_WRITE)?;
    canvas_db::lti13_launch::set_lti_1_1_id(e.pool, link, &opaque, now).await?;
    db::set_collaboration_lookup(e.pool, item.id, link, now).await?;
    Ok(())
}

/// Run the same per-item upgrades used during an inline installation.
/// Indirect links are matched without the newly installed deployment.
pub async fn upgrade_batch(
    call: &crate::api::Call,
    tool: &db::ExternalToolRow,
    legacy: Option<i64>,
    items: &[db::UpgradeCandidate],
) -> Result<(), Fallback> {
    let env = Env::new(call).await?;
    let now = call.ctx.clock.now_naive();
    let controls = env
        .account_flag(tool.root_account_id, "lti_registrations_next")
        .await?;
    for item in items {
        if item.migrated {
            continue;
        }
        if !item.direct {
            let Some(url) = item.url.as_deref() else {
                continue;
            };
            let Some(course) = db::find_course(env.pool, item.course_id).await? else {
                continue;
            };
            let contexts =
                tool_finder::course_contexts(env.pool, course.id, course.account_id).await?;
            let found = tool_finder::from_url_excluding(
                env.pool,
                &contexts,
                controls,
                false,
                url,
                Some(tool.id),
            )
            .await?;
            if found.is_none() || found.map(|v| v.id) != legacy {
                continue;
            }
        }
        apply_upgrade(&env, tool, item, now).await?;
    }
    Ok(())
}

async fn apply_upgrade(
    e: &Env<'_>,
    tool: &db::ExternalToolRow,
    item: &db::UpgradeCandidate,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    match item.kind.as_str() {
        "assignment" => migrate_assignment(e, tool, item.id, now).await,
        "module" => migrate_module_item(e, tool, item, tool.root_account_id, now).await,
        _ => migrate_collaboration(e, tool.id, tool.root_account_id, item, now).await,
    }
}
