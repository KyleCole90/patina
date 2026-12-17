//! CourseLinkValidator.process (`lib/course_link_validator.rb`).
use crate::job_handlers::Call;
use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::ruby::{RubyValue as R, naive_utc_to_yaml_time};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::canvas_http;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

const QUESTION_FIELDS: &[&str] = &[
    "question_text",
    "correct_comments_html",
    "incorrect_comments_html",
    "neutral_comments_html",
    "more_comments_html",
];

const ANSWER_FIELDS: &[&str] = &["html", "comments_html", "left_html"];

#[derive(Clone, Debug, PartialEq, Eq)]
enum LinkStatus {
    Success,
    Unreachable,
    CourseMismatch,
    MissingItem,
    Deleted,
    UnpublishedItem,
}

impl LinkStatus {
    fn as_sym(&self) -> Option<&'static str> {
        match self {
            Self::Success => None,
            Self::Unreachable => Some("unreachable"),
            Self::CourseMismatch => Some("course_mismatch"),
            Self::MissingItem => Some("missing_item"),
            Self::Deleted => Some("deleted"),
            Self::UnpublishedItem => Some("unpublished_item"),
        }
    }
}

struct InvalidLink {
    url: String,
    reason: &'static str,
    link_text: Option<String>,
    image: bool,
}

struct Issue {
    name: String,
    kind: &'static str,
    content_url: String,
    invalid_links: Vec<InvalidLink>,
}

struct Validator<'a> {
    env: &'a Env<'a>,
    course_id: i64,
    domain_regex: Option<Regex>,
    whitelist: HashSet<String>,
    photo_re: Regex,
    visited: HashMap<String, LinkStatus>,
    issues: Vec<Issue>,
}

fn course_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/courses/(\d+)").unwrap())
}

fn known_route_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"^/(?:",
            r"courses/\d+(?:/(?:assignments(?:/syllabus|/\d+)?|pages(?:/[^/]+)?|wiki(?:/[^/]+)?|files(?:/\d+(?:/download|/preview)?)?|file_contents/.+|quizzes(?:/\d+(?:/take)?)?|discussion_topics(?:/\d+)?|announcements(?:/\d+)?|modules(?:/items/\d+|/\d+)?|calendar_events(?:/\d+)?|question_banks(?:/\d+)?|grades|people|users(?:/\d+)?|settings|external_tools(?:/\d+|/retrieve)?|syllabus|outcomes(?:/\d+)?|rubrics(?:/\d+)?|conferences(?:/\d+)?|collaborations(?:/\d+)?|groups(?:/\d+)?))?|",
            r"files/\d+(?:/download|/preview)?|",
            r"media_objects_iframe/[^/]+|",
            r"media_attachments_iframe/\d+|",
            r"accounts/\d+(?:/.*)?|",
            r"groups/\d+(?:/.*)?|",
            r"users/\d+(?:/.*)?|",
            r"calendar|",
            r"conversations|",
            r"profile(?:/.*)?|",
            r"login(?:/.*)?",
            r")/?$"
        ))
        .unwrap()
    })
}

fn is_relative_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        return true;
    }
    !trimmed.contains("://") && !trimmed.starts_with("//") && !trimmed.contains(':')
}

fn extract_path(url: &str) -> Option<String> {
    if url.contains(char::is_whitespace) {
        return None;
    }
    let without_frag = url.split('#').next().unwrap_or(url);
    let without_q = without_frag.split('?').next().unwrap_or(without_frag);
    let path = if let Some((_, rest)) = without_q.split_once("://") {
        match rest.find('/') {
            Some(pos) => &rest[pos..],
            None => "/",
        }
    } else if let Some(rest) = without_q.strip_prefix("//") {
        match rest.find('/') {
            Some(pos) => &rest[pos..],
            None => "/",
        }
    } else {
        without_q
    };
    let mut normalized = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    Some(normalized)
}

fn extract_host(url: &str) -> Option<String> {
    let rest = url
        .split_once("://")
        .map(|(_, r)| r)
        .or_else(|| url.strip_prefix("//"))?;
    let host_port = rest.split('/').next()?;
    let host = host_port.rsplit_once('@').map_or(host_port, |(_, h)| h);
    let host = host.split(':').next()?;
    (!host.is_empty()).then(|| host.to_string())
}

