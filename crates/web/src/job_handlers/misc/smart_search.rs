//! SmartSearch.{index_course,delete_old_embeddings} and
//! {Assignment,DiscussionTopic,Announcement,WikiPage}#generate_embeddings.
use crate::job_handlers::Call;
use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::queue::priority;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::routes::discussions::llm_summary::{
    CredsLookup, load_bedrock_creds, post_model, strip_tags,
};
use serde_json::json;

const EMBEDDING_VERSION: i32 = 2;
const CHUNK_MAX_LENGTH: usize = 1500;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "SmartSearch.delete_old_embeddings" => {
            let course_id = course_arg(call)?;
            delete_old_embeddings(env, course_id).await
        }
        "SmartSearch.index_course" => {
            let course_id = course_arg(call)?;
            index_course(env, call, course_id).await
        }
        "Assignment#generate_embeddings" => {
            let id = receiver_id(call, "Assignment")?;
            generate_for_assignment(env, id).await
        }
        "DiscussionTopic#generate_embeddings" | "Announcement#generate_embeddings" => {
            let id = match &call.receiver {
                R::ActiveRecord { class, id }
                    if class == "DiscussionTopic" || class == "Announcement" =>
                {
                    *id
                }
                _ => return Err(JobError::new("Expected DiscussionTopic/Announcement receiver")),
            };
            generate_for_discussion(env, id).await
        }
        "WikiPage#generate_embeddings" => {
            let id = receiver_id(call, "WikiPage")?;
            generate_for_wiki_page(env, id).await
        }
        _ => Err(JobError::new(format!("Unhandled smart_search job: {}", call.tag))),
    }
}

fn course_arg(call: &Call) -> Result<i64, JobError> {
    match call.args.first() {
        Some(R::ActiveRecord { class, id }) if class == "Course" => Ok(*id),
        Some(R::Int(id)) => Ok(*id),
        _ => Err(JobError::new("Expected Course argument")),
    }
}

fn receiver_id(call: &Call, expected: &str) -> Result<i64, JobError> {
    match &call.receiver {
        R::ActiveRecord { class, id } if class == expected => Ok(*id),
        _ => Err(JobError::new(format!("Expected {expected} receiver"))),
    }
}

fn html_to_text(html: Option<&str>) -> String {
    let raw = html.unwrap_or("");
    if raw.is_empty() {
        return String::new();
    }
    strip_tags(raw)
}

fn chunk_content(content_type: &str, title: &str, body_html: Option<&str>) -> Vec<String> {
    let label = match content_type {
        "Announcement" => "Announcement",
        "Assignment" => "Assignment",
        "DiscussionTopic" => "Discussion Topic",
        "WikiPage" => "Page",
        _ => "Unknown Content Type",
    };
    let header = format!("{label}: {title}");
    let content = html_to_text(body_html);
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= CHUNK_MAX_LENGTH {
        return vec![format!("{header}\n{content}")];
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let remaining = &chars[start..];
        let limit = remaining.len().min(CHUNK_MAX_LENGTH);
        // Ruby `remaining_text.rindex(/\b/, max_character_length)`
        let mut split = None;
        for i in (1..=limit).rev() {
            let prev_word = remaining[i - 1].is_alphanumeric() || remaining[i - 1] == '_';
            let cur_word = i < remaining.len() && (remaining[i].is_alphanumeric() || remaining[i] == '_');
            if prev_word != cur_word {
                split = Some(i);
                break;
            }
        }
        let last = match split {
            Some(pos) if pos >= CHUNK_MAX_LENGTH / 2 => pos,
            _ => limit,
        };
        let end_inclusive = (last + 1).min(remaining.len());
        let piece: String = remaining[..end_inclusive].iter().collect();
        chunks.push(format!("{header}\n{piece}"));
        start += end_inclusive;
    }
    chunks
}

async fn embed_document(env: &Env<'_>, input: &str) -> Result<Option<String>, JobError> {
    let test_mode = env.local;
    let CredsLookup::Present(creds) = load_bedrock_creds(test_mode)
        .await
        .map_err(|e| JobError::new(format!("bedrock creds: {e:?}")))?
    else {
        return Err(JobError::new("Bedrock credentials not configured"));
    };
    let body = json!({ "texts": [input], "input_type": "search_document" }).to_string();
    let res = post_model(&creds, "cohere.embed-multilingual-v3", body.as_bytes())
        .await
        .map_err(|e| JobError::new(format!("bedrock error: {e:?}")))?;
    if res.status == 503 {
        return Ok(None);
    }
    if !(200..300).contains(&res.status) {
        return Err(JobError::new(format!(
            "bedrock status {}: {}",
            res.status,
            String::from_utf8_lossy(&res.body)
        )));
    }
    let val: serde_json::Value = serde_json::from_slice(&res.body)
        .map_err(|e| JobError::new(format!("bedrock json: {e}")))?;
    let Some(arr) = val.get("embeddings").and_then(|e| e.get(0)).and_then(|v| v.as_array()) else {
        return Err(JobError::new(format!(
            "bedrock response missing embeddings: {}",
            String::from_utf8_lossy(&res.body)
        )));
    };
    Ok(Some(serde_json::Value::Array(arr.clone()).to_string()))
}

