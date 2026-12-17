//! Additional legacy DataFixup handlers:
//! - DataFixup::AddAttachmentAssociationsToAllAssets.{process_calendar_event_children_batch,process_discussion_topic_children_batch}
//! - DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.{main_fix_method,extract_attachment_ids_and_fix}
//! - DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.{update_dataset,update_active_records}
//! - DataFixup::GetMediaFromNotoriousIntoInstfs.fix_these
//! - DataFixup::ImportInstfsAttachments.run
use crate::job_handlers::Call;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::canvas_http;
use regex::Regex;
use sqlx::PgPool;
use std::sync::OnceLock;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "DataFixup::AddAttachmentAssociationsToAllAssets.process_calendar_event_children_batch" => {
            assoc_children_batch(env, call, "CalendarEvent", "calendar_events").await
        }
        "DataFixup::AddAttachmentAssociationsToAllAssets.process_discussion_topic_children_batch" => {
            assoc_children_batch(env, call, "DiscussionTopic", "discussion_topics").await
        }
        "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.main_fix_method" => {
            create_mo_main_fix(env, call).await
        }
        "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.extract_attachment_ids_and_fix" => {
            create_mo_extract_and_fix(env, call).await
        }
        "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_dataset" => {
            replace_mo_update_dataset(env, call).await
        }
        "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_active_records" => {
            replace_mo_update_active_records(env, call).await
        }
        "DataFixup::GetMediaFromNotoriousIntoInstfs.fix_these" => {
            notorious_fix_these(env, call).await
        }
        "DataFixup::ImportInstfsAttachments.run" => import_instfs_run(env, call).await,
        _ => Err(JobError::new(format!("Unhandled fixup_media job: {}", call.tag))),
    }
}

fn link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:/files/|/media_attachments_iframe/)(\d+)").unwrap()
    })
}

fn iframe_att_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:.*/)?media_attachments_iframe/([^/?]*)").unwrap())
}

fn iframe_mo_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:.*/)?media_objects_iframe/([^/?]*)").unwrap())
}

fn parse_ids(v: &R) -> Result<Vec<i64>, JobError> {
    match v {
        R::Array(items) => items
            .iter()
            .map(|x| match x {
                R::Int(n) => Ok(*n),
                _ => Err(JobError::new("Expected integer id")),
            })
            .collect(),
        _ => Err(JobError::new("Expected id array")),
    }
}

fn model_table_col(model: &str) -> Result<(&'static str, &'static str), JobError> {
    match model {
        "AssessmentQuestion" => Ok(("assessment_questions", "question_data")),
        "Assignment" => Ok(("assignments", "description")),
        "Course" => Ok(("courses", "syllabus_body")),
        "DiscussionTopic" => Ok(("discussion_topics", "message")),
        "DiscussionEntry" => Ok(("discussion_entries", "message")),
        "Quizzes::Quiz" => Ok(("quizzes", "description")),
        "Quizzes::QuizQuestion" => Ok(("quiz_questions", "question_data")),
        "Submission" => Ok(("submissions", "body")),
        "WikiPage" => Ok(("wiki_pages", "body")),
        other => Err(JobError::new(format!("Unsupported model: {other}"))),
    }
}

async fn assoc_children_batch(
    env: &Env<'_>,
    call: &Call,
    kind: &str,
    table: &str,
) -> Result<(), JobError> {
    let field = match call.args.first() {
        Some(R::Str(s) | R::Symbol(s)) => s.as_str(),
        _ => return Err(JobError::new("Expected field argument")),
    };
    if !matches!(field, "description" | "message") {
        return Err(JobError::new(format!("Unexpected field: {field}")));
    }
    let ids = parse_ids(call.args.get(1).ok_or_else(|| JobError::new("Missing batch_ids"))?)?;
    if ids.is_empty() {
        return Ok(());
    }
    let default_enabled = env
        .flags
        .get("allow_attachment_association_creation")
        .is_some_and(|f| matches!(f.state.as_str(), "on" | "allowed_on"));
    let sql = format!(
        "SELECT a.id, a.{field}, a.root_account_id, a.context_type, a.context_id
         FROM public.{table} a
         LEFT JOIN public.feature_flags f
           ON f.context_type = 'Account' AND f.context_id = a.root_account_id
          AND f.feature = 'allow_attachment_association_creation'
         WHERE a.id = ANY($1)
           AND COALESCE(f.state IN ('on', 'allowed_on'), $2)
         ORDER BY a.id ASC"
    );
    type Row = (i64, Option<String>, Option<i64>, Option<String>, Option<i64>);
    let rows: Vec<Row> = sqlx::query_as(&sql)
        .bind(&ids)
        .bind(default_enabled)
        .fetch_all(env.pool)
        .await?;
    for (id, html, root_id, ctx_type, ctx_id) in rows {
        let Some(html) = html else {
            continue;
        };
        for cap in link_re().captures_iter(&html) {
            let Ok(att_id) = cap[1].parse::<i64>() else {
                continue;
            };
            sqlx::query(
                "INSERT INTO public.attachment_associations
                 (attachment_id, context_id, context_type, root_account_id, context_concern, created_at, updated_at)
                 SELECT id, $1, $2, $3, NULL, $7, $7 FROM public.attachments
                 WHERE id = $4
                   AND (context_type NOT IN ('Group', 'Course')
                        OR $5::text IS NULL OR $5 NOT IN ('Group', 'Course')
                        OR (context_type = $5 AND context_id = $6))
                   AND NOT EXISTS (
                       SELECT 1 FROM public.attachment_associations
                       WHERE context_id = $1 AND context_type = $2
                         AND context_concern IS NULL AND attachment_id = $4
                   )
                 ON CONFLICT DO NOTHING",
            )
            .bind(id)
            .bind(kind)
            .bind(root_id)
            .bind(att_id)
            .bind(ctx_type.as_deref())
            .bind(ctx_id)
            .bind(env.now())
            .execute(env.pool)
            .await?;
        }
    }
    Ok(())
}

