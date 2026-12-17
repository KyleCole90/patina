//! Media-iframe DataFixup jobs:
//! - DataFixup::AddMediaDataAttributeToIframes.update_active_records
//! - DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes.update_active_records
//! - DataFixup::SetSizingForMediaAttachmentIframes.{update_dataset,update_active_records}
use crate::job_handlers::Call;
use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use canvas_jobs::worker::{Env, JobError};
use regex::Regex;
use sqlx::PgPool;
use std::sync::OnceLock;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "DataFixup::AddMediaDataAttributeToIframes.update_active_records" => {
            run_update_active_records(env, call, Mode::AddMediaType).await
        }
        "DataFixup::AddMediaIdAndStyleDisplayAttributesToIframes.update_active_records" => {
            run_update_active_records(env, call, Mode::AddMediaIdAndDisplay).await
        }
        "DataFixup::SetSizingForMediaAttachmentIframes.update_dataset" => {
            set_sizing_update_dataset(env, call).await
        }
        "DataFixup::SetSizingForMediaAttachmentIframes.update_active_records" => {
            set_sizing_update_active_records(env, call).await
        }
        _ => Err(JobError::new(format!("Unhandled fixup_iframes job: {}", call.tag))),
    }
}

#[derive(Clone, Copy)]
enum Mode {
    AddMediaType,
    AddMediaIdAndDisplay,
    SetSizing,
}

fn media_iframe_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:.*/)?media_attachments_iframe/([^/?]*)").unwrap())
}

fn model_table(model: &str) -> Result<(&'static str, &'static str), JobError> {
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

fn extract_attr(tag: &str, name: &str) -> Option<(usize, usize, String)> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let mut idx = 0;
    while let Some(pos) = lower[idx..].find(&needle) {
        let abs = idx + pos;
        if abs > 0 {
            let prev = lower.as_bytes()[abs - 1];
            if prev.is_ascii_alphanumeric() || prev == b'-' || prev == b'_' {
                idx = abs + needle.len();
                continue;
            }
        }
        let val_start = abs + needle.len();
        let rest = &tag[val_start..];
        if let Some(after) = rest.strip_prefix('"') {
            if let Some(end) = after.find('"') {
                return Some((val_start + 1, val_start + 1 + end, after[..end].to_string()));
            }
        } else if let Some(after) = rest.strip_prefix('\'') {
            if let Some(end) = after.find('\'') {
                return Some((val_start + 1, val_start + 1 + end, after[..end].to_string()));
            }
        }
        break;
    }
    None
}

