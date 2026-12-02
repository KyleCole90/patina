//! Wave 16 fuc-tail ports for `courses`:
//! - `POST /api/v1/courses/:course_id/youtube_migration/scan` (`courses#start_youtube_migration_scan`)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_jobs::queue::Strand;
use serde_json::json;

use super::{Outcome, accept_language};
use crate::AppState;
use crate::api::{self, Call, Fallback};

const SCAN_TAG: &str = "youtube_embed_scan";

pub async fn start_youtube_migration_scan(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| start_scan_action(call, course_id, lang)).await
}

/// `YoutubeMigrationService.queue_scan_course_for_embeds`.
async fn start_scan_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    let course_id = match super::w16_b2::check_youtube_migration_api(&call, &raw_course, lang.as_deref()).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let render = |id: i64, state: &str| {
        call.json(json!({ "id": id, "workflow_state": state, "resources": [], "total_count": 0 }))
    };
    let mut conn = pool.acquire().await.map_err(|_| Fallback("db connection"))?;
    let last = canvas_jobs::progress::last(&mut conn, SCAN_TAG, "Course", course_id).await?;
    drop(conn);
    // `progress.pending? || progress.running?`
    if let Some(p) = last.filter(|p| matches!(p.workflow_state.as_str(), "queued" | "running")) {
        return Ok(render(p.id, &p.workflow_state));
    }
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = shard * 10_000_000_000_000 + course_id;
    let mut tx = pool.begin().await.map_err(|_| Fallback("db transaction"))?;
    let progress = canvas_jobs::progress::create(&mut tx, SCAN_TAG, "Course", course_id, None, now).await?;
    let mut opts = canvas_jobs::ruby::progress_job_options(canvas_jobs::ruby::shard_id_from_default(shard));
    opts.strand = Strand::N(format!("{SCAN_TAG}_{global}"), None);
    canvas_jobs::ruby::progress_process_job(
        &mut tx,
        &progress,
        canvas_jobs::ruby::Target::Class("YoutubeMigrationService".into()),
        "scan",
        vec![],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(|_| Fallback("enqueue youtube scan"))?;
    tx.commit().await?;
    Ok(render(progress.id, &progress.workflow_state))
}
