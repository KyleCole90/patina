//! Link rewriting for export, link resolution & attachment associations for import,
//! and course date shifting (`CourseContentImporter.shift_date`).
use chrono::{Datelike, NaiveDate, NaiveDateTime, TimeDelta, Timelike};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap, HashSet};

pub const OBJECT_TOKEN: &str = "$CANVAS_OBJECT_REFERENCE$";
pub const COURSE_TOKEN: &str = "$CANVAS_COURSE_REFERENCE$";
pub const WIKI_TOKEN: &str = "$WIKI_REFERENCE$";
pub const WEB_CONTENT_TOKEN: &str = "$IMS-CC-FILEBASE$";

/// Context maps built during course export so HTML links can be rewritten into
/// portable Canvas CC tokens and referenced attachments can be tracked.
#[derive(Default)]
pub struct ExportLinkContext {
    pub course_id: i64,
    pub global: bool,
    pub for_course_copy: bool,
    pub attachment_paths: HashMap<i64, String>,
    pub attachment_mig_ids: HashMap<i64, String>,
    pub assignment_mig_ids: HashMap<i64, String>,
    pub topic_mig_ids: HashMap<i64, String>,
    pub quiz_mig_ids: HashMap<i64, String>,
    pub module_mig_ids: HashMap<i64, String>,
    pub page_urls: HashMap<i64, String>,
    pub referenced_file_ids: HashSet<i64>,
    /// the same ids in the order the HTML first referenced them
    pub referenced_file_order: Vec<i64>,
}

impl ExportLinkContext {
    pub fn rewrite_html(&mut self, html: &str) -> String {
        if html.is_empty() {
            return String::new();
        }
        if html.trim().is_empty() {
            return html.to_string();
        }
        // `translate_content`: `add_lazy_loading` re-serializes the fragment
        // before the link replacements; `html_content` then parses it again.
        let staged = canvas_a11y::user_content::prepare_with_ids(html, "courses", self.course_id, |s| s.parse().ok())
            .map(|(s, _, _)| s)
            .unwrap_or_else(|_| html.to_string());
        let out = self.rewrite_links(&staged);
        canvas_a11y::user_content::fragment_to_html(&out).unwrap_or(out)
    }

    fn rewrite_links(&mut self, html: &str) -> String {
        let prefix = format!("/courses/{}/", self.course_id);
        let mut out = html.to_string();
        // Rewrite href="..." and src="..." pointing into /courses/{course_id}/...
        for attr in ["href=\"", "src=\""] {
            let mut cursor = 0usize;
            while let Some(rel) = out[cursor..].find(attr) {
                let val_start = cursor + rel + attr.len();
                let Some(val_end_rel) = out[val_start..].find('"') else {
                    break;
                };
                let val_end = val_start + val_end_rel;
                let raw = out[val_start..val_end].to_string();
                if let Some(replaced) = self.rewrite_url(&raw, &prefix) {
                    out.replace_range(val_start..val_end, &replaced);
                    cursor = val_start + replaced.len() + 1;
                } else {
                    cursor = val_end + 1;
                }
            }
        }
        out
    }