async fn fix_html(pool: &PgPool, html: &str, mode: Mode) -> Result<String, sqlx::Error> {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 64);
    let mut cursor = 0usize;

    while let Some(rel) = lower[cursor..].find("<iframe") {
        let start = cursor + rel;
        let Some(gt_rel) = html[start..].find('>') else {
            break;
        };
        let end = start + gt_rel; // index of '>'
        out.push_str(&html[cursor..start]);
        let mut tag = html[start..end].to_string();

        match mode {
            Mode::AddMediaType => {
                if let Some((_, _, src)) = extract_attr(&tag, "src") {
                    if let Some(cap) = media_iframe_re().captures(&src) {
                        if extract_attr(&tag, "data-media-id").is_none()
                            && extract_attr(&tag, "data-media-type").is_none()
                        {
                            let att_id: i64 = cap[1].parse().unwrap_or(0);
                            let ct: Option<String> = sqlx::query_scalar(
                                "SELECT content_type FROM public.attachments WHERE id = $1 ORDER BY id DESC LIMIT 1",
                            )
                            .bind(att_id)
                            .fetch_optional(pool)
                            .await?
                            .flatten();
                            let mut kind = ct
                                .as_deref()
                                .and_then(|s| s.split('/').next())
                                .filter(|s| !s.is_empty() && *s != "unknown")
                                .map(str::to_string);
                            if kind.is_none() {
                                let mo_type: Option<String> = sqlx::query_scalar(
                                    "SELECT media_type FROM public.media_objects WHERE attachment_id = $1 ORDER BY id DESC LIMIT 1",
                                )
                                .bind(att_id)
                                .fetch_optional(pool)
                                .await?
                                .flatten();
                                kind = mo_type
                                    .as_deref()
                                    .and_then(|s| s.split('/').next())
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string);
                            }
                            let final_type = kind.unwrap_or_else(|| "video".into());
                            tag.push_str(&format!(" data-media-type=\"{final_type}\""));
                        }
                    }
                }
            }
            Mode::AddMediaIdAndDisplay => {
                if let Some((_, _, src)) = extract_attr(&tag, "src") {
                    if let Some(cap) = media_iframe_re().captures(&src) {
                        if extract_attr(&tag, "data-media-id").is_none()
                            && extract_attr(&tag, "data-media-type").is_some()
                        {
                            let att_id: i64 = cap[1].parse().unwrap_or(0);
                            let media_id: Option<String> = sqlx::query_scalar(
                                "SELECT media_entry_id FROM public.attachments WHERE id = $1 ORDER BY id DESC LIMIT 1",
                            )
                            .bind(att_id)
                            .fetch_optional(pool)
                            .await?
                            .flatten();
                            if let Some((s_start, s_end, existing_style)) =
                                extract_attr(&tag, "style")
                            {
                                if !existing_style.contains("display:") {
                                    let suffix = if existing_style.trim().ends_with(';') {
                                        " display: inline-block;"
                                    } else {
                                        "; display: inline-block;"
                                    };
                                    let new_style = format!("{existing_style}{suffix}");
                                    tag.replace_range(s_start..s_end, &new_style);
                                }
                            }
                            if let Some(mid) = media_id {
                                tag.push_str(&format!(" data-media-id=\"{mid}\""));
                            }
                        }
                    }
                }
            }
            Mode::SetSizing => {
                if let Some((s_start, s_end, existing_style)) = extract_attr(&tag, "style") {
                    if existing_style.contains("width: px; height: px;")
                        || existing_style.contains("width:px; height:px;")
                    {
                        let rewritten = existing_style
                            .replace("width: px; height: px;", "width: 320px; height: 14.25rem;")
                            .replace("width:px; height:px;", "width: 320px; height: 14.25rem;");
                        tag.replace_range(s_start..s_end, &rewritten);
                    }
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

async fn rewrite_question_yaml(pool: &PgPool, raw: &str, mode: Mode) -> Result<String, sqlx::Error> {
    let Ok(mut doc) = yaml::decode(raw) else {
        return Ok(raw.to_string());
    };
    if let Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) = &mut doc {
        for (k, v) in pairs.iter_mut() {
            if matches!(k, Y::Str(s) | Y::Symbol(s) if s == "question_text") {
                if let Y::Str(s) = v {
                    *s = fix_html(pool, s, mode).await?;
                }
            } else if matches!(k, Y::Str(s) | Y::Symbol(s) if s == "answers") {
                if let Y::Array(arr) = v {
                    for ans in arr.iter_mut() {
                        if let Y::Hash(ap) | Y::HashWithIndifferentAccess(ap) = ans {
                            for (ak, av) in ap.iter_mut() {
                                if matches!(ak, Y::Str(s) | Y::Symbol(s) if s == "text") {
                                    if let Y::Str(s) = av {
                                        *s = fix_html(pool, s, mode).await?;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(yaml::encode(&doc))
}

async fn update_ids(
    pool: &PgPool,
    model: &str,
    field: Option<&str>,
    ids: &[i64],
    mode: Mode,
) -> Result<(), JobError> {
    if ids.is_empty() {
        return Ok(());
    }
    let (table, default_col) = model_table(model)?;
    let col = field.unwrap_or(default_col);
    if !matches!(
        col,
        "question_data" | "description" | "syllabus_body" | "message" | "body"
    ) {
        return Err(JobError::new(format!("Unsupported column: {col}")));
    }

    if model == "Quizzes::Quiz" {
        let rows: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, description, quiz_data FROM public.quizzes WHERE id = ANY($1) ORDER BY id ASC",
        )
        .bind(ids)
        .fetch_all(pool)
        .await?;
        for (id, desc, qdata) in rows {
            if let Some(d) = desc {
                let fixed = fix_html(pool, &d, mode).await?;
                sqlx::query("UPDATE public.quizzes SET description = $2 WHERE id = $1")
                    .bind(id)
                    .bind(&fixed)
                    .execute(pool)
                    .await?;
            }
            if let Some(raw) = qdata {
                if let Ok(mut doc) = yaml::decode(&raw) {
                    if let Y::Array(qs) = &mut doc {
                        for q in qs.iter_mut() {
                            if let Y::Hash(qp) | Y::HashWithIndifferentAccess(qp) = q {
                                for (k, v) in qp.iter_mut() {
                                    if matches!(k, Y::Str(s) | Y::Symbol(s) if s == "question_text") {
                                        if let Y::Str(s) = v {
                                            *s = fix_html(pool, s, mode).await?;
                                        }
                                    } else if matches!(k, Y::Str(s) | Y::Symbol(s) if s == "answers") {
                                        if let Y::Array(arr) = v {
                                            for ans in arr.iter_mut() {
                                                if let Y::Hash(ap) | Y::HashWithIndifferentAccess(ap) = ans {
                                                    for (ak, av) in ap.iter_mut() {
                                                        if matches!(ak, Y::Str(s) | Y::Symbol(s) if s == "text") {
                                                            if let Y::Str(s) = av {
                                                                *s = fix_html(pool, s, mode).await?;
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    sqlx::query("UPDATE public.quizzes SET quiz_data = $2 WHERE id = $1")
                        .bind(id)
                        .bind(yaml::encode(&doc))
                        .execute(pool)
                        .await?;
                }
            }
        }
        return Ok(());
    }

    let select_sql = format!("SELECT id, {col} FROM public.{table} WHERE id = ANY($1) ORDER BY id ASC");
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(&select_sql)
        .bind(ids)
        .fetch_all(pool)
        .await?;
    let update_sql = format!("UPDATE public.{table} SET {col} = $2 WHERE id = $1");
    for (id, val) in rows {
        let Some(content) = val else {
            continue;
        };
        let fixed = if model == "AssessmentQuestion" || model == "Quizzes::QuizQuestion" {
            rewrite_question_yaml(pool, &content, mode).await?
        } else {
            fix_html(pool, &content, mode).await?
        };
        sqlx::query(&update_sql)
            .bind(id)
            .bind(&fixed)
            .execute(pool)
            .await?;
    }
    Ok(())
}

fn parse_model_name(v: &R) -> Result<String, JobError> {
    match v {
        R::Class(c) | R::Str(c) | R::Symbol(c) => Ok(c.clone()),
        _ => Err(JobError::new("Expected model class argument")),
    }
}

fn parse_field_name(v: Option<&R>) -> Option<String> {
    match v {
        Some(R::Str(s) | R::Symbol(s)) => Some(s.clone()),
        _ => None,
    }
}

fn parse_id_batch(v: &R) -> Result<Vec<i64>, JobError> {
    match v {
        R::Array(items) => items
            .iter()
            .map(|x| match x {
                R::Int(n) => Ok(*n),
                _ => Err(JobError::new("Expected integer id in batch")),
            })
            .collect(),
        _ => Err(JobError::new("Expected batch id array")),
    }
}

async fn run_update_active_records(env: &Env<'_>, call: &Call, mode: Mode) -> Result<(), JobError> {
    let model = parse_model_name(call.args.first().ok_or_else(|| JobError::new("Missing model"))?)?;
    let field = parse_field_name(call.args.get(1));
    let batch = parse_id_batch(call.args.get(2).ok_or_else(|| JobError::new("Missing batch"))?)?;
    update_ids(env.pool, &model, field.as_deref(), &batch, mode).await
}

async fn set_sizing_update_active_records(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model = parse_model_name(call.args.first().ok_or_else(|| JobError::new("Missing model"))?)?;
    let field = parse_field_name(call.args.get(1));
    // arg 2 is where_clause, arg 3 is batch
    let batch = parse_id_batch(call.args.get(3).ok_or_else(|| JobError::new("Missing batch"))?)?;
    update_ids(env.pool, &model, field.as_deref(), &batch, Mode::SetSizing).await
}

async fn set_sizing_update_dataset(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model = parse_model_name(call.args.first().ok_or_else(|| JobError::new("Missing model"))?)?;
    let field = parse_field_name(call.args.get(1));
    let (table, default_col) = model_table(&model)?;
    let col = field.as_deref().unwrap_or(default_col);

    let ids: Vec<i64> = if model == "Quizzes::Quiz" {
        sqlx::query_scalar(
            "SELECT id FROM public.quizzes
             WHERE description LIKE '%width:px; height:px;%'
                OR quiz_data LIKE '%width:px; height:px;%'
                OR description LIKE '%width: px; height: px;%'
                OR quiz_data LIKE '%width: px; height: px;%'
             ORDER BY id ASC",
        )
        .fetch_all(env.pool)
        .await?
    } else {
        let sql = format!(
            "SELECT id FROM public.{table}
             WHERE {col} LIKE '%width:px; height:px;%' OR {col} LIKE '%width: px; height: px;%'
             ORDER BY id ASC"
        );
        sqlx::query_scalar(&sql).fetch_all(env.pool).await?
    };

    for chunk in ids.chunks(1000) {
        if env.local {
            update_ids(env.pool, &model, field.as_deref(), chunk, Mode::SetSizing).await?;
        } else {
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class(
                    "DataFixup::SetSizingForMediaAttachmentIframes",
                    "update_active_records",
                )
                .args(vec![
                    R::Class(model.clone()),
                    field.clone().map_or(R::Nil, R::Symbol),
                    R::Array(vec![
                        R::Str(format!("{col} LIKE ? OR {col} LIKE ?")),
                        R::Str("%width:px; height:px;%".into()),
                        R::Str("%width: px; height: px;%".into()),
                    ]),
                    R::Array(chunk.iter().copied().map(R::Int).collect()),
                ])
                .sender(Sender::Bypass),
            );
            let opts = RubyOptions {
                priority: priority::LOW,
                strand: Strand::One("DataFixup::SetSizingForMediaAttachmentIframes".into()),
                shard_id: call.shard_id,
                ..Default::default()
            };
            let mut conn = env.pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, env.now())
                .await
                .map_err(|e| JobError::new(format!("queue set_sizing batch: {e:?}")))?;
        }
    }
    Ok(())
}