async fn generate_for_assignment(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let row: Option<(Option<String>, Option<String>, i64)> = sqlx::query_as(
        "SELECT title, description, root_account_id FROM public.assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?;
    let Some((title, desc, root_account_id)) = row else {
        return Err(JobError::not_found("Assignment"));
    };
    let now = env.now();
    sqlx::query(
        "DELETE FROM public.assignment_embeddings WHERE assignment_id = $1 AND version = $2",
    )
    .bind(id)
    .bind(EMBEDDING_VERSION)
    .execute(env.pool)
    .await?;
    for chunk in chunk_content("Assignment", title.as_deref().unwrap_or(""), desc.as_deref()) {
        let Some(vec_json) = embed_document(env, &chunk).await? else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO public.assignment_embeddings
             (assignment_id, embedding, version, root_account_id, created_at, updated_at)
             VALUES ($1, $2::text::vector, $3, $4, $5, $5)",
        )
        .bind(id)
        .bind(&vec_json)
        .bind(EMBEDDING_VERSION)
        .bind(root_account_id)
        .bind(now)
        .execute(env.pool)
        .await?;
    }
    Ok(())
}

async fn generate_for_discussion(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let row: Option<(Option<String>, Option<String>, Option<String>, i64)> = sqlx::query_as(
        "SELECT title, message, type, root_account_id FROM public.discussion_topics WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?;
    let Some((title, message, kind, root_account_id)) = row else {
        return Err(JobError::not_found("DiscussionTopic"));
    };
    let class_name = if kind.as_deref() == Some("Announcement") {
        "Announcement"
    } else {
        "DiscussionTopic"
    };
    let now = env.now();
    sqlx::query(
        "DELETE FROM public.discussion_topic_embeddings WHERE discussion_topic_id = $1 AND version = $2",
    )
    .bind(id)
    .bind(EMBEDDING_VERSION)
    .execute(env.pool)
    .await?;
    for chunk in chunk_content(class_name, title.as_deref().unwrap_or(""), message.as_deref()) {
        let Some(vec_json) = embed_document(env, &chunk).await? else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO public.discussion_topic_embeddings
             (discussion_topic_id, embedding, version, root_account_id, created_at, updated_at)
             VALUES ($1, $2::text::vector, $3, $4, $5, $5)",
        )
        .bind(id)
        .bind(&vec_json)
        .bind(EMBEDDING_VERSION)
        .bind(root_account_id)
        .bind(now)
        .execute(env.pool)
        .await?;
    }
    Ok(())
}

async fn generate_for_wiki_page(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let row: Option<(Option<String>, Option<String>, i64)> = sqlx::query_as(
        "SELECT title, body, root_account_id FROM public.wiki_pages WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?;
    let Some((title, body, root_account_id)) = row else {
        return Err(JobError::not_found("WikiPage"));
    };
    let now = env.now();
    sqlx::query(
        "DELETE FROM public.wiki_page_embeddings WHERE wiki_page_id = $1 AND version = $2",
    )
    .bind(id)
    .bind(EMBEDDING_VERSION)
    .execute(env.pool)
    .await?;
    for chunk in chunk_content("WikiPage", title.as_deref().unwrap_or(""), body.as_deref()) {
        let Some(vec_json) = embed_document(env, &chunk).await? else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO public.wiki_page_embeddings
             (wiki_page_id, embedding, version, root_account_id, created_at, updated_at)
             VALUES ($1, $2::text::vector, $3, $4, $5, $5)",
        )
        .bind(id)
        .bind(&vec_json)
        .bind(EMBEDDING_VERSION)
        .bind(root_account_id)
        .bind(now)
        .execute(env.pool)
        .await?;
    }
    Ok(())
}

