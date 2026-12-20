//! YoutubeMigrationService.{scan,perform_conversion,perform_selected_conversions,perform_all_conversions}.
use crate::job_handlers::Call;
use canvas_core::id::IDS_PER_SHARD;
use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::ruby::{RubyValue as R, naive_utc_to_yaml_time};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::{canvas_http, page::services_jwt};
use serde_json::json;

const YOUTUBE_EMBED: &str = "youtube.com/embed/";
const YOUTUBE_NOCOOKIE_EMBED: &str = "youtube-nocookie.com/embed/";

const NEW_QUIZZES_RESOURCES: &[&str] = &[
    "QuizzesNext::Quiz",
    "QuizzesNext::Bank",
    "QuizzesNext::Quiz:Item",
    "QuizzesNext::Quiz:Stimulus",
    "QuizzesNext::Bank:Item",
    "QuizzesNext::Bank:Stimulus",
];

const QUESTION_RCE_FIELDS: &[&str] = &[
    "question_text",
    "correct_comments_html",
    "incorrect_comments_html",
    "neutral_comments_html",
    "more_comments_html",
];

#[derive(Clone, Debug)]
struct Embed {
    path: String,
    src: String,
    width: Option<String>,
    height: Option<String>,
    id: i64,
    resource_type: String,
    field: String,
    resource_group_key: Option<String>,
    content_id: Option<String>,
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "YoutubeMigrationService.scan" => scan(env, call).await,
        "YoutubeMigrationService.perform_conversion" => perform_conversion(env, call).await,
        "YoutubeMigrationService.perform_selected_conversions" => {
            perform_selected_conversions(env, call).await
        }
        "YoutubeMigrationService.perform_all_conversions" => {
            perform_all_conversions(env, call).await
        }
        _ => Err(JobError::new(format!("Unhandled youtube job: {}", call.tag))),
    }
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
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
        let rest = &tag[abs + needle.len()..];
        if let Some(after) = rest.strip_prefix('"') {
            if let Some(end) = after.find('"') {
                return Some(html_unescape(&after[..end]));
            }
        } else if let Some(after) = rest.strip_prefix('\'') {
            if let Some(end) = after.find('\'') {
                return Some(html_unescape(&after[..end]));
            }
        } else {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                .unwrap_or(rest.len());
            return Some(html_unescape(&rest[..end]));
        }
        break;
    }
    None
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn html_escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Scan HTML fragment for `<iframe src="...youtube[.com|-nocookie.com]/embed/...">`
/// matching Nokogiri::HTML5 XPath format (`/html/body/iframe`, `/html/body/p/iframe`, etc.).
fn scan_html_embeds(html: &str) -> Vec<(String, String, Option<String>, Option<String>)> {
    if html.trim().is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<(String, std::collections::HashMap<String, usize>)> =
        vec![("html".into(), Default::default()), ("body".into(), Default::default())];
    let mut top_counts: std::collections::HashMap<String, usize> = Default::default();
    let void_tags = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            if let Some(end) = html[i + 4..].find("-->") {
                i = i + 4 + end + 3;
                continue;
            }
            break;
        }
        let Some(rel_end) = html[i..].find('>') else {
            break;
        };
        let tag_raw = &html[i + 1..i + rel_end];
        let trimmed = tag_raw.trim();
        i += rel_end + 1;

        if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('?') {
            continue;
        }
        if let Some(close) = trimmed.strip_prefix('/') {
            let name = close
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if let Some(pos) = stack.iter().rposition(|(n, _)| *n == name) {
                if pos >= 2 {
                    stack.truncate(pos);
                }
            }
            continue;
        }
        let self_closing = trimmed.ends_with('/');
        let name = trimmed
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.is_empty() || name == "html" || name == "body" || name == "head" {
            continue;
        }
        let counts = if let Some((_, c)) = stack.last_mut() {
            c
        } else {
            &mut top_counts
        };
        let idx = counts.entry(name.clone()).or_insert(0);
        *idx += 1;
        let sibling_index = *idx;

        if name == "iframe" {
            if let Some(src) = extract_attr(trimmed, "src") {
                if src.contains(YOUTUBE_NOCOOKIE_EMBED) || src.contains(YOUTUBE_EMBED) {
                    let mut path = String::new();
                    for (anc, _) in &stack {
                        path.push('/');
                        path.push_str(anc);
                    }
                    path.push_str("/iframe");
                    if sibling_index > 1 {
                        path.push_str(&format!("[{sibling_index}]"));
                    }
                    let width = extract_attr(trimmed, "width");
                    let height = extract_attr(trimmed, "height");
                    out.push((path, src, width, height));
                }
            }
        }
        if !self_closing && !void_tags.contains(&name.as_str()) {
            // Note: in HTML5, `<p>` cannot wrap `<iframe>`? Actually `<p><iframe></p>` is valid in HTML5!
            // Wait: in Nokogiri HTML5 `<p><iframe ...></iframe></p>` parses iframe inside `<p>` or directly under `body`?
            // Look at `yt_scan_rails1.sql`: `body: <p><iframe ...></iframe></p>` -> wait! Check seed for `yt_scan`!
            stack.push((name, Default::default()));
        }
    }
    out
}