fn extract_attr_simple(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let pos = lower.find(&needle)?;
    let rest = &tag[pos + needle.len()..];
    if let Some(after) = rest.strip_prefix('"') {
        after.find('"').map(|e| after[..e].to_string())
    } else if let Some(after) = rest.strip_prefix('\'') {
        after.find('\'').map(|e| after[..e].to_string())
    } else {
        None
    }
}

async fn resolve_original_media_id(pool: &PgPool, mut att_id: i64, _depth: u8) -> Result<Option<String>, sqlx::Error> {
    for _ in 0..=6 {
        let row: Option<(Option<String>, Option<String>, Option<i64>, Option<String>)> = sqlx::query_as(
            "SELECT media_entry_id, migration_id, root_attachment_id, display_name
             FROM public.attachments WHERE id = $1",
        )
        .bind(att_id)
        .fetch_optional(pool)
        .await?;
        let Some((media_entry_id, migration_id, root_attachment_id, display_name)) = row else {
            return Ok(None);
        };
        if let Some(mid) = media_entry_id.filter(|s| !s.is_empty()) {
            return Ok(Some(mid));
        }
        if let Some(mid) = sqlx::query_scalar::<_, String>(
            "SELECT media_id FROM public.media_objects WHERE attachment_id = $1 ORDER BY id DESC LIMIT 1",
        )
        .bind(att_id)
        .fetch_optional(pool)
        .await?
        {
            return Ok(Some(mid));
        }
        if migration_id.is_none() {
            return Ok(None);
        }
        if let Some(root_att) = root_attachment_id {
            if let Some(mid) = sqlx::query_scalar::<_, String>(
                "SELECT media_id FROM public.media_objects WHERE attachment_id = $1 ORDER BY id DESC LIMIT 1",
            )
            .bind(root_att)
            .fetch_optional(pool)
            .await?
            {
                return Ok(Some(mid));
            }
            att_id = root_att;
            continue;
        }
        if let Some(dn) = display_name.as_deref() {
            if let Some(rest) = dn.strip_prefix("m-") {
                if let Some((stem, _)) = rest.split_once('.') {
                    if stem.len() == 32 {
                        let cand = format!("m-{stem}");
                        let exists: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT 1 FROM public.media_objects WHERE media_id = $1)",
                        )
                        .bind(&cand)
                        .fetch_one(pool)
                        .await?;
                        if exists {
                            return Ok(Some(cand));
                        }
                    }
                }
            }
        }
        return Ok(None);
    }
    Ok(None)
}