fn valid_route(url: &str) -> bool {
    let Some(path) = extract_path(url) else {
        return false;
    };
    if known_route_re().is_match(&path) {
        return true;
    }
    if !path.contains("..") {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let p = Path::new(&root)
            .join("public")
            .join(path.trim_start_matches('/'));
        if p.is_file() {
            return true;
        }
    }
    false
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn cgi_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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

fn strip_inner_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        if c == '<' {
            in_tag = true;
        } else if c == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(c);
        }
    }
    html_unescape(&out)
}

/// Extract `(tag_name, url, inner_text)` from HTML elements having `href`, `src`, `data`, or `value` (when `name="src"`).
fn extract_links_from_html(html: &str) -> Vec<(String, String, Option<String>)> {
    if html.trim().is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let bytes = html.as_bytes();
    let lower = html.to_ascii_lowercase();
    let mut i = 0usize;
    let attrs = ["href", "src", "data", "value"];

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
        let open_end = i + rel_end + 1;
        let tag_raw = html[i + 1..open_end - 1].trim();
        i = open_end;

        if tag_raw.is_empty() || tag_raw.starts_with('/') || tag_raw.starts_with('!') || tag_raw.starts_with('?') {
            continue;
        }
        let name = tag_raw
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        let mut found_urls = Vec::new();
        for attr in attrs {
            if let Some(url) = extract_attr(tag_raw, attr) {
                if url.trim().is_empty() {
                    continue;
                }
                if attr == "value" && extract_attr(tag_raw, "name").as_deref() != Some("src") {
                    continue;
                }
                found_urls.push(url);
            }
        }
        if found_urls.is_empty() {
            continue;
        }
        let close_pat = format!("</{name}>");
        let link_text = if !tag_raw.ends_with('/') && name != "img" {
            lower[open_end..].find(&close_pat).and_then(|pos| {
                let txt = strip_inner_tags(&html[open_end..open_end + pos]);
                (!txt.trim().is_empty()).then_some(txt)
            })
        } else {
            None
        };
        for url in found_urls {
            out.push((name.clone(), url, link_text.clone()));
        }
    }
    out
}