    fn rewrite_url(&mut self, url: &str, course_prefix: &str) -> Option<String> {
        // Strip optional host prefix if matching our course path
        let path_start = url.find(course_prefix)?;
        let rest = &url[path_start + course_prefix.len()..];
        let (path_only, query_and_frag) = match rest.find(['?', '#']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let segs: Vec<&str> = path_only.split('/').collect();
        match segs.as_slice() {
            ["files", id_str, ..] => {
                if let Ok(fid) = id_str.parse::<i64>() {
                    if self.for_course_copy && !self.attachment_paths.contains_key(&fid) {
                        return None;
                    }
                    if self.referenced_file_ids.insert(fid) {
                        self.referenced_file_order.push(fid);
                    }
                    if self.for_course_copy {
                        let mid = self.attachment_mig_ids.get(&fid)?;
                        let tail = &rest["files/".len() + id_str.len()..];
                        return Some(format!("{COURSE_TOKEN}/file_ref/{mid}{tail}"));
                    }
                    if let Some(rel_path) = self.attachment_paths.get(&fid) {
                        let encoded = rel_path
                            .split('/')
                            .map(|s| s.replace(' ', "%20"))
                            .collect::<Vec<_>>()
                            .join("/");
                        let sub_path = if segs.len() > 2 {
                            segs[2..].join("/")
                        } else {
                            String::new()
                        };
                        let (orig_qs, frag) = match query_and_frag.find('#') {
                            Some(i) => (
                                query_and_frag[..i].trim_start_matches('?'),
                                &query_and_frag[i..],
                            ),
                            None => (query_and_frag.trim_start_matches('?'), ""),
                        };
                        let mut qs_parts: Vec<String> = Vec::new();
                        if sub_path != "preview" {
                            qs_parts.push(format!("canvas_{sub_path}=1"));
                        }
                        if !orig_qs.is_empty() {
                            for pair in orig_qs.replace("&amp;", "&").split('&') {
                                if pair.is_empty() {
                                    continue;
                                }
                                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                                if k == "verifier" || k.is_empty() {
                                    continue;
                                }
                                qs_parts.push(format!("canvas_qs_{k}={v}"));
                            }
                        }
                        let suffix = if qs_parts.is_empty() {
                            String::new()
                        } else {
                            format!("?{}", qs_parts.join("&"))
                        };
                        return Some(format!("{WEB_CONTENT_TOKEN}/{encoded}{suffix}{frag}"));
                    }
                    if let Some(mid) = self.attachment_mig_ids.get(&fid) {
                        return Some(format!("{OBJECT_TOKEN}/attachments/{mid}"));
                    }
                }
                Some(format!("{COURSE_TOKEN}/{rest}"))
            }
            ["pages", slug, ..] => {
                Some(format!("{WIKI_TOKEN}/pages/{slug}{query_and_frag}"))
            }
            ["assignments", id_str, ..] => {
                if let Ok(aid) = id_str.parse::<i64>() {
                    if let Some(mid) = self.assignment_mig_ids.get(&aid) {
                        return Some(format!("{OBJECT_TOKEN}/assignments/{mid}{query_and_frag}"));
                    }
                }
                Some(format!("{COURSE_TOKEN}/{rest}"))
            }
            ["discussion_topics", id_str, ..] => {
                if let Ok(tid) = id_str.parse::<i64>() {
                    if let Some(mid) = self.topic_mig_ids.get(&tid) {
                        return Some(format!("{OBJECT_TOKEN}/discussion_topics/{mid}{query_and_frag}"));
                    }
                }
                Some(format!("{COURSE_TOKEN}/{rest}"))
            }
            ["quizzes", id_str, ..] => {
                if let Ok(qid) = id_str.parse::<i64>() {
                    if let Some(mid) = self.quiz_mig_ids.get(&qid) {
                        return Some(format!("{OBJECT_TOKEN}/quizzes/{mid}{query_and_frag}"));
                    }
                }
                Some(format!("{COURSE_TOKEN}/{rest}"))
            }
            ["modules", id_str, ..] => {
                if let Ok(mid_num) = id_str.parse::<i64>() {
                    if let Some(mid) = self.module_mig_ids.get(&mid_num) {
                        return Some(format!("{OBJECT_TOKEN}/modules/{mid}{query_and_frag}"));
                    }
                }
                Some(format!("{COURSE_TOKEN}/{rest}"))
            }
            _ => Some(format!("{COURSE_TOKEN}/{rest}")),
        }
    }
}

/// The first save precedes link resolution. Earlier versions retain
/// CanvasLinkMigrator::LinkParser's digest of each portable URL.
pub(crate) fn placeholder_html(html: &str) -> String {
    map_import_urls(html, |url| {
        let token = url.replace("%24", "$");
        [OBJECT_TOKEN, COURSE_TOKEN, WIKI_TOKEN, WEB_CONTENT_TOKEN, "$IMS_CC_FILEBASE$"]
            .iter()
            .any(|prefix| token.starts_with(*prefix))
            .then(|| format!("LINK.PLACEHOLDER_{}", canvas_web_core::file_store::md5_hex(url.as_bytes())))
    }).0
}

fn map_import_urls(html: &str, mut replace: impl FnMut(&str) -> Option<String>) -> (String, bool) {
    if !html.contains('$') && !html.contains("%24") {
        return (html.to_string(), false);
    }
    let mut out = html.to_string();
    let mut changed = false;

    for attr in ["href=\"", "src=\""] {
        let mut cursor = 0usize;
        while let Some(rel) = out[cursor..].find(attr) {
            let val_start = cursor + rel + attr.len();
            let Some(val_end_rel) = out[val_start..].find('"') else {
                break;
            };
            let val_end = val_start + val_end_rel;
            let raw = &out[val_start..val_end];
            if let Some(resolved) = replace(raw) {
                if resolved != raw {
                    out.replace_range(val_start..val_end, &resolved);
                    changed = true;
                    cursor = val_start + resolved.len() + 1;
                    continue;
                }
            }
            cursor = val_end + 1;
        }
    }
    (out, changed)
}


/// Resolution map built during `ContentMigration#import_content` to resolve all
/// placeholder tokens into concrete destination course URLs.
#[derive(Default)]
pub struct ImportLinkResolver {
    pub course_id: i64,
    pub assignments: HashMap<String, i64>,
    pub discussion_topics: HashMap<String, i64>,
    pub announcements: HashMap<String, i64>,
    pub quizzes: HashMap<String, i64>,
    pub modules: HashMap<String, i64>,
    pub wiki_pages_by_mig: HashMap<String, String>,
    pub wiki_pages_by_url: HashMap<String, String>,
    pub attachments_by_mig: HashMap<String, i64>,
    pub attachments_by_path: HashMap<String, i64>,
    pub linked_attachments: Vec<(String, i64, i64)>, // (context_type, context_id, attachment_id)
    pub missing_links: Vec<(String, String, String)>, // (item_type, field, raw_ref)
}

impl ImportLinkResolver {
    pub async fn load_from_course(pool: &PgPool, course_id: i64) -> Result<Self, sqlx::Error> {
        let mut r = Self {
            course_id,
            ..Default::default()
        };
        let asgns: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, migration_id FROM assignments WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id IS NOT NULL",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        for (id, mid) in asgns {
            if let Some(m) = mid {
                r.assignments.insert(m, id);
            }
        }
        let topics: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, migration_id, type FROM discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id IS NOT NULL",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        for (id, mid, kind) in topics {
            if let Some(m) = mid {
                if kind.as_deref() == Some("Announcement") {
                    r.announcements.insert(m.clone(), id);
                }
                r.discussion_topics.insert(m, id);
            }
        }
        let quizzes: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, migration_id FROM quizzes WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id IS NOT NULL",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        for (id, mid) in quizzes {
            if let Some(m) = mid {
                r.quizzes.insert(m, id);
            }
        }
        let mods: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, migration_id FROM context_modules WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id IS NOT NULL",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        for (id, mid) in mods {
            if let Some(m) = mid {
                r.modules.insert(m, id);
            }
        }
        let pages: Vec<(Option<String>, String)> = sqlx::query_as(
            "SELECT migration_id, url FROM wiki_pages WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        for (mid, url) in pages {
            if let Some(m) = mid {
                r.wiki_pages_by_mig.insert(m, url.clone());
            }
            r.wiki_pages_by_url.insert(url.clone(), url);
        }
        let atts: Vec<(i64, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT a.id, a.migration_id, f.full_name, a.display_name
             FROM attachments a
             LEFT JOIN folders f ON f.id = a.folder_id
             WHERE a.context_type='Course' AND a.context_id=$1 AND a.file_state<>'deleted'",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        // DbMigrationQueryService excludes UUIDs from internal Canvas links.
        for (id, mid, fname, dname) in atts {
            if let Some(m) = mid {
                r.attachments_by_mig.insert(m, id);
            }
            if let Some(dn) = dname {
                let rel = match fname.as_deref() {
                    Some(fp) => {
                        let stripped = fp.strip_prefix("course files/").or_else(|| fp.strip_prefix("course files")).unwrap_or(fp);
                        if stripped.is_empty() {
                            dn.clone()
                        } else {
                            format!("{stripped}/{dn}")
                        }
                    }
                    None => dn.clone(),
                };
                r.attachments_by_path.insert(rel, id);
            }
        }
        Ok(r)
    }

    pub fn resolve_html(
        &mut self,
        html: &str,
        owner_type: &str,
        owner_id: i64,
        field: &str,
    ) -> (String, bool) {
        map_import_urls(html, |url| self.resolve_token_url(url, owner_type, owner_id, field))
    }

    fn resolve_token_url(
        &mut self,
        raw: &str,
        owner_type: &str,
        owner_id: i64,
        field: &str,
    ) -> Option<String> {
        let unescaped = raw
            .replace("%24CANVAS_OBJECT_REFERENCE%24", OBJECT_TOKEN)
            .replace("%24CANVAS_COURSE_REFERENCE%24", COURSE_TOKEN)
            .replace("%24WIKI_REFERENCE%24", WIKI_TOKEN)
            .replace("%24IMS-CC-FILEBASE%24", WEB_CONTENT_TOKEN)
            .replace("$IMS_CC_FILEBASE$", WEB_CONTENT_TOKEN)
            .replace("%24IMS_CC_FILEBASE%24", WEB_CONTENT_TOKEN);
        let cid = self.course_id;
        if let Some(rest) = unescaped.strip_prefix(&format!("{COURSE_TOKEN}/")) {
            if let Some(reference) = rest.strip_prefix("file_ref/") {
                let split = reference.find(['/', '?', '#']).unwrap_or(reference.len());
                let (key, tail) = reference.split_at(split);
                if let Some(&aid) = self.attachments_by_mig.get(key) {
                    if owner_id > 0 {
                        self.linked_attachments.push((owner_type.to_string(), owner_id, aid));
                    }
                    return Some(format!("/courses/{cid}/files/{aid}{tail}"));
                }
            }
            return Some(format!("/courses/{cid}/{rest}"));
        }
        if unescaped == COURSE_TOKEN {
            return Some(format!("/courses/{cid}"));
        }
        if let Some(rest) = unescaped.strip_prefix(&format!("{WIKI_TOKEN}/")) {
            return Some(format!("/courses/{cid}/{rest}"));
        }
        if let Some(rest) = unescaped.strip_prefix(&format!("{OBJECT_TOKEN}/")) {
            let (path_only, suffix) = match rest.find(['?', '#']) {
                Some(i) => (&rest[..i], &rest[i..]),
                None => (rest, ""),
            };
            let parts: Vec<&str> = path_only.split('/').collect();
            if parts.len() >= 2 {
                let kind = parts[0];
                let mig_id = parts[1];
                let tail = if parts.len() > 2 {
                    format!("/{}", parts[2..].join("/"))
                } else {
                    String::new()
                };
                match kind {
                    "assignments" => {
                        if let Some(&id) = self.assignments.get(mig_id) {
                            return Some(format!("/courses/{cid}/assignments/{id}{tail}{suffix}"));
                        }
                    }
                    "discussion_topics" => {
                        if let Some(&id) = self.discussion_topics.get(mig_id) {
                            return Some(format!("/courses/{cid}/discussion_topics/{id}{tail}{suffix}"));
                        }
                    }
                    "announcements" => {
                        if let Some(&id) = self.announcements.get(mig_id).or_else(|| self.discussion_topics.get(mig_id)) {
                            return Some(format!("/courses/{cid}/discussion_topics/{id}{tail}{suffix}"));
                        }
                    }
                    "quizzes" => {
                        if let Some(&id) = self.quizzes.get(mig_id) {
                            return Some(format!("/courses/{cid}/quizzes/{id}{tail}{suffix}"));
                        }
                    }
                    "modules" => {
                        if let Some(&id) = self.modules.get(mig_id) {
                            return Some(format!("/courses/{cid}/modules/{id}{tail}{suffix}"));
                        }
                    }
                    "wiki_pages" | "pages" => {
                        if let Some(url) = self.wiki_pages_by_mig.get(mig_id) {
                            return Some(format!("/courses/{cid}/pages/{url}{tail}{suffix}"));
                        }
                    }
                    "attachments" | "files" => {
                        if let Some(aid) = self.attachments_by_mig.get(mig_id).cloned() {
                            if owner_id > 0 {
                                self.linked_attachments.push((owner_type.to_string(), owner_id, aid));
                            }
                            return Some(format!("/courses/{cid}/files/{aid}/download"));
                        }
                    }
                    _ => {}
                }
                self.missing_links.push((
                    owner_type.to_string(),
                    field.to_string(),
                    raw.to_string(),
                ));
                return Some(format!("/courses/{cid}/{kind}"));
            }
        }
        if let Some(rest) = unescaped.strip_prefix(WEB_CONTENT_TOKEN) {
            let (path_part, qs) = rest.split_once('?').unwrap_or((rest, ""));
            let decoded = pct_decode(path_part.trim_start_matches('/'));
            let cleaned = decoded.strip_prefix("web_resources/").unwrap_or(&decoded);
            if let Some(aid) = self
                .attachments_by_path
                .get(cleaned)
                .or_else(|| {
                    self.attachments_by_path
                        .iter()
                        .find(|(k, _)| k.ends_with(cleaned))
                        .map(|(_, v)| v)
                })
                .cloned()
            {
                if owner_id > 0 {
                    self.linked_attachments.push((owner_type.to_string(), owner_id, aid));
                }
                let (qs_only, frag) = match qs.find('#') {
                    Some(i) => (&qs[..i], &qs[i..]),
                    None => (qs, ""),
                };
                let mut canvas_action: Option<String> = None;
                let mut extra_qs: Vec<String> = Vec::new();
                if !qs_only.is_empty() {
                    for pair in qs_only.replace("&amp;", "&").split('&') {
                        if pair.is_empty() {
                            continue;
                        }
                        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                        if let Some(qkey) = k.strip_prefix("canvas_qs_") {
                            extra_qs.push(format!("{qkey}={v}"));
                        } else if let Some(act) = k.strip_prefix("canvas_") {
                            if v == "1" || v.is_empty() {
                                canvas_action = Some(act.to_string());
                            }
                        }
                    }
                }
                let action_path = match canvas_action.as_deref() {
                    Some("") => String::new(),
                    Some(act) => format!("/{act}"),
                    None => "/preview".to_string(),
                };
                let out_qs = if extra_qs.is_empty() {
                    String::new()
                } else {
                    format!("?{}", extra_qs.join("&"))
                };
                return Some(format!("/courses/{cid}/files/{aid}{action_path}{out_qs}{frag}"));
            }
            self.missing_links.push((
                owner_type.to_string(),
                field.to_string(),
                raw.to_string(),
            ));
            return Some(format!("/courses/{cid}/files"));
        }
        None
    }
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Date shifting options matching `Importers::CourseContentImporter.shift_date`.
#[derive(Clone, Debug, Default)]
pub struct DateShiftOptions {
    pub remove_dates: bool,
    pub old_start_date: Option<NaiveDate>,
    pub old_end_date: Option<NaiveDate>,
    pub new_start_date: Option<NaiveDate>,
    pub new_end_date: Option<NaiveDate>,
    pub day_substitutions: BTreeMap<u32, u32>,
}