async fn delete_old_embeddings(env: &Env<'_>, course_id: i64) -> Result<(), JobError> {
    sqlx::query(
        "DELETE FROM public.assignment_embeddings
         WHERE version < $2
           AND assignment_id IN (
               SELECT id FROM public.assignments
               WHERE context_type = 'Course' AND context_id = $1
                 AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
           )",
    )
    .bind(course_id)
    .bind(EMBEDDING_VERSION)
    .execute(env.pool)
    .await?;

    sqlx::query(
        "DELETE FROM public.discussion_topic_embeddings
         WHERE version < $2
           AND discussion_topic_id IN (
               SELECT id FROM public.discussion_topics
               WHERE context_type = 'Course' AND context_id = $1
                 AND workflow_state <> 'deleted'
           )",
    )
    .bind(course_id)
    .bind(EMBEDDING_VERSION)
    .execute(env.pool)
    .await?;

    sqlx::query(
        "DELETE FROM public.wiki_page_embeddings
         WHERE version < $2
           AND wiki_page_id IN (
               SELECT id FROM public.wiki_pages
               WHERE context_type = 'Course' AND context_id = $1
                 AND workflow_state <> 'deleted'
           )",
    )
    .bind(course_id)
    .bind(EMBEDDING_VERSION)
    .execute(env.pool)
    .await?;

    Ok(())
}

async fn index_course(env: &Env<'_>, call: &Call, course_id: i64) -> Result<(), JobError> {
    let settings_row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT settings FROM public.courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(env.pool)
    .await?;
    let Some((settings_raw,)) = settings_row else {
        return Err(JobError::not_found("Course"));
    };
    let mut settings_pairs: Vec<(Y, Y)> = match settings_raw
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
    {
        Some(Y::Hash(pairs)) | Some(Y::HashWithIndifferentAccess(pairs)) => pairs,
        _ => Vec::new(),
    };
    let cur_ver = settings_pairs.iter().find_map(|(k, v)| match (k, v) {
        (Y::Symbol(s) | Y::Str(s), Y::Int(n)) if s == "search_embedding_version" => {
            Some(*n as i32)
        }
        _ => None,
    });
    if cur_ver == Some(EMBEDDING_VERSION) {
        return Ok(());
    }

    // Registered order in Rails: Assignment, DiscussionTopic, WikiPage
    let assignment_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT a.id FROM public.assignments a
         LEFT JOIN public.assignment_embeddings e ON e.assignment_id = a.id
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
         GROUP BY a.id
         HAVING COALESCE(MAX(e.version), 0) < $2
         ORDER BY a.id ASC",
    )
    .bind(course_id)
    .bind(EMBEDDING_VERSION)
    .fetch_all(env.pool)
    .await?;
    for id in assignment_ids {
        generate_for_assignment(env, id).await?;
    }

    let topic_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT d.id FROM public.discussion_topics d
         LEFT JOIN public.discussion_topic_embeddings e ON e.discussion_topic_id = d.id
         WHERE d.context_type = 'Course' AND d.context_id = $1
           AND d.workflow_state <> 'deleted'
         GROUP BY d.id
         HAVING COALESCE(MAX(e.version), 0) < $2
         ORDER BY d.id ASC",
    )
    .bind(course_id)
    .bind(EMBEDDING_VERSION)
    .fetch_all(env.pool)
    .await?;
    for id in topic_ids {
        generate_for_discussion(env, id).await?;
    }

    let page_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT w.id FROM public.wiki_pages w
         LEFT JOIN public.wiki_page_embeddings e ON e.wiki_page_id = w.id
         WHERE w.context_type = 'Course' AND w.context_id = $1
           AND w.workflow_state <> 'deleted'
         GROUP BY w.id
         HAVING COALESCE(MAX(e.version), 0) < $2
         ORDER BY w.id ASC",
    )
    .bind(course_id)
    .bind(EMBEDDING_VERSION)
    .fetch_all(env.pool)
    .await?;
    for id in page_ids {
        generate_for_wiki_page(env, id).await?;
    }

    if let Some((_, val)) = settings_pairs.iter_mut().find(|(k, _)| {
        matches!(k, Y::Symbol(s) | Y::Str(s) if s == "search_embedding_version")
    }) {
        *val = Y::Int(EMBEDDING_VERSION as i64);
    } else {
        settings_pairs.push((
            Y::Symbol("search_embedding_version".into()),
            Y::Int(EMBEDDING_VERSION as i64),
        ));
    }
    let encoded_settings = yaml::encode(&Y::Hash(settings_pairs));
    sqlx::query("UPDATE public.courses SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(course_id)
        .bind(&encoded_settings)
        .bind(env.now())
        .execute(env.pool)
        .await?;

    if env.local {
        delete_old_embeddings(env, course_id).await?;
    } else {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("SmartSearch", "delete_old_embeddings")
                .args(vec![R::ActiveRecord {
                    class: "Course".into(),
                    id: course_id,
                }])
                .sender(Sender::Bypass),
        );
        let opts = RubyOptions {
            priority: priority::LOW,
            shard_id: call.shard_id,
            ..Default::default()
        };
        let mut conn = env.pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("queue delete_old_embeddings: {e:?}")))?;
    }
    Ok(())
}