fn embed_to_yaml(e: &Embed) -> Y {
    let mut pairs = vec![
        (Y::Symbol("path".into()), Y::Str(e.path.clone())),
        (Y::Symbol("src".into()), Y::Str(e.src.clone())),
        (
            Y::Symbol("width".into()),
            e.width.clone().map_or(Y::Nil, Y::Str),
        ),
        (
            Y::Symbol("height".into()),
            e.height.clone().map_or(Y::Nil, Y::Str),
        ),
        (Y::Symbol("id".into()), Y::Int(e.id)),
        (
            Y::Symbol("resource_type".into()),
            Y::Str(e.resource_type.clone()),
        ),
        (Y::Symbol("field".into()), Y::Symbol(e.field.clone())),
    ];
    if let Some(gk) = &e.resource_group_key {
        pairs.push((Y::Symbol("resource_group_key".into()), Y::Str(gk.clone())));
    }
    Y::Hash(pairs)
}

fn push_resource(
    resources: &mut Vec<(Y, Y)>,
    name: &str,
    id: i64,
    rtype: &str,
    content_url: &str,
    embeds: Vec<Embed>,
) {
    if embeds.is_empty() {
        return;
    }
    let key = format!("{rtype}|{id}");
    let count = embeds.len() as i64;
    let entry = Y::Hash(vec![
        (Y::Symbol("name".into()), Y::Str(name.to_string())),
        (Y::Symbol("id".into()), Y::Int(id)),
        (Y::Symbol("type".into()), Y::Str(rtype.to_string())),
        (
            Y::Symbol("content_url".into()),
            Y::Str(content_url.to_string()),
        ),
        (Y::Symbol("count".into()), Y::Int(count)),
        (
            Y::Symbol("embeds".into()),
            Y::Array(embeds.iter().map(embed_to_yaml).collect()),
        ),
        (Y::Symbol("errors".into()), Y::Array(Vec::new())),
    ]);
    resources.push((Y::Str(key), entry));
}

fn scan_field(
    html: Option<&str>,
    id: i64,
    rtype: &str,
    field: &str,
    group_key: Option<&str>,
    out: &mut Vec<Embed>,
) {
    let Some(h) = html else {
        return;
    };
    for (path, src, width, height) in scan_html_embeds(h) {
        out.push(Embed {
            path,
            src,
            width,
            height,
            id,
            resource_type: rtype.into(),
            field: field.into(),
            resource_group_key: group_key.map(str::to_string),
            content_id: None,
        });
    }
}

fn question_field_str(raw_yaml: Option<&str>, field: &str) -> Option<String> {
    let raw = raw_yaml?;
    let val = yaml::decode(raw).ok()?;
    match val.get(field)? {
        Y::Str(s) => Some(s.clone()),
        _ => None,
    }
}

