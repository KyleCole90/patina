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
    let mut tools =
        tool_finder::potential_matching_tools(e.pool, &contexts, true, None, None).await?;
    tools.retain(|t| !matches!(t.tool.workflow_state.as_str(), "deleted" | "disabled"));
    let legacy = match tool_finder::find_matching_tool(url, &tools) {
        tool_finder::Match::Tool(tool) if tool.lti_version == "1.1" => tool.id,
        tool_finder::Match::Ambiguous => {
            return Err(Fallback("LTI upgrade ambiguous legacy installation"));
        }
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
                if !tool_finder::assignment_tool(e.pool, &course, url)
                    .await?
                    .is_some_and(|t| t.id == legacy)
                {
                    continue;
                }
            }
            if item.kind != "collaboration" {
                return Err(Fallback(
                    "LTI content upgrade needs assignment and module launch migrations",
                ));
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
    pub(super) async fn run(self, e: &Env<'_>, id: i64, root: i64) -> Result<(), Fallback> {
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
        for item in self.items {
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