fn parse_flexible_date(raw: &str) -> Option<NaiveDate> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(prefix) = s.get(..10) {
        if let Ok(d) = NaiveDate::parse_from_str(prefix, "%Y-%m-%d") {
            return Some(d);
        }
    }
    for fmt in [
        "%Y-%m-%d",
        "%Y/%m/%d",
        "%m/%d/%Y",
        "%-m/%-d/%Y",
        "%m-%d-%Y",
        "%-m-%-d-%Y",
        "%b %d, %Y",
        "%b %-d, %Y",
        "%B %d, %Y",
        "%B %-d, %Y",
        "%d %b %Y",
        "%d %B %Y",
    ] {
        if let Ok(d) = NaiveDate::parse_from_str(s, fmt) {
            return Some(d);
        }
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc().date());
    }
    None
}

impl DateShiftOptions {
    pub fn from_settings(val: &Value, course_start: Option<NaiveDate>, course_end: Option<NaiveDate>) -> Option<Self> {
        let obj = val.as_object()?;
        let remove = obj
            .get("remove_dates")
            .and_then(|v| v.as_bool().or_else(|| v.as_str().map(|s| s == "true" || s == "1")))
            .unwrap_or(false);
        let shift = obj
            .get("shift_dates")
            .and_then(|v| v.as_bool().or_else(|| v.as_str().map(|s| s == "true" || s == "1")))
            .unwrap_or(false);
        if !remove && !shift {
            return None;
        }
        if remove {
            return Some(Self {
                remove_dates: true,
                ..Default::default()
            });
        }
        let parse_d = |k: &str| -> Option<NaiveDate> {
            let s = obj.get(k)?.as_str()?;
            parse_flexible_date(s)
        };
        let old_start = parse_d("old_start_date").or(course_start);
        let mut old_end = parse_d("old_end_date").or(course_end);
        if let (Some(os), Some(oe)) = (old_start, old_end) {
            if oe < os {
                old_end = None;
            }
        }
        let new_start = parse_d("new_start_date").or(course_start);
        let mut new_end = parse_d("new_end_date");
        if let (Some(ns), Some(ne)) = (new_start, new_end) {
            if ne < ns {
                new_end = None;
            }
        }
        if new_end.is_none() {
            if let (Some(ns), Some(os), Some(oe)) = (new_start, old_start, old_end) {
                new_end = Some(ns + (oe - os));
            }
        }
        let mut day_subs = BTreeMap::new();
        if let Some(subs) = obj.get("day_substitutions").and_then(Value::as_object) {
            for (k, v) in subs {
                if let (Ok(from), Some(to)) = (
                    k.parse::<u32>(),
                    v.as_u64()
                        .map(|n| n as u32)
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok())),
                ) {
                    day_subs.insert(from, to);
                }
            }
        }
        Some(Self {
            remove_dates: false,
            old_start_date: old_start,
            old_end_date: old_end,
            new_start_date: new_start,
            new_end_date: new_end,
            day_substitutions: day_subs,
        })
    }

    pub fn shift(&self, dt: Option<NaiveDateTime>) -> Option<NaiveDateTime> {
        let dt = dt?;
        if self.remove_dates {
            return None;
        }
        let (Some(os), Some(ns)) = (self.old_start_date, self.new_start_date) else {
            return Some(dt);
        };
        let old_date = dt.date();
        let mut new_date = if let (Some(oe), Some(ne)) = (self.old_end_date, self.new_end_date) {
            let old_full = (oe - os).num_days();
            let old_ev = (old_date - os).num_days();
            let pct = if old_full > 0 {
                old_ev as f64 / old_full as f64
            } else {
                0.0
            };
            let new_full = (ne - ns).num_days();
            let new_ev = (new_full as f64 * pct).round() as i64;
            ns + TimeDelta::days(new_ev)
        } else {
            old_date + (ns - os)
        };
        let old_wday = old_date.weekday().num_days_from_sunday();
        let target_wday = self.day_substitutions.get(&old_wday).copied().unwrap_or(old_wday);
        let cur_wday = new_date.weekday().num_days_from_sunday();
        if cur_wday != target_wday {
            let delta = ((target_wday as i64 - cur_wday as i64).rem_euclid(7)) as i64;
            new_date += TimeDelta::days(delta);
            if new_date - TimeDelta::days(7) >= ns {
                new_date -= TimeDelta::days(7);
            }
        }
        new_date.and_hms_opt(dt.hour(), dt.minute(), 0)
    }
}