async fn scan(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let progress_id = match call.args.first() {
        Some(R::ActiveRecord { class, id }) if class == "Progress" => *id,
        _ => return Err(JobError::new("Expected Progress argument")),
    };
    let pool = env.pool;
    let now = env.now();

    let course_id: Option<i64> = sqlx::query_scalar(
        "SELECT context_id FROM progresses WHERE id = $1 AND context_type = 'Course'",
    )
    .bind(progress_id)
    .fetch_optional(pool)
    .await?;
    let Some(course_id) = course_id else {
        return Err(JobError::not_found("Course"));
    };

    let mut resources: Vec<(Y, Y)> = Vec::new();
    let mut total_count: i64 = 0;

    // 1. Wiki pages
    let pages: Vec<(i64, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, url, body FROM wiki_pages
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (id, title, url, body) in pages {
        let mut embeds = Vec::new();
        scan_field(body.as_deref(), id, "WikiPage", "body", None, &mut embeds);
        total_count += embeds.len() as i64;
        push_resource(
            &mut resources,
            title.as_deref().unwrap_or(""),
            id,
            "WikiPage",
            &format!("/courses/{course_id}/pages/{}", url.as_deref().unwrap_or("")),
            embeds,
        );
    }

    // 2. Quizzes + QuizQuestions
    let quizzes: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, description FROM quizzes
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (qid, title, desc) in quizzes {
        let mut embeds = Vec::new();
        scan_field(desc.as_deref(), qid, "Quizzes::Quiz", "description", None, &mut embeds);
        let group_key = format!("Quizzes::Quiz|{qid}");
        let qqs: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, question_data FROM quiz_questions
             WHERE quiz_id = $1 AND workflow_state <> 'deleted' AND assessment_question_id IS NULL
             ORDER BY id ASC",
        )
        .bind(qid)
        .fetch_all(pool)
        .await?;
        for (qqid, qdata) in qqs {
            for field in QUESTION_RCE_FIELDS {
                if let Some(html) = question_field_str(qdata.as_deref(), field) {
                    scan_field(
                        Some(&html),
                        qqid,
                        "Quizzes::QuizQuestion",
                        field,
                        Some(&group_key),
                        &mut embeds,
                    );
                }
            }
        }
        total_count += embeds.len() as i64;
        push_resource(
            &mut resources,
            title.as_deref().unwrap_or(""),
            qid,
            "Quizzes::Quiz",
            &format!("/courses/{course_id}/quizzes/{qid}"),
            embeds,
        );
    }

    // 3. AssessmentQuestions
    let aqs: Vec<(i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT aq.id, aq.assessment_question_bank_id, aq.question_data
         FROM assessment_questions aq
         JOIN assessment_question_banks b ON b.id = aq.assessment_question_bank_id
         WHERE aq.context_type = 'Course' AND aq.context_id = $1
           AND aq.workflow_state <> 'deleted' AND b.workflow_state <> 'deleted'
         ORDER BY aq.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (aqid, bank_id, qdata) in aqs {
        let mut embeds = Vec::new();
        let qname = question_field_str(qdata.as_deref(), "question_name").unwrap_or_default();
        for field in QUESTION_RCE_FIELDS {
            if let Some(html) = question_field_str(qdata.as_deref(), field) {
                scan_field(Some(&html), aqid, "AssessmentQuestion", field, None, &mut embeds);
            }
        }
        total_count += embeds.len() as i64;
        push_resource(
            &mut resources,
            &qname,
            aqid,
            "AssessmentQuestion",
            &format!("/courses/{course_id}/question_banks/{bank_id}#question_{aqid}_question_text"),
            embeds,
        );
    }

    // 4. DiscussionTopics + DiscussionEntries
    let topics: Vec<(i64, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, message, type FROM discussion_topics
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (tid, title, msg, kind) in topics {
        let rtype = if kind.as_deref() == Some("Announcement") {
            "Announcement"
        } else {
            "DiscussionTopic"
        };
        let mut embeds = Vec::new();
        scan_field(msg.as_deref(), tid, rtype, "message", None, &mut embeds);
        let group_key = format!("{rtype}|{tid}");
        let entries: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, message FROM discussion_entries
             WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted'
             ORDER BY id ASC",
        )
        .bind(tid)
        .fetch_all(pool)
        .await?;
        for (eid, emsg) in entries {
            scan_field(
                emsg.as_deref(),
                eid,
                "DiscussionEntry",
                "message",
                Some(&group_key),
                &mut embeds,
            );
        }
        total_count += embeds.len() as i64;
        push_resource(
            &mut resources,
            title.as_deref().unwrap_or(""),
            tid,
            rtype,
            &format!("/courses/{course_id}/discussion_topics/{tid}"),
            embeds,
        );
    }

    // 5. CalendarEvents
    let events: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, description FROM calendar_events
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (eid, title, desc) in events {
        let mut embeds = Vec::new();
        scan_field(desc.as_deref(), eid, "CalendarEvent", "description", None, &mut embeds);
        total_count += embeds.len() as i64;
        push_resource(
            &mut resources,
            title.as_deref().unwrap_or(""),
            eid,
            "CalendarEvent",
            &format!("/courses/{course_id}/calendar_events/{eid}"),
            embeds,
        );
    }

    // 6. Assignments (excluding online_quiz, discussion_topic, external_tool)
    let assignments: Vec<(i64, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, description, submission_types FROM assignments
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (aid, title, desc, sub_types) in assignments {
        let st = sub_types.as_deref().unwrap_or("");
        if st.contains("online_quiz") || st.contains("discussion_topic") || st.contains("external_tool") {
            continue;
        }
        let mut embeds = Vec::new();
        scan_field(desc.as_deref(), aid, "Assignment", "description", None, &mut embeds);
        total_count += embeds.len() as i64;
        push_resource(
            &mut resources,
            title.as_deref().unwrap_or(""),
            aid,
            "Assignment",
            &format!("/courses/{course_id}/assignments/{aid}"),
            embeds,
        );
    }

    // 7. Course syllabus_body
    let syllabus: Option<String> =
        sqlx::query_scalar("SELECT syllabus_body FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    if let Some(body) = syllabus.as_deref() {
        let mut embeds = Vec::new();
        scan_field(Some(body), course_id, "Course", "syllabus_body", None, &mut embeds);
        total_count += embeds.len() as i64;
        push_resource(
            &mut resources,
            "Course Syllabus",
            course_id,
            "Course",
            &format!("/courses/{course_id}/assignments/syllabus"),
            embeds,
        );
    }

    // Check New Quizzes scan
    let nq_enabled =
        crate::job_handlers::periodic::site_feature(env, "new_quizzes_scanning_youtube_links")
            .await?;
    let nq_tool: Option<i64> = if nq_enabled {
        sqlx::query_scalar(
            "SELECT t.content_id FROM assignments a
             JOIN content_tags t ON t.context_id = a.id AND t.context_type = 'Assignment'
             JOIN context_external_tools e ON e.id = t.content_id AND t.content_type = 'ContextExternalTool'
             WHERE a.context_id = $1 AND a.context_type = 'Course' AND a.type = 'Assignment'
               AND a.workflow_state <> 'deleted' AND e.tool_id = 'Quizzes 2'
             ORDER BY a.id DESC LIMIT 1",
        )
        .bind(course_id)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };

    if let Some(ext_tool_id) = nq_tool {
        let results = Y::Hash(vec![
            (Y::Symbol("resources".into()), Y::Hash(resources)),
            (Y::Symbol("total_count".into()), Y::Int(total_count)),
        ]);
        sqlx::query(
            "UPDATE progresses
             SET results = $2, workflow_state = 'waiting_for_external_tool', updated_at = $3
             WHERE id = $1",
        )
        .bind(progress_id)
        .bind(yaml::encode(&results))
        .bind(now)
        .execute(pool)
        .await?;
        let base = call.shard_id.unwrap_or_default() * IDS_PER_SHARD;
        crate::job_handlers::live::emit(
            env,
            call,
            "scan_youtube_links",
            json!({
                "scan_id": progress_id.to_string(),
                "canvas_id": (base + course_id).to_string(),
                "external_tool_id": ext_tool_id.to_string()
            }),
        )
        .await?;
    } else {
        let results = Y::Hash(vec![
            (Y::Symbol("resources".into()), Y::Hash(resources)),
            (Y::Symbol("total_count".into()), Y::Int(total_count)),
            (
                Y::Symbol("completed_at".into()),
                Y::Time(naive_utc_to_yaml_time(now)),
            ),
        ]);
        sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
            .bind(progress_id)
            .bind(yaml::encode(&results))
            .bind(now)
            .execute(pool)
            .await?;
    }
    Ok(())
}

async fn find_studio_tool(pool: &sqlx::PgPool, course_id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    let course_row: Option<(i64, i64)> =
        sqlx::query_as("SELECT account_id, root_account_id FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    let Some((account_id, root_account_id)) = course_row else {
        return Ok(None);
    };
    // Check course first, then account chain up to root_account_id
    let course_tool: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, url FROM context_external_tools
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state <> 'deleted' AND domain = 'arc.instructure.com' AND url IS NOT NULL
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    if course_tool.is_some() {
        return Ok(course_tool);
    }
    sqlx::query_as(
        "WITH RECURSIVE chain AS (
            SELECT id, parent_account_id, 0 AS depth FROM accounts WHERE id = $1
            UNION ALL
            SELECT a.id, a.parent_account_id, c.depth + 1
            FROM accounts a JOIN chain c ON a.id = c.parent_account_id
            WHERE c.depth < 20
         )
         SELECT cet.id, cet.url
         FROM context_external_tools cet
         JOIN chain c ON cet.context_id = c.id AND cet.context_type = 'Account'
         WHERE cet.workflow_state <> 'deleted' AND cet.domain = 'arc.instructure.com' AND cet.url IS NOT NULL
         ORDER BY c.depth ASC, cet.id ASC LIMIT 1",
    )
    .bind(if account_id != 0 { account_id } else { root_account_id })
    .fetch_optional(pool)
    .await
}

fn yaml_str(val: Option<&Y>) -> Option<String> {
    match val? {
        Y::Str(s) | Y::Symbol(s) => Some(s.clone()),
        Y::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

fn ruby_embed_to_struct(v: &R) -> Result<Embed, JobError> {
    let entries = match v {
        R::Hash(p) | R::HashWithIndifferentAccess(p) => p,
        _ => return Err(JobError::new("Expected embed hash")),
    };
    let get = |k: &str| {
        entries.iter().find_map(|(ek, ev)| match ek {
            R::Str(s) | R::Symbol(s) if s == k => Some(ev),
            _ => None,
        })
    };
    let s_opt = |k: &str| match get(k) {
        Some(R::Str(s) | R::Symbol(s)) => Some(s.clone()),
        Some(R::Int(n)) => Some(n.to_string()),
        _ => None,
    };
    let id = match get("id") {
        Some(R::Int(n)) => *n,
        Some(R::Str(s)) => s.parse().unwrap_or(0),
        _ => 0,
    };
    Ok(Embed {
        path: s_opt("path").unwrap_or_default(),
        src: s_opt("src").unwrap_or_default(),
        width: s_opt("width"),
        height: s_opt("height"),
        id,
        resource_type: s_opt("resource_type").unwrap_or_default(),
        field: s_opt("field").unwrap_or_default(),
        resource_group_key: s_opt("resource_group_key"),
        content_id: s_opt("content_id"),
    })
}

fn yaml_embed_to_struct(v: &Y) -> Option<Embed> {
    let id = v.get("id").and_then(Y::as_i64).unwrap_or(0);
    Some(Embed {
        path: yaml_str(v.get("path")).unwrap_or_default(),
        src: yaml_str(v.get("src"))?,
        width: yaml_str(v.get("width")),
        height: yaml_str(v.get("height")),
        id,
        resource_type: yaml_str(v.get("resource_type"))?,
        field: yaml_str(v.get("field"))?,
        resource_group_key: yaml_str(v.get("resource_group_key")),
        content_id: yaml_str(v.get("content_id")),
    })
}

fn resource_group_key(e: &Embed) -> String {
    if NEW_QUIZZES_RESOURCES.contains(&e.resource_type.as_str()) {
        let base = if e.resource_type.contains("QuizzesNext::Quiz") {
            "QuizzesNext::Quiz"
        } else if e.resource_type.contains("QuizzesNext::Bank") {
            "QuizzesNext::Bank"
        } else {
            e.resource_type.as_str()
        };
        format!("{base}|{}", e.id)
    } else if let Some(gk) = &e.resource_group_key {
        gk.clone()
    } else {
        format!("{}|{}", e.resource_type, e.id)
    }
}

fn scheme_host(url: &str) -> Result<String, JobError> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(JobError::new(format!("Invalid studio url: {url}")));
    };
    let host_port = rest.split('/').next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("");
    Ok(format!("{scheme}://{host}"))
}

fn cgi_escape(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn generate_studio_iframe_html(course_id: i64, studio_resp: &serde_json::Value, embed: &Embed) -> String {
    let embed_url = studio_resp
        .get("embed_url")
        .or_else(|| studio_resp.get("url"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let launch_url = format!(
        "/courses/{course_id}/external_tools/retrieve?display=borderless&url={}",
        cgi_escape(embed_url)
    );
    let title = studio_resp
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Studio Video");
    let width = embed.width.as_deref().unwrap_or("560");
    let height = embed.height.as_deref().unwrap_or("315");
    format!(
        "<iframe class=\"lti-embed\" style=\"width: {width}px; height: {height}px;\" title=\"{}\" src=\"{}\" width=\"{width}\" height=\"{height}\" allowfullscreen=\"allowfullscreen\" webkitallowfullscreen=\"webkitallowfullscreen\" mozallowfullscreen=\"mozallowfullscreen\" allow=\"geolocation *; microphone *; camera *; midi *; encrypted-media *; autoplay *; clipboard-write *; display-capture *\" data-studio-resizable=\"false\" data-studio-tray-enabled=\"false\" data-studio-convertible-to-link=\"true\"></iframe>",
        html_escape_attr(title),
        html_escape_attr(&launch_url),
    )
}

fn replace_youtube_iframe(html: &str, target_src: &str, new_iframe: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("<iframe") {
        let start = search_from + rel;
        let Some(gt_rel) = html[start..].find('>') else {
            break;
        };
        let open_end = start + gt_rel + 1;
        let open_tag = &html[start + 1..open_end - 1];
        if extract_attr(open_tag, "src").as_deref() == Some(target_src) {
            if let Some(close_rel) = lower[open_end..].find("</iframe>") {
                let end = open_end + close_rel + "</iframe>".len();
                let mut out = String::with_capacity(html.len() + new_iframe.len());
                out.push_str(&html[..start]);
                out.push_str(new_iframe);
                out.push_str(&html[end..]);
                return out;
            }
        }
        search_from = open_end;
    }
    html.to_string()
}

async fn convert_youtube_to_studio(
    env: &Env<'_>,
    course_id: i64,
    course_name: &str,
    account_uuid: &str,
    studio_url: &str,
    embed: &Embed,
    user_uuid: Option<&str>,
) -> Result<String, JobError> {
    let base = scheme_host(studio_url)?;
    let now_ts = env.now().and_utc().timestamp();
    let claims = json!({
        "sub": account_uuid,
        "user_uuid": user_uuid,
        "iat": now_ts,
        "exp": now_ts + 300,
        "jti": services_jwt::random_uuid_v4(),
    });
    let token = services_jwt::sign_unencrypted(env.pool, env.local, &claims)
        .await
        .unwrap_or_default();
    let auth_hdr = format!("Bearer {token}");
    let body = json!({
        "url": embed.src,
        "course_id": course_id,
        "course_name": course_name,
    })
    .to_string();
    let api_url = format!("{base}/api/internal/youtube_embed");
    let res = canvas_http::post_with_headers(
        &api_url,
        &[
            ("Authorization", auth_hdr.as_str()),
            ("Content-Type", "application/json"),
        ],
        body.as_bytes(),
    )
    .await
    .map_err(|e| JobError::new(format!("Studio API error: {e:?}")))?;
    if !(200..300).contains(&res.status) {
        return Err(JobError::new(format!(
            "Studio API request failed with status: {}. Response: {}",
            res.status,
            String::from_utf8_lossy(&res.body)
        )));
    }
    let val: serde_json::Value = serde_json::from_slice(&res.body)
        .map_err(|e| JobError::new(format!("Studio JSON: {e}")))?;
    Ok(generate_studio_iframe_html(course_id, &val, embed))
}

async fn update_resource_content(
    env: &Env<'_>,
    call: &Call,
    course_id: i64,
    embed: &Embed,
    new_html: &str,
) -> Result<(), JobError> {
    if NEW_QUIZZES_RESOURCES.contains(&embed.resource_type.as_str()) {
        crate::job_handlers::live::emit(
            env,
            call,
            "convert_new_quiz_youtube_link",
            json!({
                "resource_id": embed.content_id,
                "resource_type": embed.resource_type,
                "src": embed.src,
                "field": embed.field,
                "new_html": new_html,
            }),
        )
        .await?;
        return Ok(());
    }
    let pool = env.pool;
    let now = env.now();
    match embed.resource_type.as_str() {
        "WikiPage" => {
            let body: Option<String> = sqlx::query_scalar(
                "SELECT body FROM wiki_pages WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
            )
            .bind(embed.id)
            .bind(course_id)
            .fetch_optional(pool)
            .await?
            .flatten();
            if let Some(html) = body {
                let updated = replace_youtube_iframe(&html, &embed.src, new_html);
                if updated == html {
                    return Ok(());
                }
                let mut tx = pool.begin().await?;
                let page = sqlx::query_as::<_, canvas_db::pages_store::WikiPageRow>(
                    "UPDATE wiki_pages SET body = $2, revised_at = $3, updated_at = $3
                     WHERE id = $1 RETURNING *",
                )
                .bind(embed.id)
                .bind(&updated)
                .bind(now)
                .fetch_one(&mut *tx)
                .await?;
                let yaml = canvas_web_core::routes::pages::json::page_version_yaml(
                    &mut tx,
                    &page,
                    false,
                    &["context_id", "body", "url", "publish_at", "context_type", "title", "revised_at"],
                    &canvas_web_core::routes::calendar::tz::CalTz::utc(),
                )
                .await
                .map_err(|e| JobError::new(format!("WikiPage version: {e:?}")))?;
                canvas_db::pages_store::insert_version(&mut tx, page.id, &yaml, now).await?;
                tx.commit().await?;
            }
        }
        "Assignment" => {
            let desc: Option<String> = sqlx::query_scalar(
                "SELECT description FROM assignments WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
            )
            .bind(embed.id)
            .bind(course_id)
            .fetch_optional(pool)
            .await?
            .flatten();
            if let Some(html) = desc {
                let updated = replace_youtube_iframe(&html, &embed.src, new_html);
                sqlx::query("UPDATE assignments SET description = $2, updated_at = $3 WHERE id = $1")
                    .bind(embed.id)
                    .bind(&updated)
                    .bind(now)
                    .execute(pool)
                    .await?;
            }
        }
        "DiscussionTopic" | "Announcement" => {
            let msg: Option<String> = sqlx::query_scalar(
                "SELECT message FROM discussion_topics WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
            )
            .bind(embed.id)
            .bind(course_id)
            .fetch_optional(pool)
            .await?
            .flatten();
            if let Some(html) = msg {
                let updated = replace_youtube_iframe(&html, &embed.src, new_html);
                sqlx::query("UPDATE discussion_topics SET message = $2, updated_at = $3 WHERE id = $1")
                    .bind(embed.id)
                    .bind(&updated)
                    .bind(now)
                    .execute(pool)
                    .await?;
            }
        }
        "DiscussionEntry" => {
            let msg: Option<String> =
                sqlx::query_scalar("SELECT message FROM discussion_entries WHERE id = $1")
                    .bind(embed.id)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
            if let Some(html) = msg {
                let updated = replace_youtube_iframe(&html, &embed.src, new_html);
                sqlx::query("UPDATE discussion_entries SET message = $2, updated_at = $3 WHERE id = $1")
                    .bind(embed.id)
                    .bind(&updated)
                    .bind(now)
                    .execute(pool)
                    .await?;
            }
        }
        "CalendarEvent" => {
            let desc: Option<String> = sqlx::query_scalar(
                "SELECT description FROM calendar_events WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
            )
            .bind(embed.id)
            .bind(course_id)
            .fetch_optional(pool)
            .await?
            .flatten();
            if let Some(html) = desc {
                let updated = replace_youtube_iframe(&html, &embed.src, new_html);
                sqlx::query("UPDATE calendar_events SET description = $2, updated_at = $3 WHERE id = $1")
                    .bind(embed.id)
                    .bind(&updated)
                    .bind(now)
                    .execute(pool)
                    .await?;
            }
        }
        "Course" => {
            let body: Option<String> =
                sqlx::query_scalar("SELECT syllabus_body FROM courses WHERE id = $1")
                    .bind(course_id)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
            if let Some(html) = body {
                let updated = replace_youtube_iframe(&html, &embed.src, new_html);
                sqlx::query("UPDATE courses SET syllabus_body = $2, updated_at = $3 WHERE id = $1")
                    .bind(course_id)
                    .bind(&updated)
                    .bind(now)
                    .execute(pool)
                    .await?;
            }
        }
        "Quizzes::Quiz" => {
            let desc: Option<String> = sqlx::query_scalar(
                "SELECT description FROM quizzes WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
            )
            .bind(embed.id)
            .bind(course_id)
            .fetch_optional(pool)
            .await?
            .flatten();
            if let Some(html) = desc {
                let updated = replace_youtube_iframe(&html, &embed.src, new_html);
                sqlx::query("UPDATE quizzes SET description = $2, updated_at = $3 WHERE id = $1")
                    .bind(embed.id)
                    .bind(&updated)
                    .bind(now)
                    .execute(pool)
                    .await?;
            }
        }
        "AssessmentQuestion" | "Quizzes::QuizQuestion" => {
            let table = if embed.resource_type == "AssessmentQuestion" {
                "assessment_questions"
            } else {
                "quiz_questions"
            };
            let qdata: Option<String> = sqlx::query_scalar(&format!(
                "SELECT question_data FROM {table} WHERE id = $1"
            ))
            .bind(embed.id)
            .fetch_optional(pool)
            .await?
            .flatten();
            if let Some(raw) = qdata {
                if let Ok(mut y) = yaml::decode(&raw) {
                    if let Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) = &mut y {
                        for (k, v) in pairs.iter_mut() {
                            if matches!(k, Y::Symbol(s) | Y::Str(s) if s == &embed.field) {
                                if let Y::Str(s) = v {
                                    *s = replace_youtube_iframe(s, &embed.src, new_html);
                                }
                            }
                        }
                    }
                    sqlx::query(&format!(
                        "UPDATE {table} SET question_data = $2, updated_at = $3 WHERE id = $1"
                    ))
                    .bind(embed.id)
                    .bind(yaml::encode(&y))
                    .bind(now)
                    .execute(pool)
                    .await?;
                }
            }
        }
        other => {
            return Err(JobError::new(format!(
                "Unsupported resource type for conversion: {other}"
            )));
        }
    }
    Ok(())
}

fn set_sym(pairs: &mut Vec<(Y, Y)>, key: &str, value: Y) {
    if let Some((_, v)) = pairs
        .iter_mut()
        .find(|(k, _)| matches!(k, Y::Symbol(s) | Y::Str(s) if s == key))
    {
        *v = value;
    } else {
        pairs.push((Y::Symbol(key.into()), value));
    }
}

async fn mark_embed_as_converted(
    pool: &sqlx::PgPool,
    scan_id: i64,
    embed: &Embed,
    now: chrono::NaiveDateTime,
) -> Result<(), JobError> {
    let raw: Option<String> =
        sqlx::query_scalar("SELECT results FROM progresses WHERE id = $1")
            .bind(scan_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    let mut doc = yaml::decode(raw.as_deref().unwrap_or("--- {}"))
        .map_err(|e| JobError::new(e.ruby_message()))?;
    let key = resource_group_key(embed);
    let mut newly_converted = false;
    if let Y::Hash(root) | Y::HashWithIndifferentAccess(root) = &mut doc {
        if let Some((_, Y::Hash(res_map) | Y::HashWithIndifferentAccess(res_map))) = root
            .iter_mut()
            .find(|(k, _)| matches!(k, Y::Symbol(s) | Y::Str(s) if s == "resources"))
        {
            if let Some((_, Y::Hash(res_fields) | Y::HashWithIndifferentAccess(res_fields))) =
                res_map
                    .iter_mut()
                    .find(|(k, _)| matches!(k, Y::Str(s) | Y::Symbol(s) if s == &key))
            {
                if let Some((_, Y::Array(embeds))) = res_fields
                    .iter_mut()
                    .find(|(k, _)| matches!(k, Y::Symbol(s) | Y::Str(s) if s == "embeds"))
                {
                    for item in embeds.iter_mut() {
                        let matches = yaml_str(item.get("path")).unwrap_or_default() == embed.path
                            && yaml_str(item.get("field")).unwrap_or_default() == embed.field
                            && yaml_str(item.get("resource_type")).unwrap_or_default()
                                == embed.resource_type
                            && item.get("id").and_then(Y::as_i64).unwrap_or(0) == embed.id
                            && yaml_str(item.get("resource_group_key")) == embed.resource_group_key;
                        if matches {
                            let already =
                                matches!(item.get("converted"), Some(Y::Bool(true)));
                            if !already {
                                if let Y::Hash(ep) | Y::HashWithIndifferentAccess(ep) = item {
                                    set_sym(ep, "converted", Y::Bool(true));
                                    set_sym(
                                        ep,
                                        "converted_at",
                                        Y::Time(naive_utc_to_yaml_time(now)),
                                    );
                                }
                                newly_converted = true;
                            }
                            break;
                        }
                    }
                }
                if newly_converted {
                    let prev = res_fields
                        .iter()
                        .find(|(k, _)| {
                            matches!(k, Y::Symbol(s) | Y::Str(s) if s == "converted_count")
                        })
                        .and_then(|(_, v)| v.as_i64())
                        .unwrap_or(0);
                    set_sym(res_fields, "converted_count", Y::Int(prev + 1));
                }
            }
        }
        if newly_converted {
            let prev_tc = root
                .iter()
                .find(|(k, _)| matches!(k, Y::Symbol(s) | Y::Str(s) if s == "total_converted"))
                .and_then(|(_, v)| v.as_i64())
                .unwrap_or(0);
            let prev_cnt = root
                .iter()
                .find(|(k, _)| matches!(k, Y::Symbol(s) | Y::Str(s) if s == "total_count"))
                .and_then(|(_, v)| v.as_i64())
                .unwrap_or(0);
            set_sym(root, "total_count", Y::Int((prev_cnt - 1).max(0)));
            set_sym(root, "total_converted", Y::Int(prev_tc + 1));
        }
    }
    sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
        .bind(scan_id)
        .bind(yaml::encode(&doc))
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

async fn perform_conversion(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let progress_id = match call.args.first() {
        Some(R::ActiveRecord { class, id }) if class == "Progress" => *id,
        _ => return Err(JobError::new("Expected Progress argument")),
    };
    let course_id = match call.args.get(1) {
        Some(R::Int(id)) => *id,
        _ => return Err(JobError::new("Expected course_id")),
    };
    let scan_id = match call.args.get(2) {
        Some(R::Int(id)) => *id,
        _ => return Err(JobError::new("Expected scan_id")),
    };
    let embed = match call.args.get(3) {
        Some(v) => ruby_embed_to_struct(v)?,
        None => return Err(JobError::new("Expected embed")),
    };
    let user_uuid = match call.keyword("user_uuid") {
        Some(R::Str(s)) => Some(s.as_str()),
        _ => None,
    };

    let pool = env.pool;
    let now = env.now();
    let course_row: Option<(String, String)> = sqlx::query_as(
        "SELECT c.name, COALESCE(a.uuid, '') FROM courses c
         JOIN accounts a ON a.id = c.account_id
         WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some((course_name, account_uuid)) = course_row else {
        return Err(JobError::not_found("Course"));
    };

    let Some((studio_tool_id, studio_url)) = find_studio_tool(pool, course_id).await? else {
        let results = Y::Hash(vec![
            (
                Y::Symbol("error".into()),
                Y::Str("Studio LTI tool not found for account".into()),
            ),
            (
                Y::Symbol("completed_at".into()),
                Y::Time(naive_utc_to_yaml_time(now)),
            ),
        ]);
        sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
            .bind(progress_id)
            .bind(yaml::encode(&results))
            .bind(now)
            .execute(pool)
            .await?;
        return Ok(());
    };

    let new_html = convert_youtube_to_studio(
        env,
        course_id,
        &course_name,
        &account_uuid,
        &studio_url,
        &embed,
        user_uuid,
    )
    .await?;
    update_resource_content(env, call, course_id, &embed, &new_html).await?;
    mark_embed_as_converted(pool, scan_id, &embed, now).await?;

    let results = Y::Hash(vec![
        (Y::Symbol("success".into()), Y::Bool(true)),
        (Y::Symbol("studio_tool_id".into()), Y::Int(studio_tool_id)),
        (
            Y::Symbol("completed_at".into()),
            Y::Time(naive_utc_to_yaml_time(now)),
        ),
    ]);
    sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
        .bind(progress_id)
        .bind(yaml::encode(&results))
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

async fn perform_bulk(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let progress_id = match call.args.first() {
        Some(R::ActiveRecord { class, id }) if class == "Progress" => *id,
        _ => return Err(JobError::new("Expected Progress argument")),
    };
    let course_id = match call.args.get(1) {
        Some(R::Int(id)) => *id,
        _ => return Err(JobError::new("Expected course_id")),
    };
    let scan_id = match call.args.get(2) {
        Some(R::Int(id)) => *id,
        _ => return Err(JobError::new("Expected scan_id")),
    };

    let pool = env.pool;
    let now = env.now();
    let existing_raw: Option<String> =
        sqlx::query_scalar("SELECT results FROM progresses WHERE id = $1")
            .bind(progress_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    let mut results = yaml::decode(existing_raw.as_deref().unwrap_or("--- {}"))
        .unwrap_or_else(|_| Y::Hash(Vec::new()));

    let course_row: Option<(String, String)> = sqlx::query_as(
        "SELECT c.name, COALESCE(a.uuid, '') FROM courses c
         JOIN accounts a ON a.id = c.account_id
         WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some((course_name, account_uuid)) = course_row else {
        return Err(JobError::not_found("Course"));
    };

    let Some((_studio_tool_id, studio_url)) = find_studio_tool(pool, course_id).await? else {
        if let Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) = &mut results {
            set_sym(
                pairs,
                "error",
                Y::Str("Studio LTI tool not found for account".into()),
            );
            set_sym(pairs, "completed_at", Y::Time(naive_utc_to_yaml_time(now)));
        }
        sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
            .bind(progress_id)
            .bind(yaml::encode(&results))
            .bind(now)
            .execute(pool)
            .await?;
        return Ok(());
    };

    let scan_raw: Option<String> =
        sqlx::query_scalar("SELECT results FROM progresses WHERE id = $1")
            .bind(scan_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    let scan_doc = yaml::decode(scan_raw.as_deref().unwrap_or("--- {}"))
        .map_err(|e| JobError::new(e.ruby_message()))?;
    let mut embeds = Vec::new();
    if let Some(Y::Hash(res_map) | Y::HashWithIndifferentAccess(res_map)) = scan_doc.get("resources") {
        for (_, rdata) in res_map {
            if let Some(Y::Array(list)) = rdata.get("embeds") {
                for item in list {
                    if let Some(e) = yaml_embed_to_struct(item) {
                        embeds.push(e);
                    }
                }
            }
        }
    }

    let mut completed: i64 = results
        .get("completed_embeds")
        .and_then(Y::as_i64)
        .unwrap_or(0);
    let mut failed: i64 = results
        .get("failed_embeds")
        .and_then(Y::as_i64)
        .unwrap_or(0);
    let total: i64 = results
        .get("total_embeds")
        .and_then(Y::as_i64)
        .unwrap_or(embeds.len() as i64);
    let mut errors_arr: Vec<Y> = match results.get("errors") {
        Some(Y::Array(a)) => a.clone(),
        _ => Vec::new(),
    };

    for embed in &embeds {
        match convert_youtube_to_studio(
            env,
            course_id,
            &course_name,
            &account_uuid,
            &studio_url,
            embed,
            None,
        )
        .await
        {
            Ok(new_html) => {
                if let Err(e) = update_resource_content(env, call, course_id, embed, &new_html).await
                {
                    failed += 1;
                    errors_arr.push(Y::Hash(vec![
                        (Y::Symbol("embed_src".into()), Y::Str(embed.src.clone())),
                        (
                            Y::Symbol("resource_type".into()),
                            Y::Str(embed.resource_type.clone()),
                        ),
                        (Y::Symbol("resource_id".into()), Y::Int(embed.id)),
                        (Y::Symbol("error_message".into()), Y::Str(e.message)),
                    ]));
                } else {
                    mark_embed_as_converted(pool, scan_id, embed, now).await?;
                    completed += 1;
                }
            }
            Err(e) => {
                failed += 1;
                errors_arr.push(Y::Hash(vec![
                    (Y::Symbol("embed_src".into()), Y::Str(embed.src.clone())),
                    (
                        Y::Symbol("resource_type".into()),
                        Y::Str(embed.resource_type.clone()),
                    ),
                    (Y::Symbol("resource_id".into()), Y::Int(embed.id)),
                    (Y::Symbol("error_message".into()), Y::Str(e.message)),
                ]));
            }
        }
    }

    let pct = if total > 0 {
        (((completed + failed) as f64 / total as f64) * 10000.0).round() / 100.0
    } else {
        100.0
    };
    if let Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) = &mut results {
        set_sym(pairs, "completed_embeds", Y::Int(completed));
        set_sym(pairs, "failed_embeds", Y::Int(failed));
        set_sym(pairs, "errors", Y::Array(errors_arr));
        set_sym(pairs, "progress_percentage", Y::Float(pct));
        set_sym(pairs, "success", Y::Bool(failed == 0));
        set_sym(pairs, "completed_at", Y::Time(naive_utc_to_yaml_time(now)));
    }
    sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
        .bind(progress_id)
        .bind(yaml::encode(&results))
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

async fn perform_selected_conversions(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    perform_bulk(env, call).await
}

async fn perform_all_conversions(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    perform_bulk(env, call).await
}