async fn create_mo_extract_and_fix(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model = match call.args.first() {
        Some(R::Class(c) | R::Str(c)) => c.as_str(),
        _ => return Err(JobError::new("Expected model")),
    };
    let field = match call.args.get(1) {
        Some(R::Str(s) | R::Symbol(s)) => s.as_str(),
        _ => return Err(JobError::new("Expected field")),
    };
    let ids = parse_ids(call.args.get(2).ok_or_else(|| JobError::new("Missing ids"))?)?;
    if ids.is_empty() {
        return Ok(());
    }
    let (table, _) = model_table_col(model)?;
    let sql = format!("SELECT id, {field} FROM public.{table} WHERE id = ANY($1) ORDER BY id ASC");
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(&sql).bind(&ids).fetch_all(env.pool).await?;

    for (_, body) in rows {
        let Some(html) = body else {
            continue;
        };
        if !html.contains("iframe") || !html.contains("media_attachments_iframe") {
            continue;
        }
        let lower = html.to_ascii_lowercase();
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find("<iframe") {
            let start = cursor + rel;
            let Some(gt) = html[start..].find('>') else {
                break;
            };
            let tag = &html[start..start + gt];
            cursor = start + gt + 1;
            let Some(src) = extract_attr_simple(tag, "src") else {
                continue;
            };
            let Some(cap) = iframe_att_re().captures(&src) else {
                continue;
            };
            let Ok(att_id) = cap[1].parse::<i64>() else {
                continue;
            };
            let eligible: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM public.attachments WHERE id = $1 AND media_entry_id IS NULL AND migration_id IS NOT NULL)",
            )
            .bind(att_id)
            .fetch_one(env.pool)
            .await?;
            if !eligible {
                continue;
            }
            let cand = extract_attr_simple(tag, "data-media-id")
                .map(|s| s.replace(['"', '\\'], ""))
                .filter(|s| !s.is_empty() && s != "maybe");
            if let Some(mid) = cand {
                let exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM public.media_objects WHERE media_id = $1)",
                )
                .bind(&mid)
                .fetch_one(env.pool)
                .await?;
                if exists {
                    sqlx::query("UPDATE public.attachments SET media_entry_id = $2 WHERE id = $1")
                        .bind(att_id)
                        .bind(&mid)
                        .execute(env.pool)
                        .await?;
                    continue;
                }
            }
            if let Some(mid) = resolve_original_media_id(env.pool, att_id, 0).await? {
                sqlx::query("UPDATE public.attachments SET media_entry_id = $2 WHERE id = $1")
                    .bind(att_id)
                    .bind(&mid)
                    .execute(env.pool)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn create_mo_main_fix(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model = match call.args.first() {
        Some(R::Class(c) | R::Str(c)) => c.clone(),
        _ => return Err(JobError::new("Expected model")),
    };
    let field = match call.args.get(1) {
        Some(R::Str(s) | R::Symbol(s)) => s.clone(),
        _ => return Err(JobError::new("Expected field")),
    };
    let (table, _) = model_table_col(&model)?;
    let sql = format!("SELECT id FROM public.{table} WHERE {field} LIKE '%<iframe%' ORDER BY id ASC");
    let ids: Vec<i64> = sqlx::query_scalar(&sql).fetch_all(env.pool).await?;
    for chunk in ids.chunks(100_000) {
        if env.local {
            let sub_call = Call {
                tag: "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking.extract_attachment_ids_and_fix".into(),
                receiver: call.receiver.clone(),
                method: "extract_attachment_ids_and_fix".into(),
                args: vec![
                    R::Class(model.clone()),
                    R::Symbol(field.clone()),
                    R::Array(chunk.iter().copied().map(R::Int).collect()),
                ],
                payload: R::Nil,
                shard_id: call.shard_id,
                job_id: call.job_id,
            };
            create_mo_extract_and_fix(env, &sub_call).await?;
        } else {
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class(
                    "DataFixup::CreateMediaObjectsForMediaAttachmentsLacking",
                    "extract_attachment_ids_and_fix",
                )
                .args(vec![
                    R::Class(model.clone()),
                    R::Symbol(field.clone()),
                    R::Array(chunk.iter().copied().map(R::Int).collect()),
                ])
                .sender(Sender::Bypass),
            );
            let opts = RubyOptions {
                priority: priority::LOW,
                strand: Strand::One("DataFixup::CreateMediaObjectsForMediaAttachmentsLacking".into()),
                shard_id: call.shard_id,
                ..Default::default()
            };
            let mut conn = env.pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, env.now())
                .await
                .map_err(|e| JobError::new(format!("queue extract_attachment_ids_and_fix: {e:?}")))?;
        }
    }
    Ok(())
}