impl<'a> Validator<'a> {
    async fn check_object_status(&self, url: &str) -> LinkStatus {
        if !valid_route(url) || url.contains("/test_error") {
            return LinkStatus::MissingItem;
        }
        let Some(path) = extract_path(url) else {
            return LinkStatus::MissingItem;
        };
        if path.contains("/media_objects_iframe/") {
            return LinkStatus::MissingItem;
        }
        let pool = self.env.pool;

        // Parse `/courses/:cid/:kind/:ident` or `/files/:id`
        let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let (kind, ident) = match segs.as_slice() {
            ["courses", _, kind, ident, ..] => (*kind, Some(*ident)),
            ["files", id, ..] => ("files", Some(*id)),
            _ => ("", None),
        };
        let Some(ident) = ident else {
            return LinkStatus::Success;
        };
        if ident == "syllabus" {
            return LinkStatus::Success;
        }

        let state: Option<(String, bool)> = match kind {
            "assignments" => {
                let Ok(id) = ident.parse::<i64>() else {
                    return LinkStatus::MissingItem;
                };
                sqlx::query_scalar::<_, String>(
                    "SELECT workflow_state FROM assignments WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
                )
                .bind(id)
                .bind(self.course_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .map(|ws| (ws, false))
            }
            "pages" | "wiki" => {
                sqlx::query_scalar::<_, String>(
                    "SELECT workflow_state FROM wiki_pages
                     WHERE context_type = 'Course' AND context_id = $1 AND url = $2
                     ORDER BY CASE WHEN workflow_state = 'deleted' THEN 1 ELSE 0 END, id DESC LIMIT 1",
                )
                .bind(self.course_id)
                .bind(ident)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .map(|ws| (ws, false))
            }
            "quizzes" => {
                let Ok(id) = ident.parse::<i64>() else {
                    return LinkStatus::MissingItem;
                };
                sqlx::query_scalar::<_, String>(
                    "SELECT workflow_state FROM quizzes WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
                )
                .bind(id)
                .bind(self.course_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .map(|ws| {
                    let unpub = ws == "created" || ws == "unpublished";
                    (ws, unpub)
                })
            }
            "discussion_topics" | "announcements" => {
                let Ok(id) = ident.parse::<i64>() else {
                    return LinkStatus::MissingItem;
                };
                sqlx::query_scalar::<_, String>(
                    "SELECT workflow_state FROM discussion_topics WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
                )
                .bind(id)
                .bind(self.course_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .map(|ws| (ws, false))
            }
            "files" => {
                let Ok(id) = ident.parse::<i64>() else {
                    return LinkStatus::MissingItem;
                };
                sqlx::query_as::<_, (String, Option<bool>)>(
                    "SELECT file_state, locked FROM attachments WHERE id = $1",
                )
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .map(|(fs, locked)| (fs, locked.unwrap_or(false)))
            }
            "file_contents" => {
                let raw_rel = segs[3..].join("/");
                let rel = cgi_unescape(&raw_rel);
                let Some((folder_path, file_name)) = rel.rsplit_once('/') else {
                    return LinkStatus::MissingItem;
                };
                sqlx::query_as::<_, (String, Option<bool>)>(
                    "SELECT a.file_state, a.locked
                     FROM attachments a
                     JOIN folders f ON f.id = a.folder_id
                     WHERE f.context_type = 'Course' AND f.context_id = $1
                       AND f.workflow_state <> 'deleted'
                       AND f.full_name = $2
                       AND a.file_state NOT IN ('deleted', 'broken', 'errored', 'pending_upload')
                       AND (lower(a.display_name) = lower($3) OR lower(a.filename) = lower($3))
                     ORDER BY (lower(a.display_name) = lower($3)) DESC, a.id DESC
                     LIMIT 1",
                )
                .bind(self.course_id)
                .bind(folder_path)
                .bind(file_name)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .map(|(fs, locked)| (fs, locked.unwrap_or(false)))
            }
            "calendar_events" => {
                let Ok(id) = ident.parse::<i64>() else {
                    return LinkStatus::MissingItem;
                };
                sqlx::query_scalar::<_, String>(
                    "SELECT workflow_state FROM calendar_events WHERE id = $1",
                )
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .map(|ws| (ws, false))
            }
            "modules" => {
                if ident == "items" {
                    let Some(item_id) = segs.get(4).and_then(|s| s.parse::<i64>().ok()) else {
                        return LinkStatus::MissingItem;
                    };
                    sqlx::query_scalar::<_, String>(
                        "SELECT workflow_state FROM content_tags WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
                    )
                    .bind(item_id)
                    .bind(self.course_id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten()
                    .map(|ws| (ws, false))
                } else {
                    let Ok(id) = ident.parse::<i64>() else {
                        return LinkStatus::MissingItem;
                    };
                    sqlx::query_scalar::<_, String>(
                        "SELECT workflow_state FROM context_modules WHERE id = $1 AND context_type = 'Course' AND context_id = $2",
                    )
                    .bind(id)
                    .bind(self.course_id)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten()
                    .map(|ws| (ws, false))
                }
            }
            _ => return LinkStatus::Success,
        };

        let Some((ws, extra_unpub)) = state else {
            return LinkStatus::MissingItem;
        };
        if ws == "deleted" || ws == "deleting" {
            return LinkStatus::Deleted;
        }
        if extra_unpub || ws == "unpublished" {
            return LinkStatus::UnpublishedItem;
        }
        LinkStatus::Success
    }

    async fn reachable_url(&self, url: &str) -> bool {
        if let Some(host) = extract_host(url) {
            if self.whitelist.contains(&host) {
                return true;
            }
        }
        let check_method = |method: &'static str, target: String| async move {
            let mut cur = target;
            for _ in 0..=9 {
                let res = canvas_http::send_with_headers(
                    method,
                    &cur,
                    &[("Accept-Encoding", "gzip")],
                    &[],
                    std::time::Duration::from_secs(10),
                )
                .await;
                let Ok(resp) = res else {
                    return None;
                };
                if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
                    let Some(loc) = resp.header("location") else {
                        return Some(resp.status);
                    };
                    if self.photo_re.is_match(loc) {
                        return None;
                    }
                    cur = loc.to_string();
                    continue;
                }
                return Some(resp.status);
            }
            None
        };

        let mut code = check_method("HEAD", url.to_string()).await;
        if matches!(code, Some(404 | 405)) {
            code = check_method("GET", url.to_string()).await;
        }
        matches!(code, Some(200..=299 | 401 | 403 | 429 | 503))
    }

    async fn evaluate_url(&mut self, url: &str) -> LinkStatus {
        if url.starts_with("mailto:") {
            return LinkStatus::Success;
        }
        if let Some(cached) = self.visited.get(url) {
            return cached.clone();
        }
        let status = if is_relative_url(url)
            || self.domain_regex.as_ref().is_some_and(|re| re.is_match(url))
        {
            if valid_route(url) {
                if let Some(cap) = course_id_re().captures(url) {
                    if cap[1] != self.course_id.to_string() {
                        LinkStatus::CourseMismatch
                    } else {
                        self.check_object_status(url).await
                    }
                } else {
                    self.check_object_status(url).await
                }
            } else {
                LinkStatus::Unreachable
            }
        } else if self.reachable_url(url).await {
            LinkStatus::Success
        } else {
            LinkStatus::Unreachable
        };
        self.visited.insert(url.to_string(), status.clone());
        status
    }

    async fn find_invalid_links(&mut self, html: Option<&str>) -> Vec<InvalidLink> {
        let Some(h) = html else {
            return Vec::new();
        };
        let mut links = Vec::new();
        for (tag, url, text) in extract_links_from_html(h) {
            let status = self.evaluate_url(&url).await;
            if let Some(reason) = status.as_sym() {
                links.push(InvalidLink {
                    url,
                    reason,
                    link_text: text,
                    image: tag == "img",
                });
            }
        }
        links
    }

    async fn check_question(
        &mut self,
        qdata_yaml: Option<&str>,
        kind: &'static str,
        content_url: String,
    ) {
        let Some(raw) = qdata_yaml else {
            return;
        };
        let Ok(val) = yaml::decode(raw) else {
            return;
        };
        let mut links = Vec::new();
        for field in QUESTION_FIELDS {
            if let Some(Y::Str(html)) = val.get(field) {
                links.extend(self.find_invalid_links(Some(html)).await);
            }
        }
        if let Some(Y::Array(answers)) = val.get("answers") {
            for ans in answers {
                for field in ANSWER_FIELDS {
                    if let Some(Y::Str(html)) = ans.get(field) {
                        links.extend(self.find_invalid_links(Some(html)).await);
                    }
                }
            }
        }
        if !links.is_empty() {
            let name = match val.get("question_name") {
                Some(Y::Str(s)) => s.clone(),
                _ => String::new(),
            };
            self.issues.push(Issue {
                name,
                kind,
                content_url,
                invalid_links: links,
            });
        }
    }

    async fn set_completion(&self, progress_id: i64, pct: f64) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE progresses SET completion = $2, updated_at = $3 WHERE id = $1")
            .bind(progress_id)
            .bind(pct)
            .bind(self.env.now())
            .execute(self.env.pool)
            .await?;
        Ok(())
    }
}

pub(super) async fn process(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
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

    let course_row: Option<(Option<String>, Option<String>, i64)> = sqlx::query_as(
        "SELECT syllabus_body, settings, root_account_id FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some((syllabus_body, settings_yaml, _root_account_id)) = course_row else {
        return Err(JobError::not_found("Course"));
    };

    let domain = canvas_web_core::routes::files::default_canvas_host();
    let domain_regex = (!domain.is_empty())
        .then(|| Regex::new(&format!(r"\w+:?//{}/", regex::escape(&domain))).ok())
        .flatten();

    let whitelist: HashSet<String> = canvas_db::settings::get(pool, "link_validator_whitelisted_hosts")
        .await?
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let photo_pat = canvas_db::settings::get(pool, "unavailable_photo_redirect_pattern")
        .await?
        .unwrap_or_else(|| r"yimg\.com/.+/photo_unavailable.png$".into());
    let photo_re = Regex::new(&photo_pat)
        .unwrap_or_else(|_| Regex::new(r"yimg\.com/.+/photo_unavailable.png$").unwrap());

    let mut v = Validator {
        env,
        course_id,
        domain_regex,
        whitelist,
        photo_re,
        visited: HashMap::new(),
        issues: Vec::new(),
    };

    // 1. Course card image
    let image_url = settings_yaml
        .as_deref()
        .and_then(|raw| yaml::decode(raw).ok())
        .and_then(|y| match y.get("image_url") {
            Some(Y::Str(s)) if !s.trim().is_empty() => Some(s.clone()),
            _ => None,
        });
    if let Some(img_url) = image_url {
        let st = v.evaluate_url(&img_url).await;
        if let Some(reason) = st.as_sym() {
            v.issues.push(Issue {
                name: "Course Card Image".into(),
                kind: "course_card_image",
                content_url: format!("/courses/{course_id}/settings"),
                invalid_links: vec![InvalidLink {
                    url: img_url,
                    reason,
                    link_text: None,
                    image: true,
                }],
            });
        }
        v.set_completion(progress_id, 1.0).await?;
    }

    // 2. Syllabus
    let syl_links = v.find_invalid_links(syllabus_body.as_deref()).await;
    if !syl_links.is_empty() {
        v.issues.push(Issue {
            name: "Course Syllabus".into(),
            kind: "syllabus",
            content_url: format!("/courses/{course_id}/assignments/syllabus"),
            invalid_links: syl_links,
        });
    }
    v.set_completion(progress_id, 5.0).await?;

    // 3. Assessment questions
    let aqs: Vec<(i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT aq.id, aq.assessment_question_bank_id, aq.question_data
         FROM assessment_questions aq
         JOIN assessment_question_banks b ON b.id = aq.assessment_question_bank_id
         WHERE b.context_type = 'Course' AND b.context_id = $1
           AND COALESCE(aq.workflow_state, '') <> 'deleted' AND COALESCE(b.workflow_state, '') <> 'deleted'
         ORDER BY aq.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (aqid, bank_id, qdata) in aqs {
        v.check_question(
            qdata.as_deref(),
            "assessment_question",
            format!("/courses/{course_id}/question_banks/{bank_id}#question_{aqid}_question_text"),
        )
        .await;
    }
    v.set_completion(progress_id, 15.0).await?;

    // 4. Assignments (skip those backed by quiz or discussion_topic)
    let assignments: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT a.id, a.title, a.description FROM assignments a
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
           AND NOT EXISTS (SELECT 1 FROM quizzes q WHERE q.assignment_id = a.id AND q.workflow_state <> 'deleted')
           AND NOT EXISTS (SELECT 1 FROM discussion_topics d WHERE d.assignment_id = a.id AND d.workflow_state <> 'deleted')
         ORDER BY a.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (aid, title, desc) in assignments {
        let links = v.find_invalid_links(desc.as_deref()).await;
        if !links.is_empty() {
            v.issues.push(Issue {
                name: title.unwrap_or_default(),
                kind: "assignment",
                content_url: format!("/courses/{course_id}/assignments/{aid}"),
                invalid_links: links,
            });
        }
    }
    v.set_completion(progress_id, 25.0).await?;

    // 5. Calendar events
    let events: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, description FROM calendar_events
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (eid, title, desc) in events {
        let links = v.find_invalid_links(desc.as_deref()).await;
        if !links.is_empty() {
            v.issues.push(Issue {
                name: title.unwrap_or_default(),
                kind: "calendar_event",
                content_url: format!("/courses/{course_id}/calendar_events/{eid}"),
                invalid_links: links,
            });
        }
    }
    v.set_completion(progress_id, 35.0).await?;

    // 6. Discussion topics
    let topics: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, message FROM discussion_topics
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (tid, title, msg) in topics {
        let links = v.find_invalid_links(msg.as_deref()).await;
        if !links.is_empty() {
            v.issues.push(Issue {
                name: title.unwrap_or_default(),
                kind: "discussion_topic",
                content_url: format!("/courses/{course_id}/discussion_topics/{tid}"),
                invalid_links: links,
            });
        }
    }
    v.set_completion(progress_id, 55.0).await?;

    // 7. ExternalUrl module items
    let mod_items: Vec<(i64, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT ct.context_module_id, cm.name, ct.title, ct.url
         FROM content_tags ct
         JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
           AND ct.content_type = 'ExternalUrl'
         ORDER BY ct.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut mod_order: Vec<(i64, String)> = Vec::new();
    let mut mod_links: HashMap<i64, Vec<InvalidLink>> = HashMap::new();
    for (cm_id, cm_name, title, url) in mod_items {
        let Some(u) = url.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let st = v.evaluate_url(&u).await;
        if let Some(reason) = st.as_sym() {
            if !mod_links.contains_key(&cm_id) {
                mod_order.push((cm_id, cm_name.unwrap_or_default()));
            }
            mod_links.entry(cm_id).or_default().push(InvalidLink {
                url: u,
                reason,
                link_text: title,
                image: false,
            });
        }
    }
    for (cm_id, cm_name) in mod_order {
        if let Some(links) = mod_links.remove(&cm_id) {
            v.issues.push(Issue {
                name: cm_name,
                kind: "module",
                content_url: format!("/courses/{course_id}/modules#module_{cm_id}"),
                invalid_links: links,
            });
        }
    }
    v.set_completion(progress_id, 65.0).await?;

    // 8. Quizzes + QuizQuestions
    let quizzes: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, description FROM quizzes
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (qid, title, desc) in quizzes {
        let links = v.find_invalid_links(desc.as_deref()).await;
        if !links.is_empty() {
            v.issues.push(Issue {
                name: title.unwrap_or_default(),
                kind: "quiz",
                content_url: format!("/courses/{course_id}/quizzes/{qid}"),
                invalid_links: links,
            });
        }
        let qqs: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, question_data FROM quiz_questions
             WHERE quiz_id = $1 AND (workflow_state = 'active' OR workflow_state IS NULL)
             ORDER BY id ASC",
        )
        .bind(qid)
        .fetch_all(pool)
        .await?;
        for (qqid, qdata) in qqs {
            v.check_question(
                qdata.as_deref(),
                "quiz_question",
                format!("/courses/{course_id}/quizzes/{qid}/take?preview=1#question_{qqid}"),
            )
            .await;
        }
    }
    v.set_completion(progress_id, 85.0).await?;

    // 9. Wiki pages
    let pages: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT title, url, body FROM wiki_pages
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (title, url, body) in pages {
        let links = v.find_invalid_links(body.as_deref()).await;
        if !links.is_empty() {
            v.issues.push(Issue {
                name: title.unwrap_or_default(),
                kind: "wiki_page",
                content_url: format!("/courses/{course_id}/pages/{}", url.unwrap_or_default()),
                invalid_links: links,
            });
        }
    }
    v.set_completion(progress_id, 99.0).await?;

    let issues_yaml: Vec<Y> = v
        .issues
        .into_iter()
        .map(|iss| {
            let links_yaml: Vec<Y> = iss
                .invalid_links
                .into_iter()
                .map(|l| {
                    let mut p = vec![
                        (Y::Symbol("url".into()), Y::Str(l.url)),
                        (Y::Symbol("reason".into()), Y::Symbol(l.reason.into())),
                    ];
                    if let Some(txt) = l.link_text {
                        p.push((Y::Symbol("link_text".into()), Y::Str(txt)));
                    }
                    if l.image {
                        p.push((Y::Symbol("image".into()), Y::Bool(true)));
                    }
                    Y::Hash(p)
                })
                .collect();
            Y::Hash(vec![
                (Y::Symbol("name".into()), Y::Str(iss.name)),
                (Y::Symbol("type".into()), Y::Symbol(iss.kind.into())),
                (Y::Symbol("content_url".into()), Y::Str(iss.content_url)),
                (Y::Symbol("invalid_links".into()), Y::Array(links_yaml)),
            ])
        })
        .collect();

    let results = Y::Hash(vec![
        (Y::Symbol("issues".into()), Y::Array(issues_yaml)),
        (
            Y::Symbol("completed_at".into()),
            Y::Time(naive_utc_to_yaml_time(now)),
        ),
        (Y::Symbol("version".into()), Y::Int(2)),
    ]);
    sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
        .bind(progress_id)
        .bind(yaml::encode(&results))
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}