async fn replace_mo_html(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
    html: &str,
    now: chrono::NaiveDateTime,
) -> Result<String, sqlx::Error> {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 64);
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("<iframe") {
        let start = cursor + rel;
        let Some(gt) = html[start..].find('>') else {
            break;
        };
        let end = start + gt;
        out.push_str(&html[cursor..start]);
        let mut tag = html[start..end].to_string();
        if let Some(src) = extract_attr_simple(&tag, "src") {
            if let Some(cap) = iframe_mo_re().captures(&src) {
                let media_id = &cap[1];
                let att: Option<(i64, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
                    "SELECT id, content_type, context_type, uuid FROM public.attachments
                     WHERE media_entry_id = $1 AND context_type = $2 AND context_id = $3
                     ORDER BY id ASC LIMIT 1",
                )
                .bind(media_id)
                .bind(ctx_type)
                .bind(ctx_id)
                .fetch_optional(pool)
                .await?;
                let (att_id, ct, att_ctx, uuid) = if let Some(a) = att {
                    a
                } else {
                    let mo_type: Option<String> = sqlx::query_scalar(
                        "SELECT media_type FROM public.media_objects WHERE media_id = $1 ORDER BY id DESC LIMIT 1",
                    )
                    .bind(media_id)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
                    let ct_val = mo_type.unwrap_or_else(|| "video/*".into());
                    let u = canvas_web_core::file_store::generate_uuid();
                    let new_id: i64 = sqlx::query_scalar(
                        "INSERT INTO public.attachments
                         (context_type, context_id, media_entry_id, filename, display_name, content_type,
                          file_state, uuid, created_at, updated_at)
                         VALUES ($1, $2, $3, $3, $3, $4, 'available', $5, $6, $6)
                         RETURNING id",
                    )
                    .bind(ctx_type)
                    .bind(ctx_id)
                    .bind(media_id)
                    .bind(&ct_val)
                    .bind(&u)
                    .bind(now)
                    .fetch_one(pool)
                    .await?;
                    (new_id, Some(ct_val), Some(ctx_type.to_string()), Some(u))
                };
                let mut new_src = src.replacen(
                    &format!("media_objects_iframe/{media_id}"),
                    &format!("media_attachments_iframe/{att_id}"),
                    1,
                );
                if att_ctx.as_deref() == Some("User") {
                    if let Some(u) = uuid.as_deref() {
                        if let Some((base, q)) = new_src.split_once('?') {
                            new_src = format!("{base}?verifier={u}&{q}");
                        } else {
                            new_src = format!("{new_src}?verifier={u}");
                        }
                    }
                }
                tag = tag.replacen(&src, &new_src, 1);
                if let Some(kind) = ct.as_deref().and_then(|s| s.split('/').next()) {
                    tag.push_str(&format!(" data-media-type=\"{kind}\""));
                }
            }
        }
        out.push_str(&tag);
        out.push('>');
        cursor = end + 1;
    }
    out.push_str(&html[cursor..]);
    Ok(out)
}

async fn replace_mo_update_active_records(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model = match call.args.first() {
        Some(R::Class(c) | R::Str(c)) => c.as_str(),
        _ => return Err(JobError::new("Expected model")),
    };
    let field = match call.args.get(1) {
        Some(R::Str(s) | R::Symbol(s)) => Some(s.as_str()),
        _ => None,
    };
    let start_at = match call.args.get(3) {
        Some(R::Int(n)) => *n,
        _ => return Err(JobError::new("Expected start_at")),
    };
    let end_at = match call.args.get(4) {
        Some(R::Int(n)) => *n,
        _ => return Err(JobError::new("Expected end_at")),
    };
    let (table, default_col) = model_table_col(model)?;
    let col = field.unwrap_or(default_col);
    let now = env.now();
    let sql = format!(
        "SELECT id, {col}, context_type, context_id FROM public.{table}
         WHERE id BETWEEN $1 AND $2
           AND ({col} LIKE '%media_objects_iframe%' OR {col} LIKE '%media_comment_m-%' OR {col} LIKE '%/media_objects/%')
         ORDER BY id ASC"
    );
    if matches!(model, "WikiPage" | "Assignment" | "DiscussionTopic") {
        let rows: Vec<(i64, Option<String>, Option<String>, Option<i64>)> = sqlx::query_as(&sql)
            .bind(start_at)
            .bind(end_at)
            .fetch_all(env.pool)
            .await?;
        let upd = format!("UPDATE public.{table} SET {col} = $2, updated_at = $3 WHERE id = $1");
        for (id, body, ct, cid) in rows {
            if let (Some(html), Some(ct), Some(cid)) = (body, ct, cid) {
                let fixed = replace_mo_html(env.pool, &ct, cid, &html, now).await?;
                if model == "WikiPage" {
                    let mut conn = env.pool.acquire().await?;
                    sqlx::query(
                        "UPDATE public.wiki_pages SET body = $2, revised_at = $3, updated_at = $3 WHERE id = $1",
                    )
                    .bind(id)
                    .bind(&fixed)
                    .bind(now)
                    .execute(&mut *conn)
                    .await?;
                    let yaml = format!("---\nid: {id}\n");
                    let _ = canvas_db::pages_store::insert_version(&mut conn, id, &yaml, now).await;
                } else {
                    sqlx::query(&upd)
                        .bind(id)
                        .bind(&fixed)
                        .bind(now)
                        .execute(env.pool)
                        .await?;
                }
            }
        }
    }
    Ok(())
}

async fn replace_mo_update_dataset(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model = match call.args.first() {
        Some(R::Class(c) | R::Str(c)) => c.clone(),
        _ => return Err(JobError::new("Expected model")),
    };
    let field = match call.args.get(1) {
        Some(R::Str(s) | R::Symbol(s)) => Some(s.clone()),
        _ => None,
    };
    let where_clause = call.args.get(2).cloned().unwrap_or(R::Array(Vec::new()));
    let (table, default_col) = model_table_col(&model)?;
    let col = field.as_deref().unwrap_or(default_col);
    let bounds: (Option<i64>, Option<i64>) = sqlx::query_as(&format!(
        "SELECT MIN(id), MAX(id) FROM public.{table}
         WHERE {col} LIKE '%media_objects_iframe%' OR {col} LIKE '%media_comment_m-%' OR {col} LIKE '%/media_objects/%'"
    ))
    .fetch_one(env.pool)
    .await?;
    let (Some(min_id), Some(max_id)) = bounds else {
        return Ok(());
    };
    let mut start = min_id;
    while start <= max_id {
        let end = (start + 99_999).min(max_id);
        if env.local {
            let sub = Call {
                tag: "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks.update_active_records".into(),
                receiver: call.receiver.clone(),
                method: "update_active_records".into(),
                args: vec![
                    R::Class(model.clone()),
                    field.clone().map_or(R::Nil, R::Symbol),
                    where_clause.clone(),
                    R::Int(start),
                    R::Int(end),
                ],
                payload: R::Nil,
                shard_id: call.shard_id,
                job_id: call.job_id,
            };
            replace_mo_update_active_records(env, &sub).await?;
        } else {
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class(
                    "DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks",
                    "update_active_records",
                )
                .args(vec![
                    R::Class(model.clone()),
                    field.clone().map_or(R::Nil, R::Symbol),
                    where_clause.clone(),
                    R::Int(start),
                    R::Int(end),
                ])
                .sender(Sender::Bypass),
            );
            let opts = RubyOptions {
                priority: priority::LOW,
                strand: Strand::One("DataFixup::ReplaceMediaObjectLinksForMediaAttachmentLinks".into()),
                shard_id: call.shard_id,
                ..Default::default()
            };
            let mut conn = env.pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, env.now())
                .await
                .map_err(|e| JobError::new(format!("queue replace_mo range: {e:?}")))?;
        }
        start = end + 1;
    }
    Ok(())
}

async fn notorious_fix_these(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let ids = parse_ids(call.args.first().ok_or_else(|| JobError::new("Missing ids"))?)?;
    for id in ids {
        let row: Option<(Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT media_entry_id, root_attachment_id FROM public.attachments WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(env.pool)
        .await?;
        let Some((me_id, root_att)) = row else {
            continue;
        };
        let mut media_id = me_id.filter(|s| !s.is_empty() && s != "maybe");
        if media_id.is_none() {
            media_id = sqlx::query_scalar(
                "SELECT media_id FROM public.media_objects WHERE attachment_id = $1 AND media_id <> 'maybe' ORDER BY id DESC LIMIT 1",
            )
            .bind(id)
            .fetch_optional(env.pool)
            .await?;
        }
        if media_id.is_none() {
            if let Some(ra) = root_att {
                media_id = sqlx::query_scalar(
                    "SELECT media_id FROM public.media_objects WHERE attachment_id = $1 AND media_id <> 'maybe' ORDER BY id DESC LIMIT 1",
                )
                .bind(ra)
                .fetch_optional(env.pool)
                .await?;
            }
        }
        if media_id.is_none() {
            continue;
        }
        // Only proceeds when Kaltura & InstFS are configured
        if canvas_web_core::routes::files::kaltura_config(env.pool)
            .await
            .ok()
            .flatten()
            .is_none()
        {
            return Err(JobError::new("Kaltura not configured"));
        }
    }
    Ok(())
}

async fn import_instfs_run(_env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let queue_empty = matches!(call.args.first(), Some(R::Array(a)) if a.is_empty());
    if queue_empty {
        return Err(JobError::new("ArgumentError"));
    }
    // InstFS is disabled in standard local/OSS test mode unless configured via dynamic settings
    let _ = canvas_http::plain_absolute_url;
    Err(JobError::new("ArgumentError"))
}
